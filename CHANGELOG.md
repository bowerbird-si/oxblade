# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.9.0] - 2026-12-27

### Changed

- **Breaking:** `oxblade-laravel` now requires `laravel-rust` `0.7` (and `laravel-rust-core` `0.7`),
  tested against `laravel-rust` `0.7.0`, and `oxblade`'s optional `format` feature now uses
  `laravel-rust-format-core` `0.5` (`0.5.0`). No template, directive, expression or generated-code
  behaviour changes.

  Before (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.5"
  oxblade = "0.8"
  oxblade-laravel = "0.8"
  ```

  After (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.7"
  oxblade = "0.9"
  oxblade-laravel = "0.9"
  ```

## [0.8.0] - 2026-12-22

### Changed

- **Breaking:** `oxblade-laravel` now requires `laravel-rust` `0.5` (and `laravel-rust-core` `0.5`),
  tested against `laravel-rust` `0.5.0`, and `oxblade`'s optional `format` feature now uses
  `laravel-rust-format-core` `0.4` (`0.4.0`) (#203).

  Before (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.4"
  oxblade = "0.7"
  oxblade-laravel = "0.7"
  ```

  After (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.5"
  oxblade = "0.8"
  oxblade-laravel = "0.8"
  ```

## [0.7.0] - 2026-12-17

### Changed

- **Breaking:** `oxblade-laravel` now requires `laravel-rust` `0.4` (and `laravel-rust-core` `0.4`),
  tested against `laravel-rust` `0.4.0` (#201).

  Before (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.3"
  oxblade = "0.6"
  oxblade-laravel = "0.6"
  ```

  After (`Cargo.toml`):

  ```toml
  [dependencies]
  laravel-rust = "0.4"
  oxblade = "0.7"
  oxblade-laravel = "0.7"
  ```

- **Breaking:** `oxblade-laravel` now depends on `oxblade` with `default-features = false` and
  forwards `oxblade`'s opt-out Cargo features (`default = ["markdown", "format", "check", "derive", "structural"]`,
  plus `mail = ["dep:oxblade-mail", "markdown"]` and `route-named`) (#168, #201).
  - Crates that use `oxblade-laravel` with default features keep the exact same API surface.
  - Crates that depend on `oxblade-laravel` with `default-features = false` now receive only the
    minimal runtime adapter (`BladeEngine`, `BladeServiceProvider`, `RecordedView`, request-scoped
    rendering, `blade:cache`, and `oxblade::Shape` on `Abilities`), without pulling `comrak`,
    `finl_unicode`, or `oxblade-macros`. Re-enable only the features you use:
    - `structural` for `StructuralInstrumentation` and `EnvironmentBuilder::structural_instrumentation`
      (smart keys and structural HTML markers/instrumentation; `StructuralRender` and marked/region
      APIs remain available with `default-features = false`);
    - `check` for `BladeCheck`, `CheckResult`, `check()`, `BladeEngine::template_check`, and the
      `blade:check` command;
    - `format` / `markdown` for formatting helpers, `EnvironmentBuilder::clock`, and Markdown
      rendering;
    - `derive` for `#[derive(Shape, View, Shared, TemplateData)]`.

  Before (`Cargo.toml`, structural-only consumer opting out of Markdown and proc-macros):

  ```toml
  [dependencies]
  oxblade = { version = "0.6", default-features = false, features = ["structural"] }
  oxblade-laravel = "0.6"
  ```

  After (`Cargo.toml`):

  ```toml
  [dependencies]
  oxblade = { version = "0.7", default-features = false, features = ["structural"] }
  oxblade-laravel = { version = "0.7", default-features = false, features = ["structural"] }
  ```

- `oxblade::extend::Signature`, `AttributeBagMethod`, `AttributeBagMethodContext`,
  `EnvironmentBuilder::attribute_bag_method`, and
  `Environment::{registered_include_alias, registered_component_alias, anonymous_component_candidates}`
  are now available without the `check` feature (`Signature` remains re-exported as
  `oxblade::check::Signature` when `check` is enabled). Minimal consumers registering
  `AttributeBagMethod` without `check` should import `oxblade::extend::Signature` (#168, #201).

### Documentation

- Refresh `design/PERFORMANCE.md` and `docs/performance.md` benchmarks, record the 602,431-execution
  ASan fuzz pass (`lex_parse`, `expressions`, `render`, `restricted`), and update
  `design/threat-model.md` for `0.5.0`–`0.6.6` hardening changes (#199).

## [0.6.6] - 2026-12-14

### Documentation

- Expand crate rustdoc and `docs/` coverage across `oxblade`, `oxblade-laravel`, and `oxblade-mail`:
  - Add 33 runnable doc-tests (60 total across the workspace) covering core rendering,
    `AttributeBag`, encoders, resource limits and `SharedBudget`, `RestrictedPolicy::v1`,
    `TemplateData`, template closures, `Checker` and `TemplateCheck`, formatting helpers,
    `PrecompilerContext`, `AttributeBagMethod`, `ForwardedKeys`, `RequestContext::clone_host_state`,
    `oxblade-mail`, and `oxblade-laravel` hooks (#197).
  - Document all 124 built-in directives in `docs/` (adding legacy `@component`/`@componentFirst`/
    `@slot`…`@endslot`, `@elseauth`/`@elseguest`/`@elsecanany`/`@elsecannot`, block
    `@lang … @endlang`, `@vite`, `@viteReactRefresh`, and `@fonts`) plus `0.5.0`–`0.6.5` APIs and
    three new tested cookbook recipes (#197).

## [0.6.5] - 2026-12-14

### Added

- Add `oxblade::engine::RequestContext::clone_host_state<'b>(&self) -> RequestContext<'b>` to
  clone host-configured state (`budget`, `environment`, `locale`, and private context attachments)
  into a fresh `RequestContext` with empty `session`, `old_input`, `context`, `errors`,
  `abilities`, and `user` fields so downstream wrappers can populate compacted or validated maps
  without first cloning the caller's original maps (#194, #195).

## [0.6.4] - 2026-12-14

### Added

- Add a package template-check hook to `blade:check` so companion packages can inspect visited
  templates and report `oxblade::check::Diagnostic` entries without exposing `oxblade::ast`:
  - `oxblade::check::{TemplateCheck, TemplateCheckContext, HtmlAttribute, HtmlAttributeValue, DiagnosticHandle}`
    with `TemplateCheckContext::view_name()`, `source_name()`, `source()`, `file()`,
    `html_attributes()`, `emit(...)`, `error(...)`, `warn(...)`, `unchecked(...)`, and
    `DiagnosticHandle::note(...)` / `fix(...)`.
  - Registration via `EnvironmentBuilder::template_check`,
    `EnvironmentBuilder::add_template_check`, `Checker::add_template_check`,
    `oxblade_laravel::BladeEngine::template_check`, and `oxblade_laravel::BladeCheck::template_check`
    (#183, #191).

## [0.6.3] - 2026-12-13

0.6.2 was tagged but never published; 0.6.3 contains its changes (#173, #179).

### Fixed

- Match Laravel 13.45 `MessageBag::has()` and `@error` semantics on `errors`: treat empty string
  first messages (`""`) as absent, accept `None`, empty lists, variadic keys, and list keys (with
  non-empty lists requiring all keys to match), support linear-time `Str::is`-style `*` wildcards,
  meter native sequence/object lookups against the render work budget, and align `blade:check`
  `errors.has(...)` signatures with runtime argument handling (#173, #186).
- Reduce debug-build stack frame sizes across `oxblade-laravel` (`BladeEngine::render_template`,
  `render_framework_template`, `nested::dispatch`) and `oxblade` (`Renderer`, `Eval`) by splitting
  non-recursive phases into `#[inline(never)]` helpers and boxing large per-render structs so
  recursive directives calling `render_view_with_request` hit the view render depth limit cleanly
  instead of overflowing the thread stack (#179, #187).

## [0.6.1] - 2026-12-12

### Fixed

- Enforce the active output byte limit (`oxblade::engine::Limits::with_output`, 8 MiB default)
  before allocating in `str::to_base64`, `.to_base64()`, `php::base64_encode`, and `php::bin2hex`,
  failing with `oxblade::error::LimitKind::Output` both during renders and in direct
  `oxblade::formatting::function` / `oxblade::formatting::method` calls (#177, #184).
- Format unsigned 64-bit JSON integers above `i64::MAX` (`(i64::MAX, u64::MAX]`) exactly via
  `serde_json::Number::as_u64` instead of rounding through `f64` when echoing (`{{ n }}`,
  `{{{ n }}}`, plain-text renders, component attribute echoes) or calling
  `oxblade::value::Value::display` (#178, #184).

## [0.6.0] - 2026-12-11

`oxblade-laravel` requires `laravel-rust` 0.3.

### Changed

- **Breaking:** `oxblade-laravel` now requires `laravel-rust` 0.3 (was 0.2) (#181).

### Migration from 0.5

Standalone `oxblade` consumers that do not depend on `oxblade-laravel` need only update the crate
version to `0.6`; no API changes were made.

Applications using `oxblade-laravel` must upgrade `laravel-rust` to `0.3` alongside `oxblade`:

Before:

```toml
[dependencies]
laravel-rust = "0.2"
oxblade = "0.5"
oxblade-laravel = "0.5"
```

After:

```toml
[dependencies]
laravel-rust = "0.3"
oxblade = "0.6"
oxblade-laravel = "0.6"
```

## [0.5.2] - 2026-12-10

### Fixed

- Bound nested collection handle wrapping on `php::collect(...)` values strictly to each
  operation's nesting depth (`0` for `group_by([])`, path-list length for multi-path `group_by`,
  and `1` for `chunk`, `chunk_by`, `chunk_while`, `sliding`, `split`, `split_in`, `partition`, and
  `map_to_groups`) so plain array elements are never silently promoted to mutable handles and
  multi-path `group_by` wraps inner groups properly; forward the live handle rather than a plain
  snapshot to `pipe`, `pipe_through`, `when`, `unless`, `when_empty`, `when_not_empty`,
  `unless_empty`, and `unless_not_empty` callbacks; and mutate handles in place for `get_or_put`
  (preserving re-entrant mutations inside fallback closures), `offset_set`, and `offset_unset`
  (metering `O(N)` tail-shift work against `oxblade::engine::Limits::with_work`) (#172).
- Document directive spellings inside quoted `{{ … }}` echoes staying literal as a deliberate
  deviation from Laravel's PHP-source statement pass, paired with a Laravel-oracle-checked
  conformance case (#174, #175).

## [0.5.1] - 2026-12-08

### Added

- Add `oxblade::extend::ForwardedKeys` (`Unavailable` and `Recorded(&BTreeSet<String>)`, with
  `as_recorded`, `is_unavailable`, and `contains`) and
  `oxblade::extend::ComponentContext::forwarded_keys()` so class and prefix components can inspect
  the exact post-merge attribute keys introduced by spread `AttributeBag`s (`{{ attributes }}`,
  `{{ bag }}`, `:attributes`) for any tag opener, including tags generated by template directives
  and `<x-dynamic-component>`, outside template-writable bindings (#169).

## [0.5.0] - 2026-12-08

### Migration from 0.4

Crates depending on `oxblade = "0.5"` with default features enabled keep the full API surface and
need no changes. Crates that disabled default features in `0.4.x` (`default-features = false`,
which previously only disabled `markdown`) now also disable `derive`, `format`, `check`, and
`structural`. Opt back into the subset you use:

Before:

```toml
[dependencies]
oxblade = { version = "0.4", default-features = false }
```

After (for example, keeping derive macros without formatting, Markdown, checker, or PCRE2):

```toml
[dependencies]
oxblade = { version = "0.5", default-features = false, features = ["derive"] }
```

To keep the exact `0.4.x` `default-features = false` feature set without Markdown:

```toml
[dependencies]
oxblade = { version = "0.5", default-features = false, features = ["derive", "format", "check", "structural"] }
```

### Changed

- **Breaking:** split `derive`, `format`, `check`, and `structural` into opt-out Cargo features
  alongside `markdown` (all five remain enabled in `default` features, so crates using
  `oxblade = "0.5"` keep the full API surface). Consumers that previously set
  `default-features = false` (which only disabled `markdown` in `0.4.x`) now opt in explicitly to
  the subset of `derive`, `format`, `check`, and `structural` they use. Disabling all five leaves
  `oxblade` with only six core dependencies (`serde`, `serde_json`, `indexmap`, `blake3`,
  `inventory`, `xxhash-rust`), reducing standalone clean release build time by 63% and stripped
  binary size by 72% (#164).

### Added

- Add ahead-of-time compile-to-Rust mode (`oxblade::aot`) with `oxblade::aot::Builder`,
  `oxblade::aot::compile_views`, `oxblade::aot::CompiledTemplate`, `oxblade::aot::AotBudget`,
  `oxblade::include_compiled_templates!`, and generated `bind_template!`, `render_template!`, and
  `render_template_into!` macros (#165).
- Compile static `.blade.html` views — including `@extends`/`@section`/`@yield`/`@parent`,
  `@include*`, `@each`, `@push`/`@prepend`/`@stack`/`@once`, `@foreach`/`@forelse` with `loop.*`,
  `@switch`, `@class`/`@style`, `@json`/`@js`, and anonymous `<x-...>` components with `@props`,
  `<x-slot>`, and `attributes` — directly into typed Rust code with active `AotBudget` output,
  iteration, and expansion limits, compile-time `oxblade::aot::rt::AotRaw` trust enforcement for
  `{!! ... !!}`, checked non-panicking indexing and arithmetic, and dual-mode byte-for-byte HTML
  parity with runtime `oxblade::engine::Environment` (#165).

## [0.4.3] - 2026-12-08

### Added

- Add zero-copy native Rust template data access via `oxblade::TemplateData`,
  `#[derive(TemplateData)]`, `Environment::render_data`, `Value::borrowed`,
  `Value::borrowed_map`, and `oxblade::native::to_value_map`, allowing templates to read typed Rust
  structs, maps, slices, `Cow<'_, T>`, `Html`, `Text`, and `#[serde(...)]` field/container
  attributes directly without converting the data graph through `serde_json::Value`, with direct
  `#[oxblade::methods]` dispatch and parity across collections, `@json`/`@js`, Serde
  deserialization of component props and method arguments, `AttributeBag`, and active render
  resource limits (#162).
- Add static checker visibility for `#[oxblade::methods]` (`Environment::register_method_types`,
  `Environment::configure_checker` method registration with exact-arity checking, and
  `BladeEngine::methods` in `oxblade-laravel`) so `blade:check` validates method existence,
  arity, argument types, and chained return types against `#[derive(Shape)]` types (#160).
- Add native/borrowed receiver support for `#[oxblade::methods]` (`#[oxblade::methods(native)]`,
  lifetime-parameterized receiver impl blocks, `oxblade::extend::MethodInvoke`,
  `borrowed_receiver`, `owned_receiver`, `borrowed_methods`, and `owned_methods`), plus
  `oxblade::encode::EncodeError::Serialize` for propagating deferred serialization and limit
  errors from lazily projected receivers (#160).

### Fixed

- Bound recursive snapshot traversal in `Value` JSON encoding with shared entry, output, and
  ancestor cycle tracking so cyclic collections and deeply shared DAGs fail fast under active
  render limits (#162).

## [0.4.2] - 2026-12-08

### Added

- Add render-scoped PHP collection handles (`php::collect(...)`, `php::collection_wrap(...)`, and
  `php::collection_empty()`, lowered by `oxblade-cli` from `collect()` and
  `Collection::{make, wrap, empty}`) for migrated templates so in-place mutating collection
  methods (`put`, `push`, `add`, `prepend`, `unshift`, `forget`, `transform`, and index
  assignment) share state across copies, `@include`, `@aware`, and `@each` while preserving
  pure-method semantics, `all()`/`to_array()` snapshots, `===` vs `==` parity, and active render
  resource limits (#122).
- Add `oxblade::extend::PrecompilerContext` (`tag_namespaces()` and `tag_namespace()`) alongside
  `EnvironmentBuilder::precompiler_with_context` and
  `EnvironmentBuilder::precompiler_with_context_and_registration` so precompilers can inspect the
  environment's finalized tag-namespace map, including namespaces registered later by the
  application.
- Add `ComponentOpener::source_name()` and `ComponentOpener::namespace()` so component callbacks
  can inspect the exact tag spelling and custom tag namespace written in the calling template
  source across aliases, embedded Blade comments, template-directive openers, and
  `<x-dynamic-component>` dispatch.

## [0.4.1] - 2026-12-08

### Added

- Add `oxblade::extend::ComponentOpener` and `ComponentContext::opener()` so prefix and class
  component callbacks can inspect the original calling template tag (`name()`, `self_closing()`,
  and `is_dynamic()`), preserved across aliases and `<x-dynamic-component>` dispatch and returning
  `None` when invoked programmatically from Rust without a template tag.

## [0.4.0] - 2026-12-08

### Migration from 0.3

1. **`#[non_exhaustive]` on `Limits`, `Options`, `RequestContext`, and `Checker`:** replace struct
   literals with `Default::default()` (or `Limits::new()`, `Options::new()`, `RequestContext::new()`,
   `Checker::new(...)`) and mutate fields or use the fluent builders (`Limits::with_*`,
   `Options::with_*`, `RequestContext::with_*`):

   Before:

   ```rust
   let limits = Limits {
       depth: 64,
       output: 4 * 1024 * 1024,
       iterations: 100_000,
       expansion: 100_000,
   };
   let options = Options {
       limits,
       ..Options::default()
   };
   let request = RequestContext {
       locale: Some("en".into()),
       ..RequestContext::default()
   };
   ```

   After:

   ```rust
   let limits = Limits::default().with_output(4 * 1024 * 1024);
   let options = Options::default().with_limits(limits);
   let request = RequestContext::default().with_locale("en");
   ```

2. **Finite default work limit (`DEFAULT_WORK_LIMIT`):** `Limits::default().work` and
   `EnvironmentBuilder` now default to `DEFAULT_WORK_LIMIT` (`1 << 30`, ~1.07 billion work units)
   instead of `UNLIMITED_WORK_LIMIT` (`usize::MAX`). Templates that legitimately exceed the default
   budget can opt back into a higher ceiling or unlimited work:

   Before:

   ```rust
   let env = Environment::builder(loader).build(); // unlimited work in 0.3
   ```

   After:

   ```rust
   let env = Environment::builder(loader)
       .work_limit(UNLIMITED_WORK_LIMIT)
       .build();
   // Or via Options / RenderBudget:
   let options = Options::default().with_limits(Limits::default().unlimited_work());
   ```

3. **Infallible `RequestContext` typed attachments:** `RequestContext::with_context_attachment` and
   `RequestContext::context_attachment` moved out of the context map into a private typed field and
   no longer return `Result`:

   Before:

   ```rust
   let request = RequestContext::default().with_context_attachment(state)?;
   let state = request.context_attachment::<MyState>()?;
   ```

   After:

   ```rust
   let request = RequestContext::default().with_context_attachment(state);
   let state = request.context_attachment::<MyState>();
   ```

### Changed

- **Breaking:** mark `oxblade::engine::Limits`, `oxblade::engine::Options`,
  `oxblade::engine::RequestContext`, and `oxblade::check::Checker` as `#[non_exhaustive]`.
- **Breaking:** add `Limits::work` and enable a finite default per-render work limit
  (`DEFAULT_WORK_LIMIT`, `1 << 30`) on `Limits::default()` and `EnvironmentBuilder` (`#113`), with
  `Limits::unlimited_work()` and `UNLIMITED_WORK_LIMIT` for explicit opt-out.
- **Breaking:** store `RequestContext` typed attachments in a private field instead of the reserved
  context map key; `RequestContext::with_context_attachment` now returns `Self` and
  `RequestContext::context_attachment` returns `Option<&T>` instead of `Result`.

### Added

- Add `RestrictedPolicy::v1`, `EnvironmentBuilder::restricted`, `RestrictedEnvironment::check_str`,
  and `RestrictedEnvironment::render_str` for rendering untrusted Blade templates against JSON
  objects under a sealed, fail-closed policy with budgeted lexing, parsing, admission, evaluation,
  diagnostics, and a single-slot admitted program cache, plus `blade:check --restricted <file>...`
  in `oxblade-laravel` (`#78`).
- Add `Slots::default_marked`, `Slots::default_text`, and `Slots::named_names` so direct component
  callbacks (including `PrefixComponentOptions::preserve_slots(true)`) can read the implicit
  default component body separately from an explicitly authored slot named `"slot"` while keeping
  `Slots::names`, `Slots::marked`, and `Slots::text` backwards-compatible.
- Add `PartialEq`/`Eq` on `Limits` and `Options`, `Limits::{new, with_depth, with_output,
  with_iterations, with_expansion, with_work, unlimited_work}`, `Options::{new, with_double_encode,
  with_limits}`, `RequestContext::{new, with_budget, with_environment, with_locale, with_session,
  with_old_input, with_context, with_errors, with_user, with_abilities}`, and `Limits::work`
  integration in `SharedBudget::new`, `RenderBudget::{new, with_ceiling}`, and
  `EnvironmentBuilder::limit_ceiling`.

### Fixed

- Preserve tighter default per-render work limits when a nested render without an explicit request
  budget runs inside a wider or unlimited ambient work scope.
- Unwrap object-wrapped group labels before inspecting collection and group keys in the metered
  `group_by` collection path.

## [0.3.7] - 2026-12-08

### Added

- Add `PrefixComponentOptions` (`preserve_slots`, `preserve_closing_newline`) and
  `component_prefix_with_options` on `EnvironmentBuilder` and `BladeEngine` so custom tag prefixes
  can keep authored slot names, untrimmed slot bytes, marker boundaries after `</x-slot>`, and line
  endings after paired closing tags while preserving stock Blade defaults.
- Add `Body::render_marked` on `oxblade::extend::Body` so lazy block directives can capture
  forwardable `MarkedHtml` carriers for detached effects or `DirectiveOutput::write_marked`.
- Preserve deferred `@parent` section-inheritance positions across `Region::render_body_marked`,
  `Body::render_marked`, `MarkedHtml::with_html_inserted`, `MarkedHtml::forward_copy`, and
  `DirectiveOutput::write_marked` (while non-section sinks strip them).
- Add `MarkedHtml::to_bytes` and `MarkedHtml::from_trusted_bytes` (stable version-1 binary format
  with deduplicated HTML-comment marker table, 32-byte BLAKE3 checksum, 16 MiB cap, and
  `RenderBudget` metering) for persisting lazy marked carriers across requests.
- Add `Slots::marked` and `Slots::names` so direct class and prefix component callbacks can
  enumerate and forward captured default and named slots as budgeted `MarkedHtml` carriers while
  keeping `Slots::text` and clean renders marker-free.
- Add template closures (`oxblade::closures::{ClosureStyle, ClosureParameter, ClosureHeader, ClosureHeaderError, ClosureParser}`
  and `EnvironmentBuilder::closure_directive`) so packages can register block directives whose body
  compiles as a callable value returning trusted HTML, sharing the active render's budget, stacks,
  `@once` keys, and structural markers, with static checker support (`Resolver::closure_parser`,
  `Environment::closure_parser`, and `blade:check`) and `[extensions] closures` in `oxblade migrate` (#56).
- Add `oxblade_laravel::render_view_marked_with_request_and_values`,
  `render_region_with_request_and_values`, `render_region_marked_with_request_and_values`, and
  `render_region_response_with_request_and_values` so marked view mounts and selected region
  re-renders can pass top-level native values (such as `AttributeBag`) without leaking into nested
  views, components, or inline regions.
- Add `Value::marked_html` and `PaginationRuntime::render_links_value` so views rendered by
  template methods (including Laravel pagination `links()`) replay deferred structural markers when
  echoed inside a marked response while staying marker-free in value renders, string operations,
  and smart-key frames.
- Replay deferred structural markers across captured HTML buffers — `@section`/`@yield`/`@show`/
  `@parent`/`@append`/`@overwrite` (including `RenderState::with_shared_sections`), `@push`/
  `@prepend`/`@pushOnce`/`@prependOnce`/`@pushIf`/`@stack`/`StackContext`, `@fragment`, component
  default and named slots, and eager/lazy custom block directives — while keeping clean value
  renders, predicates, and smart-key frame state isolated.
- Register custom methods on `oxblade::attributes::AttributeBag` with
  `EnvironmentBuilder::attribute_bag_method`, `AttributeBagMethod`, and
  `AttributeBagMethodContext::render_entry`, forwarded across `BladeExtensions`, metered under the
  active render budget, and validated statically via `Environment::configure_checker` and
  `blade:check`.
- Add standalone multi-engine comparison benchmarks (`benches/comparison/`) comparing render speed,
  clean build time, template-edit rebuild time, and stripped binary size against MiniJinja,
  RustBlade, Askama, and Sailfish, and expand the user guide and test-backed cookbook for all
  `0.3.6` and `0.3.7` APIs.

### Changed

- Update lockfiles to `laravel-rust-format-core` `0.1.7` and refresh package kit to `v0.3.9`.

### Fixed

- Harden the template safety checker's `script_attribute_ranges` scan against Blade comments
  splitting tag openers or event-handler attribute names (such as `<a on{{-- c --}}click=...>`)
  with earliest-unclosed-offset tracking.
- Match Laravel's `ComponentAttributeBag` for variadic `has`, `has_any`, and `missing` key
  arguments, mixed numeric/keyed maps in `only_props` and `except_props`, and `None` prefixes on
  `where_starts_with`, `where_doesnt_start_with`, and `that_start_with`.

## [0.3.6] - 2026-12-07

### Added

- Opt in to smart keys with `StructuralInstrumentation::smart_keys` and
  `MountSelection`. Selected mounts expose compiled identities and request-local
  loop and key facts without adding HTML. Hosts can observe those hooks with
  `StructuralRender::observe`.
- Attach a render budget extension to one Laravel Blade response invocation
  with `RecordedView::into_response_with_extension`. Recipe replay does not
  reuse the attachment.
- Register optional structural HTML comments with `StructuralInstrumentation`
  and request them with `StructuralRender` at explicit adapter response boundaries.
  Value renders and ordinary captures remain marker-free.
- Forward a child view or island body into a marked response with `MarkedHtml` and
  `DirectiveOutput::write_marked` or `Output::write_marked`. The carrier exposes only the clean HTML. Use
  `MarkedResponse` to assemble a response from wrappers and separately rendered pieces.
- Bind `Arc<BladeEngine>` in the Laravel container from `BladeServiceProvider::register` so
  companion service providers can resolve it with `app.resolve::<BladeEngine>().await` (#121).
- Add `oxblade_laravel::effective_locale(request)` to resolve the active render locale from
  `RequestContext::locale`, `TranslationConfig` default/fallback, or `"en"` (#126).
- Add `oxblade_laravel::current_route_alias()` to read the active route alias from helpers,
  conditions, directives, nested renders, and recorded-view replays (#120).
- Add `oxblade_laravel::render_view_with_request_and_values` and `Object` support for
  `oxblade::attributes::AttributeBag` so explicit renders can layer engine-native values over a
  view's JSON data strictly for that top-level render (#100).
- `oxblade migrate` now translates `.=` string concatenation and `??=` null-coalescing
  local assignments in `@php` blocks, classifies pending `spatie/laravel-html`
  `html()->...` fluent builder chains under `html-builder`, and directs PHP runtime
  queries such as `ini_get(...)` to `[helpers]` and `[shared]` mappings in
  `oxblade-migrate.toml` (#98).
- Return structured maps and lists from `trans()` and `__()` when a key names a whole
  translation group or nested object, matching Laravel's `Lang::get()`. Add the
  `#[non_exhaustive]` `TranslationValue` enum and defaulted `Translator::get_value_for_template`
  method (forwarded by `JsonTranslator` and `ApplicationTranslator`) without breaking
  `TranslationLine` or existing translators (#105).

### Changed

- Isolate the remaining `laravel-rust-core` internal hooks (`request_local`, `PendingError`,
  and fresh application context warm-up) into a single private `core_compat` module while
  switching embedded views to public `laravel::embed::Embedded` and replacing the warm-up
  nonce with a local non-secret generator (#118).
- Speed up string equality and ordered comparisons with O(1) pointer equality and
  chunked `memcmp`-speed scans while preserving exact byte-weighted work accounting
  and prompt `LimitKind::Work` enforcement under finite work limits (#113).
- Optimize collection pipelines (`filter`, `where`, `sort`, `sort_by`, `group_by`,
  `pluck`, `key_by`, `count_by`) with pre-compiled field selectors, direct list fast
  paths, homogeneous typed sort keys, zero-allocation group-key hits, and borrowed
  loop iteration.
- Fold the default local work counter into `RenderBudget` and fast-path untracked
  unlimited work checks without atomic operations.

### Fixed

- `oxblade migrate` normalizes literal string keys in `@include`, `@includeIf`,
  `@includeWhen`, `@includeUnless`, `@includeFirst`, `@includeIsolated`, `@extends`,
  `@extendsFirst`, `@component`, `@componentFirst`, include-alias, and literal
  `compact(...)` data maps—as well as `@each` item variable names—to `snake_case` to
  match child template variable names, and emits an `include-data` pending marker for
  dynamic data expressions, dynamic `@each` item names, key collisions, or invalid
  identifiers (#104).
- `oxblade migrate` only lowers `<=>` and ordered comparisons (`<`, `<=`, `>`, `>=`) to
  `php::spaceship` and `php::rel` when both operands are proven plain, and keeps loose
  equality against explicit collections pending, preventing silent mismatches on
  `Stringable` and `Collection` operands (#123).
- Strip Blade comments before component-tag and directive scanning in template mode so
  comment-adjacent word boundaries (`x{{-- c --}}@csrf`), comment-split directive and
  component tag names (`@space{{-- c --}}less`, `<x-{{--name--}}ab />`), comment-split
  `@` escapes, repeated-closer comment endings (`{{-- c --}} -- -- }}`), and Laravel
  echo whitespace trimming (including `U+200B` and `U+FEFF`) match Laravel's Blade
  compiler phase order (deliberate Blade parity fix; #115, #119).
- Check every registered anonymous-component directory sharing a prefix hash for each
  candidate view name before advancing to `.index` or repeated-leaf candidates in WP66
  marker projection (#129).

### Security

- Update `serde_json` to `1.0.157` to address `RUSTSEC-2026-0649` (#131).

## [0.3.5] - 2026-12-07

### Added

- Register a transform for the source of escaped echoes with `EnvironmentBuilder::echo_source`. It
  runs on each `{{ … }}` in template text and component attribute values before the expression is
  parsed, and its `Registration` keys loader caches and region selections. Rewrites are capped at
  8 MiB per template (`LimitKind::SourceSize`) and charged to the request's work budget (#55).
- Add `BladeEngine::prepend_location(dir)` for nested view, layout and anonymous component
  overrides. The last prepended directory is searched first, before the app and fallback
  directories. Namespaced views and the framework's top-level view entry point are unchanged.
  `blade:check` and `blade:cache` cover prepended themes, linked directories and every template
  named by a literal, and no longer rescan the template for every echo (#102).
- Classify engine limit diagnostics with `Error::limit_kind()` and distinguish request
  budgets from authoring limits with `LimitKind::is_budget()` (#97).
- The default-enabled `oxblade/markdown` Cargo feature preserves the Markdown helpers.
  Standalone builds using `default-features = false` can now omit `comrak` and `finl_unicode` (#99).
- Opt in to sharing completed Blade sections across renders in one response with
  `RenderState::with_shared_sections()`. Sections remain render-local by default (#86).
- Persist trusted descriptors from bound region selections and re-mint them through the
  current Laravel Blade engine after a restart, without rendering the caller (#108).
- Check a bound selection before dispatching actions with the compile-only Laravel
  `check_region_selection` preflight (#108).
- Call `oxblade_laravel::warm()` in Laravel’s `booted` callback to prepare a
  worker for re-minting before its first ordinary Blade render (#108).

### Changed

- Update `laravel-rust-format-core` to 0.1.6. The formatting helpers and Markdown mail share a
  single Comrak 1.x dependency, and all 3,305 Markdown outputs in the permanent Laravel 13.39
  differential match PHP 8.4 byte for byte.

### Fixed

- Markdown mail matches Laravel for escaped pipes in table cells (text, code spans, inline HTML
  and links) and normalizes raw HTML line endings to LF.
- `oxblade-location-N` was an internal namespace for Blade fallback locations. Neither overrides
  under `resources/views/vendor/oxblade-location-N` nor explicit `oxblade-location-N::` view names
  resolve any more. Use unqualified lookup with `BladeEngine::location()`, or `prepend_location()`
  for overrides.
- `oxblade migrate` matches PHP 8.4 in the variable-flow cases of #93: element writes after a
  conditional declaration, null locals changed inside loops, one local used as both foreach key
  and value, and for-loop counters read after the loop. Array shapes and integer keys survive
  offset writes, destructuring binds by PHP key into mutable locals, and deep string-byte writes
  stay guarded. Templates that create or receive values the migrator can't prove plain (including
  Blade's implicit variables) migrate exactly as in 0.3.4; PHP object-handle semantics are tracked
  in #122 (#93).
- `blade:check` and `blade:cache` now fail with a diagnostic on a template whose path isn't valid
  UTF-8. Earlier versions skipped such files silently, so a deployment check that passed on 0.3.4
  can now report them (#102).
- `#[oxblade::component]` no longer generates an unnecessary mutable binding for components with
  no exposed fields (#114).

### Documentation

- Document and test two deliberate differences from Laravel 13.39.0 involving internal Blade
  placeholders after `@endverbatim` and in section content or `@yield` fallbacks. Rendering and
  migration behavior are unchanged (#112).

## [0.3.4] - 2026-12-06

### Added

- Render a saved Blade region through the registered Laravel engine with
  `oxblade_laravel::render_region_with_request`, without running its surrounding view.
  Use `Region::bound_selection` to obtain the selector for an update. Eligible
  explicit responses, including Oxwire mounts, `render_view_with_request`,
  `RecordedView` and its replay, and selected updates can supply one.
- `Region::bound_selection` exposes the origin-bound selector separately.
  `Region::selection` keeps its v0.3.3 behavior in every render.
- `EnvironmentBuilder::bind_region_selections` enables the bound accessor in a core environment.
- `EnvironmentBuilder::limit_ceiling` caps render limits without widening any tighter configured limit.
- Selected Laravel updates reserve the NUL-prefixed `"\0oxblade:context-attachments"`
  key and reject collisions without overwriting application data. Ordinary renders
  do not use it. In 0.4, this becomes a private typed field once
  `RequestContext` is `#[non_exhaustive]`.

### Fixed

- Fix row labels in migrated Blade components passed a literal `rows="2"` attribute (#31).
  Helpers for untyped or string arithmetic preserve integer numeric strings and promote
  integer overflow to float. Converted scalar comparisons, including `<=>`, distinguish
  large numeric strings when PHP compares their original bytes. Native Rust Blade
  operators are unchanged.
- Preserve numeric results in migrated `abs`, `floor`, `ceil`, collection `reject`,
  and numeric `@while` bounds when arithmetic can return either an integer or a float.
- Keep int-or-float results through migrated branches, loop updates, and early exits.
  Lower compound arithmetic through PHP helpers when either operand needs numeric coercion.
  Typed division assignment such as `$n /= 2` now converts through `php::div`
  where v0.3.3 left a pending marker. Embedded PHP jumps can target enclosing
  Blade loops and switches without leaving a pending marker or emitting an
  invalid code jump.

## [0.3.3] - 2026-12-06

### Added

- Share an output, iteration, and expansion allowance across synchronous renders and
  async suspension points with `engine::SharedBudget`. A Laravel `RecordedView` charges
  its initial render to that allowance when it is installed as a request extension.
- Add an opt-in cumulative evaluation work allowance for engine dispatch, collection
  operations and text construction. In 0.3.x work is metered but unlimited unless the host
  sets a ceiling with `EnvironmentBuilder::work_limit`, `SharedBudget::with_work_limit` or
  `RenderBudget::with_work_limit`; `Limits` is unchanged. `engine::RECOMMENDED_WORK_LIMIT`
  is the suggested ceiling for hosts that render untrusted data. Version 0.4 will use a
  finite default calibrated on the pinned real-world corpus.
- Nested synchronous renders and recipe replays inherit the work allowance without changing
  the public request. On implicit-budget renders, ordinary directives, eager blocks and
  component handlers still give nested renders fresh output, iteration, expansion and depth
  allowances, as in 0.3.2. Explicit budgets and region and lazy callbacks keep their existing
  sharing behaviour.

## [0.3.2] - 2026-12-05

### Added

- Identify component tag openers across renders and workers with `ComponentContext::site()`.
  Components invoked directly from Rust have no opener.
- Let directives finish opted-in region bodies early with `DirectiveContext::complete_region`.
- Register fallible package extensions with `try_register_blade_extensions` to report errors at boot
  without changing provider order.
- Check `Body::interrupted()` to avoid storing a lazy block capture cut short by `@break` or `@continue`.
- Detect unresolved `@parent` markers before transforming or storing a block body with
  `Body::has_deferred_parent()` or `DirectiveContext::body_has_deferred_parent()`.
- Check `DirectiveContext::plain_text()` and `ComponentContext::plain_text()` for the current render mode.
- Opt in to recording a Laravel response view with `RecordedView` and `CaptureRenderRecipe`.
  Middleware can take its inputs once and replay with an explicit request context, preserving
  trusted markup, shared data, and fragment selection.

- Cache deterministic source transforms registered with `prepare_source_with_registration` or
  `precompiler_with_registration`. The ID and version separate their compiled programs in shared caches.
- `oxblade_laravel::render_view_with_request` renders a Laravel view with an explicit
  response budget and shared stack and once state. Only that invocation receives the budget.
  It reports trusted HTML or plain text only when the registered engine forwards Blade's result.

### Fixed

- Route template-directive expansions through `Loader::compile_with_config`. Laravel replaces
  superseded expansion revisions instead of keeping a compiled entry for each revision.
- Preserve `@parent` on every unchanged forward of a function block body. As in 0.3.1, a
  transformed body still drops the marker and a callback can discard the body entirely. Packages
  can detect unresolved markers with `Body::has_deferred_parent()` or
  `DirectiveContext::body_has_deferred_parent()` before transforming or storing the capture.
  Selecting a fragment on its own still returns its captured bytes without substituting its parents.
- Restore `@lang` replacements on rejected region completion without changing how ordinary
  caught render errors affect the replacement list.

## [0.3.1] - 2026-12-05

### Added

- Register independent template regions with fresh body scope and revision-checked standalone rendering.
  Identify a region extension with `region::Registration::new(id, version)`.
- Register lazy Rust block directives with `block_directive_fn_lazy`. Their callbacks can
  render the body once or skip it entirely, including its side effects and render cost.
- Configure tag namespace and directive renames in the migration CLI, with optional PHP argument
  translation. Select `--preset livewire` to convert Livewire tags and directives to Oxwire.
- Identify inline and block directive openers across renders and workers with
  `DirectiveContext::site()`. Keys can change when a template is edited.
- Share Blade stacks and once keys across separate renders by attaching a
  `RenderState` to the request's budget. Renders remain isolated by default.

### Security

- Fix [GHSA-mpcc-qhww-gm9r](https://github.com/bowerbird-si/oxblade/security/advisories/GHSA-mpcc-qhww-gm9r):
  output of a plain-text render could be treated as trusted HTML (0.1.0 to 0.3.0). 0.3.0 is yanked.

### Fixed

- Prevent `block_directive_fn` and `block_directive_fn_lazy` from capturing unescaped
  plain-text output as trusted HTML.
- Preserve the original section if a section append or parent substitution fails.
- Optimized `@extends` pages now count the entry view toward `Limits::depth`, as the general
  renderer already did. A nested render that previously fit exactly may now hit the depth limit
  and render its fallback if one is provided.
- A slot captured in a plain-text render is now escaped when echoed into an HTML view, and
  `to_html()` on it returns an error. It used to be inserted as trusted HTML, so an app that
  forwarded plain-text slots into HTML views now gets escaped text.
- Capturing a region body in a plain-text render is now a render error, as for block
  directives, because a captured region body is trusted HTML.
- Charge the byte size of deferred `@parent` offsets when yielding stack captures,
  substituting sections, or forwarding a region capture to another budget.
- `Environment::nest` preserves the producer's trust mode. An HTML echo escapes a
  nested plain-text view but does not escape an already rendered HTML view again.
- Inline and eager directive callbacks forwarding a default request keep the child
  environment's independent limits. Explicitly shared budgets also honor tighter
  limits on the child environment.
- Pending region captures no longer keep the response's request extensions alive.
- Clarify that standalone region sections start fresh even with shared stacks and once keys.

## [0.3.0] - 2026-12-05

### Added

- Add a bounded PHP compatibility helper for loose or strict `array_search`.
- Register checker signatures alongside application and package helpers and function directives.
- Give Rust components and function directives access to Blade stacks and explicit `@once` keys.
- Register custom tag namespaces for component families and give Rust components read access to the
  render's request context, including defaults. Shared loaders can cache compiled views by the opaque
  `CompileConfig`.
- Register Rust block directives that receive evaluated arguments and a trusted rendered body.
- Read optional argument labels and source spans in registered Rust function directives with
  `DirectiveArgs::iter_labeled` and `DirectiveArgs::iter_spanned`. Positional access is unchanged.
- List application directives, conditions and include aliases in the migration CLI's `[extensions]`
  config to translate their arguments without touching unregistered directives.

### Changed

- **Breaking:** Inline directive registration, including include aliases, returns a result so a name
  already reserved as a block closer can be rejected immediately. Use `?` in fallible setup code.
- **Breaking:** Laravel's numeric CSS keys are now positional in `@class`, `@style`, and attribute bag
  `class()` and `style()`. For example, `@class({ '00': true })` now emits `class="1"`
  instead of `class="00"`.
- **Breaking:** Migrated CSS arrays preserve PHP numeric string keys as positional entries.
  Re-migrating `@class(['00' => 'first', '1e3' => 'second'])` renders `class="first second"`
  instead of `class="00 1e3"`.

- **Breaking:** `condition` and `condition_helper` now return `Result<Self>` and reject
  names that would steal a block closer, including derived condition names.

### Fixed

- Make the oracle device filesystem read-only so its 32 MiB scratch mount is the only writable storage.
- Run corpus CI on relevant pull requests and manual dispatch, without a package schedule.
- Report dotted or dynamic `except` and `only` keys as pending even when the receiver may only
  be a collection on one branch. Collection key mutations remain pending.
- Preserve JSON echo and original keys when selecting or iterating proven collection chunks.
  Leave ambiguous chunk items, PHP collection type tests and strict identity checks pending.
- Keep the source location in the expected non-numeric loop-bound diagnostic.
- Partition shared compilation caches by all parser-affecting registrations.
- Match render-local programs by source name and text so distinct same-name views render with stable spans.

- Migrate untyped numeric loop bounds without truncating fractional strings. A native range
  such as `0..'2.5'` now yields 0, 1 and 2, and rejects non-numeric strings with a render error.
- Diagnose missing default class component views at the calling tag when their sources are enumerable.
- Infer value types from both inputs of collection combinations and keep known list positions for
  `first()` and `last()`.
- Resolve `@use` aliases and check integer `@break` and `@continue` depths separately from Boolean conditions.
- Check supplied untyped props and implicit slots at their call site, allow guarded reads after
  `@unset`, and recognize date properties and unreachable item views in an empty `@each`.
- Infer match result types from reachable arms when a literal guard determines which arms can run,
  and check indexing on each member of a union.
- Pin intentional checker corpus differences by exact diagnostic and occurrence count.
- Count retained stack names and once keys against the output budget, and each capture or once
  record against expansion, even when no HTML is written.
- Match the checker to the renderer for string method calls including `substr_replace`,
  `deduplicate`, and `ascii`.
- Check registered class views and their includes with prop and method metadata from
  `#[oxblade::component]`, without extending that scope to ordinary callers or hiding migration markers.
- Check collection methods on list/map unions and match the renderer's string and collection overloads,
  including map and nullable-list replacements for `substr_replace`.
- Check successful conformance fixtures for static errors and cover the intentional omission of
  literal positional `None` in CSS lists.
- Check effective package components, component aliases, prefix handlers and custom directives using the render engine's registrations.
- Apply typed view callbacks after include data and enforce the debug directive policy in typed and untyped views.
- Align URL, auth, Vite, attribute bag and builtin call signatures with runtime dispatch.
- Check positional CSS map entries as values and named entries as Boolean conditions.
- Preserve Laravel collection echo output when a migrated ternary, `??` or `?:` selects a collection.
- Preserve positional integer entries in migrated mixed arrays used by Blade CSS attribute helpers.
- Preserve explicit `collect(...)` for scalar, null and untyped inputs so escaped branch echoes use Laravel's collection JSON format.
- Append after the largest integer key, including negative keys, in migrated PHP 8.4 array literals.
- Keep collection identity through migrated collection-returning methods and use PHP formatting
  for selected items and other untyped escaped echoes.
- Recognize interpolated CSS keys such as `"text-{$color}"` as named conditions when the literal
  text rules out a numeric key.
- Preserve PHP's break and continue depths, escaped method fields, coalescing array reads,
  and local bindings written through an index in migrated views.
- Report session-object operations and paginator mutations as pending instead of generating
  calls with different runtime behavior.

- Preserve PHP keys in supported migrated collection filters, slices, chunks, keyed loops and
  sorting, and report unsupported collection calls as pending.
- Preserve named slot truthiness and registered display adapters in migrated echoes and conditions.
- Check zero-pending migrated conformance fixtures against the checker as well as the Laravel output.
- Migrate empty translation replacement arrays as maps so they pass the checker.
- Migrate PHP offset reads and their quiet forms with helpers that distinguish arrays,
  array-like objects, strings and null. Report a known string read as pending when the byte
  cannot be represented in UTF-8.
- Translate common collection chains without a receiver declaration and preserve PHP key
  types in map and selection callbacks and PHP formatting in collection joins.
- Make map-valued PHP `match` arms compile after migration.
- Normalize PHP Blade conditional closers and report unclosed conditionals as pending.
- Migrate Blade echoes inside quoted event attributes on components.
- Keep PHP locals that are initialized on every branch of a migrated `if`.
- Preserve integer arithmetic and strict integer-versus-float comparisons in migrated views.
- Keep dynamic integer-or-float arithmetic valid in migrated echoes, helper calls and component
  attributes without casting integer results to floats.
- Preserve CSS at-rules and unregistered directive arguments as literal source.

### Migration from 0.2.0

To keep the literal class token `00`, change `@class({ '00': true })` to `@class(['00'])`.
If the token is conditional, use the list form `@class(['00' => enabled])`: inside a list, `'00' => enabled`
is a conditional entry, not a map key.

Add `?` after `directive`, `directive_fn`, `block_directive_fn`, `condition` and
`condition_helper` (and their `_with_signature` variants) before chaining the next builder call. Rename the condition or choose another block closer
if the registration reports a conflict.

## [0.2.0] - 2026-12-05

### Added

- Register component families by tag prefix, with access to the tag name, props, attributes and slots.
- Register a Laravel package's Blade extensions through its service provider for reuse across renders.

### Changed

- **Breaking:** The migration CLI leaves component props untyped unless they have an explicit
  `[types]` entry. This changes the default in 0.2.0 and lets props accept values of different types.

### Fixed

- Support the ten PHP helpers reported in [#31](https://github.com/bowerbird-si/oxblade/issues/31) and
  report unavailable `php::` calls as pending migration work.
- Preserve PHP echo formatting for migrated props whose defaults are booleans or floats.
- Keep rendered slots separate from props, validate runtime prefix tags, and resolve prefix handlers in `blade:check`.
- Bound PHP array expansion for borrowed JSON and allow iteration over decoded JSON object properties.
- Preserve malformed or unterminated component-like text in templates, including JavaScript template literals.

### Migration from 0.1.0

A Blade declaration such as `@props(['enabled' => false])` now migrates to
`@props(enabled = false)`. To retain the old generated declaration, `@props(enabled: bool = false)`,
add the type to `oxblade-migrate.toml` before rerunning migration:

```toml
[types]
enabled = "bool"
```

## [0.1.0] - 2026-12-04

First alpha release of oxblade.

### Added

- `oxblade` renders Blade layouts, sections, stacks, components, slots and fragments with Rust-style
  expressions. The suite compares paired templates with Laravel 13.39.0.
- Templates can use Laravel collection, string, number and date helpers, explicit `php::` functions,
  and translations with Laravel replacements and plural rules.
- View operations include rendering inline templates and components, selecting fragments, collecting
  sections and registering extensions such as helpers, directives, composers and precompilers.
- `oxblade-macros` supplies the `Shape`, `View` and `Shared` derives and the `component`, `methods` and
  `expose` attributes. The checker validates templates against view-model shapes and registered
  signatures.
- `oxblade-laravel` integrates the engine with Laravel for Rust 0.2, including request helpers,
  authorization, CSRF, translations, pagination, nested and repeated views, and the `blade:check`
  and `blade:cache` commands.
- `oxblade-mail` renders Laravel's Markdown mail components and themes in HTML and text.
- The `oxblade` command migrates PHP Blade templates with `migrate`, replays subsequent changes
  with `migrate --diff`, exports language dictionaries with `lang` and summarizes reports with
  `report`.
- Core rendering limits output size, loop iterations, collection expansion and nesting depth.
  The adapter carries render limits through repeated views, pagination and mail finalization.
- Migration output paths are checked for symlinks. Updated outputs replace regular files atomically.
