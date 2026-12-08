# Architecture

How oxblade is built, the contracts between its parts, and who owns which paths. `design/SPEC.md` says what
the engine does; this file says where it lives. Update it in the same pull request that changes a contract.

## Pipeline

```text
source ──lexer──▶ tokens ──parser──▶ ast::Template ──(compile)──▶ Program ──renderer──▶ String
                                         ▲                            │
                       expression parser ┘          evaluator + library (values, operators, methods, helpers)
```

1. **Lexer** (`oxblade::lexer`): bytes to Blade tokens, in the compiler's phase order (`@verbatim` and
   `@php`/`@code` blocks, then comments, then component tags, then directives and echoes). It knows the
   directive table, the `\B@` rule, case-insensitive names, balanced arguments that respect strings, and
   records for each directive whether the newline after it is consumed (whitespace rules W2 to W12). A
   lossless mode keeps every byte, for the migration CLI. Registered tag namespaces lower to canonical
   x-tag names with original spans; the parser uses those spans to pair namespaced tags strictly.
   The migration CLI can register source namespaces in its lossless directive table and rename only
   the source prefix span while reusing component attribute translation.
2. **Expression parser** (`oxblade::syntax`): the expression language (spec, "Expressions") into
   `ast::Expr`, `@code` statements into `ast::Stmt`, patterns into `ast::Pattern`. Pratt parser with
   Rust's precedence, plus `??` and `?.`.
3. **Parser** (`oxblade::parser`): tokens into `ast::Template`, a tree of `ast::Node` with typed directive
   nodes and component nodes. Recovers after errors and reports all of them.
4. **Compiler** (`oxblade::compile`): resolves names, applies the whitespace rules that don't depend on
   data, expands template directives, specializes per input type when a `Shape` is known.
   A region is a source-spanned call site and an immutable body table entry. The compiler tracks
   the source order, imports and view-level whitespace of each entry independently.
   The same walk records structural placements and mount ordinals by node occurrence.
   Region entries share the defining program's structural plan.
5. **Renderer** (`oxblade::render`): runs a program against data layers and writes one output `String`.
   Owns scopes, the `loop` variable, sections, stacks, `@once`, fragments, components and slots, limits.
   Opted-in structural hooks publish request-local frame facts through the effective budget.
   Forwarding the frame handle across synchronous renderers does not share their sections.
6. **Evaluator** (`oxblade::eval`) and **library** (`oxblade::library`): values, operators with Rust's
   semantics, built-in methods and functions, collection methods, the `php::` bridge to
   `laravel-rust-format-core`, `format`, `filled`/`blank`/`isset`.

## Cargo features

The full template engine and the Laravel adapter compile with their default features. In `oxblade`,
`jiff`, `ulid`, `uuid` and `rust_decimal` add `Shape` support for those types. The formatting bridge
uses Jiff by default, and `carbon-locale-all` enables its full Carbon locale catalog. The
default-enabled `markdown` feature adds the Markdown string helpers to rendering and checking.

In `oxblade-laravel`, `mail` adds Markdown mail rendering and `route-named` lets apps register a resolver
for names outside the route alias table.

## Public API for 0.1

Rustdoc presents the environment and loader, values and shapes, diagnostics, extension points,
translation, attributes, and the checker. The compiler pipeline modules (`ast`, `lexer`, `syntax`,
`parser`, `compile`, `eval` and `render`) are hidden from the normal documentation. They remain
reachable for the workspace adapter, migration tooling, conformance harness and tests, and their
internal representations may evolve across patch releases. Use `Environment::parse_source` for
static checks with the configured compiler hooks. The `Helper` registration type is exported at the
crate root.

## Shared contracts (owned by WP01; change only with a note in the PR)

| Module | Contract |
| --- | --- |
| `span` | `Span { file: FileId, start: u32, end: u32 }`, `SourceMap` for line and column |
| `error` | `Error` (kind, message, span, help, chain of views and components), `LimitKind` (classification from the canonical diagnostic table without changing the public struct), `Result<T>` |
| `ast` | `Template`, `Node`, `Expr`, `Stmt`, `Pattern`, `ComponentAttr`, `DirectiveName` |
| `value` | `Value<'a>`: `Null`, `Bool`, `Int(i64)`, `Float(f64)`, `Str`, `Html` (trusted), borrowed `Json(&'a serde_json::Value)`, `List`, `Map` (ordered), `Object(Rc<dyn Object<'a>>)` for engine objects (loop, slot, attribute bag, date, paginator, errors, closure) |
| `loader` | `Loader` resolves sources, including anonymous components. The defaulted `load_entry` hook lets an adapter keep a host-selected entry view separate from nested lookups. Standalone region entry calls `load` with a registered catalogue key and checks the returned source revision. The defaulted `compile_with_config` hook scopes shared caches by opaque `CompileConfig`. |
| `region` | Package registration, opaque loader-key selections, invocation scope and state, charged captures |
| `engine` | `Environment` builder and `render(name, data) -> Result<String>` |

## Ownership

| Path | Work package |
| --- | --- |
| `crates/oxblade/src/{span,error,ast,lexer,syntax,parser}.rs` and their folders | WP01 foundation |
| `crates/oxblade/src/encode/` | WP03 encoders |
| `crates/oxblade/src/attributes/` | WP04 attribute bag |
| `crates/oxblade/src/shape/`, `crates/oxblade-macros/` | WP05 shape |
| `crates/oxblade-cli/` | WP06 migration CLI |
| `crates/oxblade/src/{value,eval,library}` | WP07 evaluator and library |
| `crates/oxblade/src/library/collections/` | WP08 collections |
| `crates/oxblade/src/{compile,render,engine,loader}` | WP09 renderer |
| `crates/oxblade/src/render/components/` | WP10 components |
| `crates/oxblade-laravel/` | WP11 adapter |
| `crates/oxblade/src/check/` | WP12 checker |
| `conformance/` | WP02 harness (cases are added by every work package) |

## Contract notes from WP01

- Spans are half-open UTF-8 byte ranges. Template parsing returns a partial tree plus ordered diagnostics, so `check` can report every error in a file.
- Directive and component operations are typed; custom inline directives keep their original argument span for template directives.
- A registered function block lexes as a custom opener carrying its expected closing name, and a
  closing token. The parser lowers it to `NodeKind::Block` with `BlockKind::Custom` so compiler
  passes and the checker still visit its nested nodes. The opaque `CompileConfig` carries the
  inline names and newline policy, condition names (which determine their derived names), block
  opener/closer pairs and lazy registrations, tag namespaces, the component tag setting, template
  directive text, and ordered stable identities for identified source hooks and echo transforms.
  Shared loaders partition their program cache by the full configuration, prepared source and file ID.
  The same compiler walk lowers opt-in structural marker placements from parser
  token boundaries into a private occurrence-indexed plan. The public AST and
  checker scopes do not acquire marker nodes. A precompiler match may come
  from an argument rather than the statement name. A prefix on a generated
  component or slot directive maps through the preparation ledger to its
  authored tag. The marker cache identity includes the component registration
  metadata and source-specific anonymous view names used for that projection.
  The loader's metadata-only marker lookups must not read or execute
  component templates. Prefixes before a branch or terminator
  belong to the preceding body. A suffix after a branch header
  belongs to the branch it starts. The renderer writes sites only on the
  selected execution path, keeping ordinary capture data marker-free.
  `MarkedHtml` owns stock HTML and an optional ledger of comment sites,
  close-tag newline omissions and view-trim whitespace, all in clean byte
  coordinates. Typed splices rebase the ledger without scanning output.
  Only explicit marked writers accept it, and only HTTP finalization applies it.
  Smart-key loops consume the same statement simulation and the text recipes
  use its prepared coordinates. Static mount ordinals are assigned after
  visiting slot bodies. Runtime frames belong to an explicit response, not
  the cached program.
  Template expansions go through the same loader hook, passing the prepared text and a compiler
  callback over the generated token stream. Render-local cache keys use the exact source name
  and text so different views with the same diagnostic name retain distinct spans. The environment
  cache also retains the prepared diagnostic file for transformed programs. The parser shares one
  echo rewrite counter across template and component attribute echoes and maps rewritten spans to
  UTF-8 boundaries in the original echo body. Private source-map metadata keeps the mapped name
  token of each rewritten field access without changing the AST variant. Cached programs retain
  this metadata and the rewritten echo ranges. The source map excludes those ranges and
  other generated text from checker fixes. A budgeted cold compilation meters each echo replacement
  before using it. Unidentified closure hooks still run on each render.
- Custom function directives reuse the call parser's `ExprKind::NamedArgument`. The evaluator
  pairs the original expression slice with ordered values for the callback, so labels and spans
  are available without adding metadata to `Value` or changing evaluator dispatch.
- Eager and lazy function blocks use the same AST and checker. The renderer gives lazy callbacks
  a single-use borrow of the capture operation while their context and output share the render's
  stack state and budget. The output writer keeps the original lazy capture allocation alive until
  it uses the one-time forwarding credit or the callback ends.
- `Value<'a>` borrows JSON nodes, uses `Cow<str>` for plain strings and trusted HTML, keeps lists in vectors and maps in insertion-ordered maps, and holds render-local objects behind `Rc`.
- The Laravel adapter represents numbered pagination entries as render objects. The checker
  tracks the URL range's integer keys and string values without treating it as an ordinary map.
- Objects may implement `display_text()` to borrow their existing printable text. The borrowed text must agree
  with `display()`. The default leaves formatting to `display()`. The loop's internal typed state is exposed
  through its existing ordered map when a template consumes the complete value.
- The parser applies the whitespace rules that don't depend on data; the renderer owns W6 (slot trimming) and W9 (view `ltrim`).
- `RequestContext::budget` can carry a request-local `RenderBudget` across environments. The renderer
  charges writes, loop iterations and bounded collection expansion and tracks active view depth on
  that budget. Host finalizers can charge bytes and entries against the same budget.
- Selected-render attachments are keyed by Rust type in a private typed field on `RequestContext`
  and survive budget replacement without colliding with application `context` keys.
- A request budget can optionally carry a `RenderState` for several renderers. The state synchronizes
  stacks, once keys, and, with explicit opt-in, completed sections. Shared implicit once keys use a
  source revision and byte range instead of renderer-local file IDs. Compile cache keys do not include
  runtime state. See [WP57](decisions/wp57-shared-render-state.md) and [WP73](decisions/wp73.md).
- A synchronous render chain can start its local budget from a `SharedBudget`. Output, iterations
  expansion and evaluation work then also debit an atomic pool shared across threads. Active depth and child ceilings
  stay local. The Laravel response wrapper can opt its initial render into that pool.
  See [WP62](decisions/wp62-shared-budget.md) and [WP63](decisions/wp63.md).
- The Laravel adapter passes an explicit budget through the framework's synchronous
  `View::render` using a one-shot handoff, consumed before any Blade callbacks run. See
  [nested Laravel views](decisions/laravel-nested-views.md).
- Evaluator dispatch passes the active output, expansion and data-depth caps to built-in operations.
  The engine uses its configured render depth as the cap for built-in traversal. Captured evaluators retain these limits.
- Owned lists and maps have a 128-container ceiling to protect Rust's recursive cloning and destruction
  before built-in traversal limits can apply. The engine dismantles oversized inputs iteratively. An expression
  reading a rejected field receives `Limit` with its span and the message `owned render data depth limit exceeded`.
  Direct component renders validate the whole prop map before binding its values.
  `data_json` bounds Serde traversal for core typed views and adapter model and override preparation.
  The adapter uses the same ceiling for JSON fields before constructing borrowed runtime values.
  Individual template operations can apply smaller depth limits.

- Template renderers can select several fragments from one pass. Captures retain insertion order and named
  duplication is checked against the final output limit. A debug-enabled render may end with
  `ErrorKind::DebugAbort`, which carries bounded values and the original directive's source span.

`design/STATUS.md` lists every work package, its Linear issue and its state.

For bound regions, loaders with distinct root and include resolution may
implement `region_source_uses_root_lookup` and `load_region_source`. The selection retains
that lookup kind and core uses it to reopen the defining source. Unbound
selections still use `Loader::load` exactly as before.

Trusted region descriptors retain both source revisions, a deterministic digest of
`CompileConfig`, the lookup and output modes, and the exact compiled entry. Re-minting
checks these against the current catalogue and compiler without entering the renderer.
Compile-only validation uses `Loader::load_region_source_bounded`. Loaders that
do not implement bounded source loading cannot re-mint or preflight selections.
See [WP75](decisions/wp75.md).

## Restricted environments

`EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build()` builds a standalone
`RestrictedEnvironment` with no `Deref` to `Environment`, no loader, no custom registrations and
no raw program API. Every `check_str` and `render_str` call initializes four separate monotonic
phase budgets:

- **P (Preparation):** source length check (`<= 64 KiB`), single-slot cache probe and exact byte
  comparison, permit recheck probe, and full iterative JSON data preflight (depth, total values,
  container width, per-string and total text bytes, and bounded number inspection safe under
  `serde_json/arbitrary_precision` feature unification).
- **C (Compile and admission):** fail-fast restricted lexing (no recovery table allocation,
  debited Blade tokens), restricted parsing (enclosing template depth, syntax recursion depth,
  bottom-up AST height before boxing/linking, cumulative syntax tokens, AST node count, and
  rejection of operands on no-arg separators and closers), line index construction, and exhaustive
  AST admission rejecting executable side tables and every unlisted AST variant.
- **E (Evaluation):** a dedicated executor that accepts only the private `CheckedProgram` handle
  minted by admission, borrows JSON values without cloning collections, performs explicitly
  charged object scans and metered string comparisons, uses exact mixed numeric equality, skips all
  ambient lookup (`errors`, `user`, `loop`), and buffers output privately until `Ok`.
- **D (Diagnostic):** reserved up front so even an exhausted phase formats one bounded (`<= 256`
  UTF-8 byte) diagnostic with `<inline>:line:col` location (CRLF counted as one newline, Unicode
  scalar column) without leaking values, keys or source text.

One environment-local cache slot stores at most one admitted `CheckedProgram` up to 2 MiB, keyed
by environment ID, policy revision, compile configuration, source name, file ID and exact prepared
bytes. A nonblocking atomic compile permit allows at most one cold compilation in flight per
environment; replaced handles are dropped outside the mutex with prepaid teardown credit.
See [Restricted policy](decisions/restricted-policy.md).
