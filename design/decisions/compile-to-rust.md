# Compile-to-Rust mode (`oxblade::aot`)

## Decision

Add an ahead-of-time (AOT) Blade-to-Rust compiler inside `oxblade` (`oxblade::aot`) that compiles
`.blade.html` templates at Cargo build time (`build.rs`) into direct, type-checked Rust rendering
code without adding a separate crate, duplicating the Blade parser, or introducing a raw Rust
escape hatch.

## Context

In `0.4.3`, `#[derive(TemplateData)]` and `Environment::render_data` reduced the 1,000-row
`struct_to_html_1000` median from 541.6 µs to 227.8 µs (1.86× faster than MiniJinja 3.1). In
`0.5.0` Phase 1, opt-out Cargo features reduced standalone clean build time from 86.76 s to 32.13 s
and stripped release binary size from 12.6 MiB to 3.55 MiB.

However, the runtime interpreter still executes AST interpretation, dynamic scope layers, and
runtime value dispatch on every render. Compile-to-Rust template engines (Askama, Sailfish,
RustBlade compiled) lower templates to static Rust code that borrows caller structs directly,
achieving 24–85 µs on the 1,000-row loop and 336–379 KiB stripped binaries when the runtime
interpreter is dead-stripped.

## Design principles

1. **One Blade syntax, zero `@rust(...)` escape hatch.** AOT templates are parsed by the exact same
   `oxblade::compile::Program` lexer and parser used at runtime. No raw Rust blocks or alternate
   template extensions are accepted. Every valid AOT template renders identically under both
   `Environment` and `oxblade::aot`.
2. **Byte-identical dual-mode conformance.** Escaping (`escape_html_bytes`, double-encoding rules,
   trusted `Html` bypass, raw `{!! ... !!}` trust enforcement), scalar formatting (`bool` as
   `true`/`false`, `Option::None` as empty string, integer/float formatting), directive whitespace
   rules, `loop` metadata, `@forelse`, `@switch` fall-through, `@extends`/`@section`/`@yield`/
   `@parent`, `@include*`, `@each`, `@push`/`@prepend`/`@stack`/`@once`, anonymous `<x-...>`
   components with `@props`/slots/`attributes`, `@class`/`@style`/boolean HTML attributes, and
   `@json`/`@js` match the runtime engine byte-for-byte.
3. **Compile-time safety and runtime resource limits.**
   - Raw echo `{!! expr !!}` requires the `AotRaw` trait, implemented only for `oxblade::Html`,
     `Option<Html>`, references to them, compiled component slots (`AotSlot`), and attribute bags
     (`AotAttributes`). Passing a plain `String` or `&str` to `{!! ... !!}` fails to compile in
     `rustc`.
   - `AotBudget` enforces `Limits::output` (default 8 MiB) on every buffer write and
     `Limits::iterations` (default 100,000) on every loop iteration, returning `ErrorKind::Limit`
     on exhaustion.
   - All generated internal identifiers use the reserved `__oxblade_` prefix; template identifiers
     starting with `__oxblade_` are rejected at AOT compile time so templates cannot shadow or
     tamper with the output buffer or budget.
   - Static view inclusion, layout inheritance, and anonymous component expansion enforce a maximum
     static nesting depth (`Limits::default().depth`, 64) and reject static cycles at build time.
   - Template file paths are resolved strictly inside the configured view root using canonical path
     containment checks; symlinks or paths escaping the root are rejected.
4. **Zero new crates and zero parser duplication.** Because `oxblade-macros` cannot depend on
   `oxblade` without forming a Cargo dependency cycle, AOT codegen lives in `oxblade::aot` and is
   invoked from `build.rs`. `build.rs` writes `$OUT_DIR/oxblade_compiled.rs` and emits
   `cargo:rerun-if-changed=` directives for the views directory and every discovered `.blade.html`
   file so single-template edits trigger fast incremental rebuilds.

## Public API

### Build-time compilation (`build.rs`)

```rust
fn main() {
    oxblade::aot::Builder::new("resources/views")
        .compile()
        .expect("compile Blade templates");
}
```

`oxblade::aot::Builder` supports:
- `Builder::new(views_dir)` — configures the root directory containing `.blade.html` files.
- `Builder::out_file(path)` — overrides the default `$OUT_DIR/oxblade_compiled.rs` destination.
- `Builder::include_view(name)` / `Builder::exclude_view(name)` — optional view filtering when a
  project mixes AOT views with dynamic runtime-only views.
- `Builder::emit_rerun_if_changed(bool)` — enabled by default for `build.rs` incremental rebuilds.
- `Builder::compile()` — compiles all selected views and writes the generated Rust file.

For programmatic or test use without filesystem I/O, `oxblade::aot::compile_views(&BTreeMap<String, String>) -> Result<String>` generates the same Rust module directly from in-memory views.

### Runtime inclusion and rendering

Include the generated templates in application code:

```rust
oxblade::include_compiled_templates!();
```

The generated file defines three declarative macros in the current module:

1. **`bind_template!`** — implements `oxblade::aot::CompiledTemplate` for a user struct by
   automatically binding the template's free root variables to fields of `self`:

   ```rust
   struct Row { name: String, rank: usize }
   struct LoopPage<'a> { rows: &'a [Row] }

   bind_template!(LoopPage<'_> => "loop");

   let html = LoopPage { rows: &rows }.render()?;
   ```

   Generic structs are also supported: `bind_template!(impl<'a> LoopPage<'a> => "loop");`.
   `CompiledTemplate` provides `.render()`, `.render_with_limits(Limits)`, and
   `.render_into(&mut String, &mut AotBudget)`.

2. **`render_template!`** and **`render_template_into!`** — render a compiled view directly from
   named local arguments without declaring a wrapper struct:

   ```rust
   let html = render_template!("loop", rows = &rows)?;
   ```

## Lowering rules and supported subset

### Supported in AOT v1

- **Output:** literal text (coalesced), Blade comments, `@verbatim`, `{{ expr }}`, `{!! expr !!}`,
  `{{{ expr }}}`.
- **Control flow:** `@if`/`@elseif`/`@else`/`@endif`, `@unless`/`@endunless`, `@isset`/`@endisset`,
  `@empty`/`@endempty`, `@switch`/`@case`/`@break`/`@default`/`@endswitch` (with fall-through).
- **Loops:** `@foreach`, `@forelse`/`@empty`, `@for`, `@while`, `@break`/`@continue` (plain,
  conditional, and multi-level numeric depth via labeled Rust loops), and `loop` metadata
  (`index`, `iteration`, `remaining`, `count`, `first`, `last`, `even`, `odd`, `depth`, `parent`)
  allocated only when `loop` is referenced in the body.
- **Composition (static):** `@extends` / `@section` (`@endsection`, `@show`, `@append`,
  `@overwrite`) / `@yield` / `@parent` / `@hasSection` / `@sectionMissing`, `@include` /
  `@includeIf` / `@includeWhen` / `@includeUnless` / `@includeFirst` / `@each`, and
  `@push` / `@prepend` / `@pushOnce` / `@prependOnce` / `@stack` / `@hasStack` / `@once`.
- **Anonymous components (static):** `<x-name ...>...</x-name>` and self-closing `<x-name ... />`
  resolved from `components.<name>` (and `.index` / nested paths), with `@props(...)`, default
  `slot`, named `<x-slot:name>` / `<x-slot name="...">`, literal/bound/shorthand/escaped/bare/
  `@class`/`@style` attributes, and `attributes` bag (`merge`, `class`, `style`, `only`, `except`,
  `has`, `get`, `is_empty`, `is_not_empty`, echo).
- **HTML helpers:** `@class`, `@style`, `@checked`, `@selected`, `@disabled`, `@readonly`,
  `@required`, `@bool`, `@json`, `@js`.
- **Expressions and locals:** `@let` / `@code` pure statements (`let`, `let mut`, assignments),
  literals, single-segment paths, field access (`a.b`, `a?.b`), checked indexing (`a[i]`, `a?.[i]`),
  null coalescing (`??`), checked unary/binary operators, ranges (`..`, `..=`), `if` expressions,
  `match` expressions, tuples, lists, numeric casts, and allowlisted pure built-in methods/functions
  (`len`, `is_empty`, `is_not_empty`, `trim`, `trim_start`, `trim_end`, `to_uppercase`,
  `to_lowercase`, `to_ascii_uppercase`, `to_ascii_lowercase`, `starts_with`, `ends_with`,
  `contains`, `abs`, `min`, `max`, `e`, `nl2br`, `blank`, `filled`, `isset`, `empty`).

### Explicit build-time diagnostics for dynamic-only features

Constructs that require a live runtime `Environment` or `RequestContext` — dynamic view names
(`@include(expr)` where `expr` is not a string literal), `<x-dynamic-component>`, `@inject`,
`@auth`/`@guest`/`@can`/`@csrf`/`@method`/`@error`/`@vite`/`@lang`/`@choice`, custom runtime
directives/conditions/regions/structural instrumentation, and formatting helpers from
`laravel-rust-format-core` — produce a source-located `ErrorKind::Compile` diagnostic during AOT
compilation. Applications needing those constructs in a given view render that view through
`Environment` (and can exclude it from AOT compilation with `Builder::exclude_view`).

## Verification plan

1. **Dual-mode differential conformance:** compile a representative corpus of Blade templates
   (escaping, double-encode, trusted `Html`, loops with `loop` metadata and nested parents,
   `@forelse`, `@switch` fall-through, `@extends`/`@section`/`@yield`/`@parent`, `@include*`,
   `@each`, `@push`/`@stack`/`@once`, anonymous `<x-...>` components with `@props`/named slots/
   `attributes`, `@class`/`@style`/boolean attributes, `@json`/`@js`, expressions) in both
   `Environment::render_data` and `oxblade::aot` and assert byte-for-byte identical output.
2. **Compile-fail security tests:** verify `{!! plain_string !!}` fails to compile in `rustc`,
   `__oxblade_*` identifiers are rejected at AOT compile time, static include/extends/component
   cycles are rejected, and path traversal outside the view root is rejected.
3. **Runtime limit tests:** verify `AotBudget` enforces both `Limits::output` and
   `Limits::iterations` and returns `ErrorKind::Limit`.
4. **Benchmarks:** add `oxblade_compiled` to `benches/comparison/benches/engines.rs` and
   `benches/comparison/measure_build.sh`, measure warm render medians, clean build time,
   template-edit incremental rebuild time, and stripped binary size against Askama, Sailfish,
   RustBlade compiled, MiniJinja, and `oxblade_native`, and record the results in
   `design/PERFORMANCE.md`.
