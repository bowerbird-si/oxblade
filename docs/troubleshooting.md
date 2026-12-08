# Troubleshooting

Diagnose common oxblade parse, expression, escaping, component, Laravel integration, checker and resource-limit errors with targeted fixes.

Every engine failure returns `oxblade::error::Error`, which carries an `ErrorKind`, a diagnostic `message`, an optional source `span`, an optional `help` hint and a `chain` of call frames showing the view, component or slot stack.

```rust
use oxblade::{engine::Environment, error::ErrorKind, loader::MemoryLoader};
use serde_json::json;

let env = Environment::builder(MemoryLoader::new().view("home", "{!! body !!}")).build();
match env.render_json("home", &json!({ "body": "<b>untrusted</b>" })) {
    Ok(html) => println!("{html}"),
    Err(err) => match err.kind {
        ErrorKind::Limit => {
            // Distinguish client-triggerable budgets from template authoring limits.
            let is_budget = err.limit_kind().is_some_and(|k| k.is_budget());
            eprintln!("limit (budget={is_budget}): {err}");
        }
        ErrorKind::Render | ErrorKind::Load => eprintln!("runtime failure: {err}"),
        _ => eprintln!("template failure: {err}"),
    },
}
```

## Error kinds at a glance

| `ErrorKind` | When it happens | First thing to check |
| --- | --- | --- |
| `Lex` | Invalid token or unterminated string/comment | Unclosed `{{--` comment or unescaped quote in a directive argument |
| `Parse` | Mismatched directives or malformed component tags | Missing `@endif` / `@endforeach`, stray closing tag, or invalid `<x-...>` syntax |
| `Syntax` | Invalid Rust-style expression, statement or pattern | PHP syntax left over (`$var`, `->`, `?:`, infix `|` filters), or `@php` instead of `@code` |
| `Load` | Template, partial, component view or saved region not found | View name dots vs paths, `FilesystemLoader` root, namespace registration or stale region selection |
| `Compile` | Invalid directive placement or conflicting macro/extension compile rule | `@props` / `@aware` outside a component or duplicate section/block structure |
| `Check` | Static type check failure from `blade:check` or `Checker` | Undefined field, mismatched prop/helper type, unresolved `todo(...)`, or `@dd` with `app.debug = false` |
| `Render` | Runtime evaluation, type, missing ability or host-hook failure | Non-Boolean condition, plain `String` in `{!! !!}`, unchecked policy key, or helper argument error |
| `Limit` | Per-render or shared resource limit exceeded | Recursive include/component (`depth`), large output (`output`), long loop (`iterations`), or `work_limit` |
| `DebugAbort` | `@dd(...)` executed during a render | Remove `@dd(...)` before deploying (or run `blade:check` with `app.debug = false`) |

## Common symptoms and fixes

### `{!! expr !!}` rejects a `String`

- **Cause:** Raw echoes accept **only** trusted `oxblade::Html` (or `None`, which prints nothing). Passing an ordinary `String` fails with `ErrorKind::Render` to prevent accidental XSS.
- **Fix:** Construct `oxblade::Html::new(trusted_markup)` on a typed view model after sanitizing or generating the HTML, or attach it in Laravel with `View::with_html("key", laravel::view::Html::raw(...))`. For ordinary text, switch to `{{ expr }}`.

### Syntax error on `$var`, `->`, `?:`, infix `|` filters or `@php`

- **Cause:** Oxblade uses Rust-style expressions, not PHP syntax. `$` prefixes, `->` member access, `?:` ternaries, infix `|` filters and `@php ... @endphp` blocks are all rejected. (`|` is still valid in closures such as `|x| x + 1` and `match` patterns.)
- **Fix:**
  - Replace `$user->name` with `user.name`.
  - Replace `$ok ? 'yes' : 'no'` with `if ok { 'yes' } else { 'no' }`.
  - Replace `$name | upper` with `str::upper(name)`. (`.pipe(...)` is a collection method, not a string filter.)
  - Replace `@php ... @endphp` with `@code ... @endcode` or `@let(x = ...)`.
  - Use the `str::`, `number::`, `arr::`, `collection::` and `php::` namespaces (there is no `num::` or `date::` namespace).

### Condition fails with a non-Boolean error

- **Cause:** `@if`, `@elseif`, `@unless`, `@while` and `if` expressions require a real `bool`. Strings, integers, lists and maps are not implicitly truthy.
- **Fix:** Write explicit checks such as `@if (!items.is_empty())`, `@if (count > 0)` or `@if (isset(user))`. To port PHP's `empty($val)`, use the `@empty(val) … @endempty` block, or `!php::boolval(val ?? None)` inside a condition such as `@if (!php::boolval(val ?? None))`. There is no `php::empty` function.

### `config('...')` returns a render error in Laravel

- **Cause:** `BladeEngine` exposes configuration through an explicit allowlist so secrets (`app.key`, database credentials) cannot leak to templates. Only `app.name`, `app.env`, `app.url` and `app.debug` are allowed by default.
- **Fix:** Expose the specific key on your engine with `.allow_config("services.docs_url", |cfg| ...)` inside `BladeServiceProvider`.

### `@can('ability', model.id)` fails with "ability was not checked for the supplied route key"

- **Cause:** Policy snapshots produced by `Abilities::for_user(...)` fail closed when a template asks about an ability or route key that was not evaluated in the handler.
- **Fix:** Add `.check("ability", Policy::method, &models).await?` (or `.check_global(...)` for model-less abilities) in your handler before `.finish()`, and verify that the template passes the exact same route key returned by `RouteParam::to_route_param()`.

### `blade:check` reports unresolved `todo(...)` or unknown view bindings

- **Cause:** `oxblade migrate` marks PHP expressions that need manual review with `todo(...)`, which `blade:check` always treats as an error. Views without a linked `#[derive(oxblade::View)]` model report unknown variables as unchecked rather than failing, unless a known type is misused.
- **Fix:** Replace every `todo(...)` call with the equivalent Rust-style expression, derive `#[derive(Serialize, oxblade::Shape, oxblade::View)]` with `#[view("...")]` on each page model, and register signatures for custom helpers and directives with `helper_with_signature` / `directive_fn_with_signature`.

### `blade:check` fails on `@dump` or `@dd`

- **Cause:** When `app.debug = false`, `blade:check` intentionally rejects `@dump` and `@dd` so debug output cannot ship to production.
- **Fix:** Remove the debug directives before committing, or set `app.debug = true` only in local development configs.

### `blade:cache` ran cleanly, but the running server still compiles on first hit

- **Cause:** `blade:cache` and `BladeEngine::warm` only warm the in-memory cache of the process that runs them; no compiled files are written to disk.
- **Fix:** Call `engine.warm(&app).await?` inside your web server's startup path if you want views precompiled before serving traffic. See [Performance and caching](performance.md#warming-the-cache-with-bladeenginewarm-and-bladecache).

### Component prop double-escaping looks different from PHP Laravel

- **Cause:** In PHP Laravel, `<x-card title="{{ $name }}" />` followed by echoing `{{ $title }}` inside a `@props(['title'])` component double-escapes `Salt & Pepper` into `Salt &amp;amp; Pepper`. Oxblade avoids double-escaping props while matching Laravel on forwarded attribute bags.
- **Fix:** Expect single escaping (`Salt &amp; Pepper`) for declared props. See [Getting started](getting-started.md#when-something-renders-differently) for all documented conformance differences.

### `ErrorKind::Limit` during rendering

- **Cause:** A template exceeded one of `Limits` (`depth`, `output`, `iterations`, `expansion`, `work`). Common culprits are recursive `@include` / `<x-...>` tags, rendering huge tables into a single string, repeating large `@stack` captures, or expensive loops over large strings or collections.
- **Fix:** Inspect `error.limit_kind()` and `error.chain` to find the tripped limit and repeating frame. Fix unintentional recursion first; if a legitimate report exceeds 8 MiB, 100,000 loop iterations, or the default evaluation work limit, raise the specific limit via `Options::default().with_limits(Limits::default().with_output(...))` or paginate the view.

### `Slots::marked` returns a plain-text render error

- **Cause:** `Slots::marked(name)` returns `MarkedHtml`, which represents trusted HTML, so calling it inside a plain-text render (`EnvironmentBuilder::plain_text(true)` or a mail text view) fails with `ErrorKind::Render` (`a plain-text slot is not trusted HTML`).
- **Fix:** Read plain-text slots with `Slots::text(name)` and escape them if forwarding into HTML.

### `MarkedHtml::from_trusted_bytes` returns `Ok(None)` or `Err(ErrorKind::Limit)`

- **Cause:** `Ok(None)` means the byte record was truncated, corrupted (BLAKE3 checksum mismatch), larger than the 16 MiB decode cap, encoded with an unsupported version byte, or violated an internal offset/marker invariant. `Err(ErrorKind::Limit)` means decoding or restoring the carrier exceeded the supplied `RenderBudget`'s work or output ceiling.
- **Fix:** For `Ok(None)`, treat the persisted snapshot as stale and remount the component rather than falling back to raw unvalidated markup. For `Err(ErrorKind::Limit)`, propagate the budget error or inspect `budget.remaining_work()` and `Limits::output`.

### Template closure call fails with missing arguments or cross-render error

- **Cause:** A template closure defined via `EnvironmentBuilder::closure_directive` was called with fewer arguments than its required parameter count (every position up to the last parameter without a default is required; extra arguments are ignored as in PHP), or was smuggled into a different render pass than the one that captured it.
- **Fix:** Supply every required argument in the closure call and invoke closures only within the render that created them. Run `blade:check` to catch missing required arguments statically.

## Next steps

- Check PHP-to-oxblade syntax equivalents in [Migrating from PHP](migrating-from-php.md).
- Inspect `blade:check` rules in [Typed views and checking](typed-views.md).
- See full working examples in the [Cookbook](cookbook.md).
