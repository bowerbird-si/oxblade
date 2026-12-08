# Issue #122: Render-scoped reference identity for template-created PHP collections

## Problem

Migrated PHP Blade templates that construct Laravel `Collection` values (`collect(...)`,
`Collection::make(...)`, `Collection::wrap(...)`, `Collection::empty()`, `Collection::times(...)`,
`Collection::range(...)`, `Collection::fromJson(...)`) rely on PHP object handle semantics.
Lowering those values to plain Rust `Value::List` / `Value::Map` arrays diverges from PHP 8.4 /
Laravel 13 in four ways:

1. **Shared mutable identity:** copying an array that contains a `Collection` (local assignment,
   `@include`, component props, `@aware`, `@each`) copies the PHP object handle, not the items.
   Writing `$bag[0]['x'] = 7` or `$c->put('x', 7)` mutates the shared collection across all aliases
   and view boundaries.
2. **Truthiness:** an empty `Collection` is an object, so `(bool) collect([]) === true` and
   `empty(collect([])) === false` (affecting `@if`, `@class`, `@style`, ternaries, and
   `array_filter`).
3. **String conversion:** `Collection::__toString()` returns JSON (`"[]"`, `"[1,2]"`,
   `'{"a":1}'`), not PHP's `"Array"` notice.
4. **Identity and type checks:** `is_array(collect([])) === false`, `$c1 === $c2` checks handle
   identity while `$c1 == $c2` compares items, and `collect([]) == true` is `true` while
   `collect([]) == []` is `false`.

PR #101 proved that static migration analysis cannot close this class without whole-application
view-tree resolution (see `design/decisions/wp72.md`), leaving three caller-write fixtures
(`caller-write-partial-tree`, `caller-write-aware`, `caller-write-dynamic-each`) on the legacy
v0.3.3 render failure.

## Value model impact, `Freeze`, `Send`, and `Sync`

- **Representation:** Represent template-created PHP collections as a render-local engine object
  `PhpCollection<'a>` behind the existing `Value::Object(Rc<dyn Object<'a> + 'a>)` variant:

  ```rust
  #[doc(hidden)]
  pub struct PhpCollection<'a> {
      items: RefCell<ValueMap<'a>>,
  }
  ```

  Keys in `ValueMap<'a>` use canonical PHP array key spellings (`"0"`, `"1"`, ... for integers,
  exact bytes for strings) in insertion order, matching `php::array_set` (`php_migration.rs`).
  No new `Value<'a>` enum variant is added and `size_of::<Value<'a>>()` does not grow.

- **`Freeze`, `Send`, and `Sync`:** `Value<'a>` is already `!Send`, `!Sync`, and `!Freeze` because
  `Value::Object` holds `Rc<dyn Object<'a> + 'a>` (and `RequestContext<'a>` already contains
  `ValueMap<'a>` and `RenderBudget`). All cross-thread and configuration types (`Environment`,
  `Program`, `Options`, `Limits`, `Error`, `MarkedHtml`, `Html`, `ComponentOpener`,
  `RestrictedEnvironment`) never store `Value<'a>` and keep all existing
  `Send + Sync + Unpin + RefUnwindSafe + UnwindSafe` (and `Freeze`) guarantees unchanged.

- **Backwards compatibility (`0.4.x` additive):** Native `.blade.html` `collect(...)` and
  `collection::*` keep their documented Rust value-semantics `List`/`Map` representation. Migrated
  PHP templates opt into reference-identity handles via `php::collect(...)` and
  `php::collection_*` constructors. The change is purely additive and fits cleanly in `0.4.x`.

- **Restricted policy isolation:** `RestrictedPolicy::v1` rejects all function/method calls and
  mutable bindings during admission, so `PhpCollection` handles cannot be constructed or mutated
  in restricted mode.

## Cost when no objects are created

- **Zero heap allocation:** `Services<'a>` stores `handles: HandleArena<'a>` directly (no extra
  `Rc` wrapper) whose backing `RefCell<Vec<Weak<PhpCollection<'a>>>>` starts empty (`capacity == 0`).
  Templates that never construct a `PhpCollection` allocate nothing and perform a single `is_empty()`
  check on drop.
- **Zero hot-path branches for plain values:** Downcasting uses a `#[doc(hidden)]` default-`None`
  method on `Object<'a>` (`fn php_collection(&self) -> Option<&PhpCollection<'a>>`), mirroring
  `Object::template_closure`. `Value::List`, `Value::Map`, `Value::Json`, and scalar fast paths
  never enter `Value::Object` dispatch or extra argument borrowing.
- **O(1) handle copy:** Copying an array holding a `PhpCollection` clones the `Rc` pointer rather
  than duplicating the underlying items.

## Cycle safety and resource limits

Because `PhpCollection` provides interior mutability (`RefCell<ValueMap<'a>>`), a template can
create self-referential cycles (`$c['self'] = $c`), `PhpCollection <-> Closure` cycles, deep
acyclic handle chains, or DAGs that fan out on materialization.

1. **Deterministic leak-free iterative drop:** Every `PhpCollection` minted during a render
   registers a `Weak<PhpCollection<'a>>` in `Services::handles`. Only the top-level root `Eval`
   (`is_root == true`; clones and closure captures set `is_root = false`) invokes
   `HandleArena::clear_all()` in `Drop`, breaking both direct self-cycles and
   `PhpCollection <-> Closure -> Eval -> Services` cycles unconditionally on render exit. Both
   `HandleArena::clear_all()` and `PhpCollection::drop()` drain nested `Value::List`, `Value::Map`,
   and `PhpCollection` chains via an explicit stack so deep chains never overflow the call stack.
2. **Re-entrancy safety:** Collection methods that accept user closures (`map`, `filter`, `reject`,
   `transform`, `sort_by`, etc.) snapshot `(key, value)` pairs and release the `RefCell` borrow
   before invoking closures, so a closure mutating the same handle cannot trigger a `BorrowMutError`
   panic.
3. **Bounded traversal:** `display_with_limits`, `encode_json`, `php::loose_eq`, `to_array`,
   `all_value`, `snapshot_as_map`, `charge_entries_work`, `php::offset_*`, `data_get`, and
   `Eval::update` track handle identities (never freed `Box` addresses) and enforce active
   `data_depth`, `expansion`, `output`, and `work` limits. Self-referential cycles and DAG
   amplifications fail cleanly with a render/limit error instead of recursing infinitely, OOMing,
   or panicking.

## Exact runtime semantics (verified against Laravel 13 / PHP 8.5)

| Operation | Laravel 13 / PHP behaviour | `PhpCollection<'a>` behaviour |
| --- | --- | --- |
| `collect()` / `collect($x)` / `Collection::make($x)` / `Collection::wrap($x)` | Always creates a fresh `Collection` instance (shallow copy when `$x` is a `Collection`, preserving inner handles) | `php::collect(...)` / `php::collection_*` mints a fresh `Rc<PhpCollection>` with shallow-copied items |
| `(bool) $c`, `empty($c)` | `true`, `false` even when empty | `php::boolval` returns `true`; `php::offset_empty` / `empty` returns `false` |
| `is_array($c)` | `false` | `php::is_array` returns `false` |
| `(string) $c`, `echo $c`, `"a" . $c` | `toJson()` (`"[]"`, `"[1,2]"`, `'{"a":1}'`, `'{"1":"a"}'`) | `Object::display` / `php::strval` / `php::echo` encodes items as PHP JSON (never `"Array"`) |
| `json_encode($c)` / `@json($c)` | JSON array when keys are `0..N`, else JSON object | `Object::json_kind` and `php::json_encode` emit list vs object by canonical `0..N` check |
| `$c[$k]`, `isset($c[$k])`, `empty($c[$k])` | `ArrayAccess` (`offsetExists` uses `isset`, so `null` is `false`) | `Object::method` handles `offset_exists` / `offset_get` on canonical PHP keys |
| `$a[0]['x'] = 7` / `$c['x'] = 7` / `$c[] = 7` | Mutates the `Collection` handle in place across all references and view boundaries (`@include`, `@aware`, `@each`) | `php::array_set`, `php::array_append`, and `Eval::update` walk into a `PhpCollection` handle and mutate its final key in place, even through immutable caller bindings |
| `$c['sub']['k'] = 9` where `$c['sub']` is a `Collection` | Mutates `$c['sub']` in place (no notice) | Recurses into child `PhpCollection` handle and mutates in place |
| `$c['sub']['k'] = 9` where `$c['sub']` is a plain array | PHP Notice (`Indirect modification of overloaded element`), turned into an exception by Laravel | Returns a render error matching Laravel's exception |
| `$c->put(...)`, `push`, `add`, `prepend`, `forget`, `transform` | Mutates handle in place and returns `$c` | Mutates `items` in place (charging limits first) and returns `Rc::clone` of the same handle |
| `$c->map(...)`, `filter`, `values`, `keys`, `where*`, `slice`, `collect`, `to_base`, etc. | Returns a new `Collection` handle | Returns a fresh `Rc<PhpCollection>` handle |
| `$c->all()` | Returns plain PHP array keeping inner `Collection` handles | Returns `Value::List` / `Value::Map` preserving inner `PhpCollection` handles |
| `$c->toArray()` | Recursively converts nested `Collection` handles to plain PHP arrays | Recursively converts nested `PhpCollection` handles to `Value::List` / `Value::Map` |
| `$c1 === $c2` (migrated `==`) | Handle identity (`false` for distinct instances, `true` for aliases) | `Rc::ptr_eq` identity comparison |
| `$c1 == $c2` (`php::loose_eq`) | Value equality between two `Collection`s; `true` against `bool(true)`; `false` against plain arrays | Loose value equality on items when both are `PhpCollection`; `true` vs `Bool(true)`; `false` vs arrays/scalars |
| `@foreach($c as $k => $v)` | Iterates items in insertion order with PHP keys | `Object::entries` yields `(key, value)` pairs with canonical PHP integer/string keys |

## Migrator rollout plan

1. **Runtime implementation (`crates/oxblade`):**
   - Add `PhpCollection<'a>` and `HandleArena<'a>` in
     `crates/oxblade/src/formatting/php_migration/collection.rs` with render-scoped cycle-breaker
     registration on `Eval` / `Services<'a>`.
   - Wire `php::collect`, `php::collection_empty`, `php::collection_wrap`, `php::array_set`,
     `php::array_append`, `php::array_filter`, `php::array_keys`, `php::array_slice`,
     `php::collection_chunk`, `php::collection_entries`, `php::collection_pluck`,
     `php::collection_join`, `php::collection_implode`, `php::boolval`, `php::strval`, `php::echo`,
     `php::is_array`, `php::loose_eq`, `php::json_encode`, `php::offset_*`, `php::data_get`,
     `collections::method_with_limits`, `Eval::update`, `Renderer::echo`, and `Value`
     equality/depth/copy metering.
2. **Migrator updates (`crates/oxblade-cli`):**
   - Lower PHP `collect(...)` / `collect()` and `Collection::{make, wrap, empty}` to
     `php::collect(...)` / `php::collection_wrap(...)`.
   - Keep `object_bearing` classification conservative for non-collection opaque objects and
     view-model `[types]` collections (`[types] items = "collection"` remain plain lists/maps).
   - Remove the `#101` legacy render-error expectations for `caller-write-partial-tree`,
     `caller-write-aware`, and `caller-write-dynamic-each` now that all three render `7|7`
     matching Laravel 13 / PHP 8.5, and drop `issue-93/switch-shape-equal-break` from
     `main_render_difference`.
3. **Conformance fixtures & verification:**
   - Add reduced Laravel-oracle fixtures under `conformance/cases/issue-122/` plus runtime and
     migrator tests covering shared handle writes across copies, arrays, `array_values`,
     `array_slice`, `all()`, `foreach`, destructuring, `@include`, components, `@aware`, and
     `@each`; empty-collection truthiness (`@if`, `@class`, `@style`, ternary, `@empty`); string
     conversion (`??`, concatenation, `.=`, echo); mutating vs pure methods; `all()` vs `toArray()`;
     `==` vs `===`; nested array vs collection writes; and cycle safety.
