# Compile-to-Rust mode (`oxblade::aot`)

Compile static `.blade.html` templates into Rust code at build time so renders read Rust struct fields directly with no interpreter loop, no JSON conversion, and active resource limits.

## When to use compile-to-Rust mode

Oxblade supports two rendering modes for the same `.blade.html` syntax:

- **Runtime `Environment`** — loads templates dynamically from disk or memory, supports custom directives, service injection (`@inject`), dynamic components (`<x-dynamic-component>`), Laravel request helpers (`route()`, `@csrf`, `@auth`, `@can`), regions, and hot reload without recompiling Rust.
- **Ahead-of-time `oxblade::aot`** — parses `.blade.html` files in `build.rs` with oxblade's own parser, resolves static `@extends`, `@include*`, `@each`, and anonymous `<x-...>` components at build time, and emits Rust code that reads your struct fields directly while keeping HTML escaping, compile-time `AotRaw` trust enforcement, and `AotBudget` output/iteration caps.

Both modes share the same lexer, parser, HTML escaper, and `@json`/`@js` encoders. Templates can mix both modes in one crate using `Builder::include_view` or `Builder::exclude_view`.

## Setup

Add `oxblade` to both `[dependencies]` and `[build-dependencies]` (disabling default features keeps clean build times and release binaries small when formatting, Markdown, checking, or structural markers are not needed):

```toml
[dependencies]
oxblade = { version = "0.5", default-features = false }

[build-dependencies]
oxblade = { version = "0.5", default-features = false }
```

Create `build.rs` to compile `.blade.html` files under `resources/views`:

```rust
fn main() {
    oxblade::aot::Builder::new("resources/views")
        .compile()
        .expect("compile Blade templates");
}
```

`Builder::compile` walks `resources/views` deterministically, rejects symlinks or paths that escape the root directory, emits `cargo:rerun-if-changed=` directives for incremental rebuilds, and writes `$OUT_DIR/oxblade_compiled.rs` only when the generated code changes.

Include the generated macros in your crate root (or module) and bind Rust structs to view names with `bind_template!`:

```rust
use oxblade::aot::CompiledTemplate;

oxblade::include_compiled_templates!();

struct Row {
    name: String,
    rank: usize,
}

struct ListingView<'a> {
    title: &'a str,
    rows: &'a [Row],
}

bind_template!(impl<'a> ListingView<'a> => "listings.index");

fn render_listing(title: &str, rows: &[Row]) -> oxblade::error::Result<String> {
    ListingView { title, rows }.render()
}
```

For ad-hoc renders without declaring a struct, call `render_template!` or `render_template_into!`:

```rust
use oxblade::aot::AotBudget;

let html = render_template!("listings.index", title = "Cities", rows = &rows)?;

let mut buf = String::new();
let mut budget = AotBudget::default();
render_template_into!("listings.index", &mut buf, &mut budget, title = "Cities", rows = &rows)?;
```

## Escaping, trusted HTML, and resource limits

- **`{{ expr }}` and `{{{ expr }}}`:** escape untrusted strings through oxblade's HTML escaper (`double_encode = true` by default; `{{{ expr }}}` always double-encodes). Configure `double_encode = false` via `AotBudget::new(limits).with_double_encode(false)` and `CompiledTemplate::render_into`.
- **`{!! expr !!}` compile-time trust boundary:** raw echoes require a type implementing `oxblade::aot::rt::AotRaw` (`oxblade::shape::Html`, `AotSlot`, `AotAttributes`, and their `Option`/reference forms). Passing a plain `String` or `&str` to `{!! ... !!}` is a Rust compile error.
- **No raw Rust escape hatch:** `oxblade::aot` parses only standard `.blade.html` templates through oxblade's parser; arbitrary raw Rust injection is not supported, and identifiers starting with `__oxblade_` are rejected.
- **Active budgets:** `CompiledTemplate::render()` enforces `Limits::default()` (`output` byte cap and `iterations` cap across `@foreach`, `@forelse`, `@for`, `@while`, and `@each`), returning `ErrorKind::Limit` if exceeded. Pass custom limits with `render_with_limits(limits)`.

```rust
use oxblade::{aot::CompiledTemplate, engine::Limits};

let limits = Limits::default().with_output(64 * 1024).with_iterations(5_000);
let html = view.render_with_limits(limits)?;
```

## Supported subset and selective compilation

`oxblade::aot` compiles:

- Static HTML, comments (`{{-- ... --}}`), and `@verbatim`
- Escaped, legacy, and raw echoes (`{{ }}`, `{{{ }}}`, `{!! !!}`)
- `@if`, `@elseif`, `@else`, `@unless`, `@isset`, `@empty`, and `@switch` / `@case` / `@break` / `@default` (with fall-through)
- `@foreach`, `@forelse` / `@empty`, `@for`, `@while`, lazy `loop` metadata (including `loop.parent`), and `@break` / `@continue` (conditional and multi-level)
- Static `@extends`, `@extendsFirst`, `@section` (`@endsection`, `@show`, `@append`, `@overwrite`), `@yield`, `@parent`, `@hasSection`, and `@sectionMissing`
- Static `@include`, `@includeIf`, `@includeWhen`, `@includeUnless`, `@includeFirst`, and `@each`
- `@push`, `@prepend`, `@pushOnce`, `@prependOnce`, `@pushIf` / `@elsePushIf` / `@elsePush`, `@stack`, `@hasStack`, and `@once`
- Static anonymous `<x-...>` components with `@props`, default `slot`, named `<x-slot:...>` / `<x-slot name="...">`, and `attributes` (`merge`, `class`, `style`, `only`, `except`, `has`, `get`)
- `@class`, `@style`, `@checked`, `@selected`, `@disabled`, `@readonly`, `@required`, `@bool`, `@json`, `@js`, `@let`, `@code`, and built-in helpers `e()`, `nl2br()`, `isset()`, `empty()`, `blank()`, `filled()`

Constructs that depend on a live runtime environment — `@inject`, `<x-dynamic-component>`, `@auth` / `@guest` / `@can`, `@aware`, `@use`, dynamic view names (`@include(view_var)`), custom directives, regions, and Laravel framework helpers — return `ErrorKind::Compile` in `build.rs`. Use `Builder::include_view` or `Builder::exclude_view` to keep those views on `Environment` while compiling static views ahead of time:

```rust
oxblade::aot::Builder::new("resources/views")
    .exclude_view("admin.dynamic_dashboard")
    .compile()
    .expect("compile static Blade views");
```

## Next steps

- Compare compiled and runtime render timings, clean build times, and binary sizes in [Performance and caching](performance.md).
- Review escaping rules and threat boundaries in [Template safety](template-safety.md).
