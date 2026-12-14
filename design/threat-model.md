# Threat model

What oxblade guarantees about the HTML, JavaScript and files a template touches, what it leaves to you, the
render limits, and how to report a problem. The design is in [`SPEC.md`](SPEC.md) ("Security", "Trusted
markup in view models", "Errors"); the proof is in `crates/oxblade/tests/wp17_*.rs`, the fuzz targets in
[`fuzz/`](../fuzz) and the conformance cases.

## The model

- **Templates are code you wrote.** oxblade isn't a sandbox for untrusted template authors: a template can
  loop, include, call helpers you registered and read every value you pass it. The limits below stop
  accidents, not an adversary who writes templates.
- **Data is untrusted.** A user's name, a forum post, a JSON column, a query string: whatever it holds, it
  must come out as the text it is and never as markup or code. Everything in "Guarantees" is about that.
- **View roots, the finder and the process are trusted.** A symlink inside a view root is followed. A custom
  `Loader` is as safe as its author makes it.

## Guarantees

Each line names the test that pins it. `wp17_output_safety.rs` runs every case against a table of tricky
inputs: quotes, angle brackets, ampersands, entities, backslashes, `</script>` in three spellings, `<!--`,
U+2028 and U+2029, NUL, control characters, attribute breakouts and template syntax inside data.

### Echoes

- `{{ expr }}` encodes `&` `<` `>` `"` `'` as `&amp;` `&lt;` `&gt;` `&quot;` `&#039;`, exactly as Laravel's
  `e()`, and encodes existing entities again (`&amp;` prints as `&amp;amp;`) unless the environment sets
  `double_encode: false`. Safe in element text and in double- or single-quoted attributes
  (`text_context_…`, `double_quoted_…`, `single_quoted_…`).
- Data never runs as template source: `{{ 1 + 1 }}`, `@if(…)` or `<x-card>` inside a value print as text
  (`data_never_runs_as_template_source`).
- A list or a map can't be echoed into markup; it is an error (`lists_and_maps_cannot_…`).
- Ordinary bound values, legacy component and slot attribute maps, and escaped merge defaults are
  encoded on entry. Printing a bag trims values and encodes HTML attribute syntax while preserving
  existing entities, including when using `merge(defaults, false)`. The bag's double-quoted output
  preserves literal apostrophes. Slot content is trimmed.
  Merging a value read back from the bag (`attributes.merge({ x: attributes.get('y') })`) encodes
  that value again, as Laravel does.
- `@class` and `@style` encode what they print. Ordinary `@stack` fallback values are escaped like
  regular echoes. Generated `@method` and CSRF fields encode the value attribute.

### Trusted markup

- `{!! expr !!}` refuses a plain string with an error. Only `Html` values print raw: what `@json`/`@js`
  produce, slots, attribute bags, component output, `Value::html(…)` and (through the Laravel adapter)
  `oxblade::Html` fields (`raw_echo_refuses_every_plain_string_from_data`).
- **Trust can't be forged from data.** JSON carries no trust flag: no key, nested object or path record in
  `serde_json` data makes a string trusted (`trust_cannot_be_forged_from_json_data`). Trust is lost when a
  trusted value is rebuilt as a string (`trust_is_lost_when_…`). The adapter's per-view provenance record is
  covered by `crates/oxblade-laravel/tests/wp11_trust.rs`.
- **Spread-attribute provenance (`ForwardedKeys`).** On template-tag component openers (including aliases,
  `<x-dynamic-component>`, and tags emitted by template directives), `ComponentContext::forwarded_keys()`
  records the exact post-merge keys contributed by spread (`{{ attributes }}`) or `:attributes` bags inside
  the renderer, outside template-writable bindings. It accounts for integer-key re-indexing during
  forwarding, excludes the routing `"component"` key stripped by `<x-dynamic-component>`, explicitly returns
  `ForwardedKeys::Unavailable` for legacy `@component` blocks and direct Rust calls, and meters `BTreeSet`
  recording against the render work budget (`crates/oxblade/tests/wp10_components.rs`).
- **Compile-to-Rust mode (`oxblade::aot`).** Compiled templates apply the same HTML escaping to `{{ }}`
  echoes, accept raw markup only via `AotRaw`, and enforce output-byte and loop-iteration ceilings through
  `AotBudget` (`crates/oxblade/tests/aot.rs`).

### JSON and JavaScript

- `@json(x)` uses Blade's default flags (`HEX_TAG | HEX_APOS | HEX_AMP | HEX_QUOT`): the output is ASCII, has
  no `<`, `>`, `&` or `'`. For example, `</script>` comes out as `\u003C\/script\u003E`.
  Safe in a `<script>` block, in `<script type="application/json">` and in a **single-quoted** attribute
  (`json_in_a_script_block_…`, `json_in_a_data_script_…`).
- `@js(x)` (Laravel's `Js::from`) prints a single-quoted JavaScript string, `JSON.parse('…')` or a bare
  literal. Its output has no `<`, `>`, `&`, no raw U+2028/U+2029 and no double quote, so it is safe in a
  `<script>` block and in a **double-quoted** attribute such as Alpine's `x-data="{ tab: @js(tab) }"`
  (`js_in_a_script_block_…`, `alpine_attributes_with_js_…`).
- An explicit `@json` flag list replaces Blade's default HTML-safe flags. Keep the default flags
  or include `hex_tag`, `hex_amp`, `hex_apos` and `hex_quot` explicitly when embedding JSON in a
  script. `@js` always adds its required flags.
- Borrowed JSON integers through `u64::MAX` are emitted as exact decimal digits in `@json`, `@js`,
  ordinary echoes, component attributes, and `Value::display` without `f64` rounding. JavaScript numbers
  can lose precision above `2^53 - 1` when read back, including through `JSON.parse`.
- JSON encoding is iterative and charges output and expansion. Exceeding either render limit
  returns `ErrorKind::Limit`. The encoding depth is the directive's own argument (default 512).
  In partial-output mode the encoder can continue past that depth, as in Blade.

### Template names

- With the core filesystem loader, a view or component name is dot-separated segments of letters, digits,
  `-` and `_`. A namespace is one such segment. Slashes, backslashes, `..`, empty segments, NUL, spaces, drive letters, URLs and absolute paths are
  rejected before any file is touched, including names that come from data (`@include(name)`,
  `@each(name, …)`, `@extends(name)`, `<x-dynamic-component>`) and tag names (`<x-..secret>`)
  (`the_filesystem_loader_never_leaves_its_roots`, `view_names_chosen_by_data_…`,
  `component_tag_names_…`).
- A name resolves under a view root, a package namespace root or `vendor/<namespace>` under a view root,
  nowhere else. The Laravel adapter delegates to the framework finder, which accepts spaces in
  segments and explicit slash-separated filenames with the view extension. Its grammar still
  rejects parent traversal.
- Each missing fragment name contributes the whole rendered view. Validate names against an allowlist
  if the requested fragment controls what a caller may see.

### Environment, files, configuration

- The expression language has no function that reads the environment, the filesystem, the network or a
  process, and `php::` helpers are pure formatting. `env()`, `getenv()`, `file_get_contents()`, `std::env`,
  `std::fs`, `include_str!`, `shell_exec()`, `@php` blocks and `<?php` tags either fail to compile or print
  as plain text (`templates_cannot_read_the_environment_files_or_configuration`,
  `php_blocks_and_unknown_directives_never_execute`).
- In the Laravel adapter, `config(key)` reads only keys allowed with `BladeEngine::allow_config`. The default
  list is `app.name`, `app.env`, `app.url` and `app.debug`; `app.key` and everything else is an error.

### Limits

Every limit failure is an `oxblade::Error` of kind `ErrorKind::Limit` with the chain of views that led to it.
Set limits through `Options::default().with_limits(Limits::default()...)` and evaluation work through
`Limits::with_work`, `EnvironmentBuilder::work_limit`, or a narrower local or shared budget handle.

| Limit | Default | Stops |
| --- | --- | --- |
| `depth` | 64 | Nested view renders: self-includes, mutual includes, recursive components and slots, `@extends` loops, `@each` recursion, includes by name from data |
| `output` | 8 MiB | Bytes written, including captured slots, sections and stacks nobody prints, and strings a method would build (`repeat`, `replace`) |
| `iterations` | 100,000 | Loop iterations across the whole render: endless `@while`, nested `@foreach`, huge ranges |
| `expansion` | 100,000 | Items in a collection a method creates or iterates (`sliding`, `cross_join`, `multiply`, `pad`, `flat_map`) |
| `work` | `DEFAULT_WORK_LIMIT` (1,073,741,824 units; `UNLIMITED_WORK_LIMIT` disables) | Repeated engine dispatch, scans, recursive comparisons and known-size value construction |

The Laravel adapter shares the render budget across pagination subviews and repeated views.
Markdown mail post-processing charges for its final output and bounds CSS inlining work.
Direct component props are checked before name validation and binding. The core discards over-depth
owned lists and maps iteratively. The adapter checks borrowed JSON fields against a 128-container
ceiling before building view layers. Operation-specific limits still apply when a template consumes
a value.

Core `shape_data` and `render_model`, and adapter `prepare_view`, `view`, `first` and
`ViewBuilder::with`, use oxblade's bounded Serde serializer. Exceeding its 128-level traversal budget returns
`ErrorKind::Limit`. The budget counts the root view object, externally tagged enum containers and
transparent Serde wrappers. Raw JSON fragments also use serde_json's parser and its limits. Custom
`Serialize` implementations must use bounded stack space for work they do before yielding to the
serializer. This includes serialization into an intermediate tree and newtype wrappers delegated to
`serde_json`'s map-key serializer. Models and override values passed by value must be safe to drop on
success or error, including when serialization rejects them. Pass `&model` or `&value` when you need
to dispose of deep source data iteratively yourself. Core view callbacks return owned models and
have the same disposal requirement.

The built-in Blade engine validates a framework template's current old input before rendering.
Custom engines using `RequestFacts::old` must supply bounded old input because the helper clones
the selected value and can fall back to the framework session. The `fragments`, `fragments_if`
and `render_sections` helpers clone the supplied framework view when selecting captures, before
the engine can validate its data. `markdown_mail` clones the view before rendering either body.
Supply a view with bounded data and bounded attached old input.
Apply the same bound before using framework APIs that serialize view input or clone session and
request data ahead of the Blade engine.

Built-in translation calls bound the total bytes in replacement keys before casing them. For the
built-in JSON translator, the matcher checks its state limit before allocating each transition.
The state ceiling follows the remaining output byte budget with a floor of 64 states and a ceiling
of 32,768. Exceeding either cap returns `ErrorKind::Limit`.

Pre-allocation output checks also gate encoding helpers (`str::to_base64`, `.to_base64()`,
`php::base64_encode`, `php::bin2hex`), returning `LimitKind::Output` before allocating when the
encoded byte count exceeds `Limits::output` or overflows `usize` (`crates/oxblade/tests/wpfmt_bridge.rs`).
On `PhpCollection` handles, `offset_unset` charges the O(N) `IndexMap::shift_remove_index` tail shift against
the render work budget before mutating, and `nested_collection_depth` / `pipe_through` unwrap
transparent `Object::underlying()` wrappers (`crates/oxblade/tests/wp122_collection_handles.rs`).
`MessageBag::has()` and `@error` use linear-time `*` wildcard matching (no backtracking regex) and
meter exact-key lookups, wildcard scans, and native key-list entries against the work budget
(`crates/oxblade/tests/wp63_compat.rs`).

Non-recursive render phases in `oxblade` and `oxblade-laravel` are split into `#[inline(never)]`
helpers with boxed per-render structs so recursive directives invoking `render_view_with_request` hit
`LimitKind::Depth` cleanly even in debug builds (`crates/oxblade-laravel/tests/nested_views.rs`).
Downstream wrappers that validate and compact borrowed `RequestContext` maps can call
`RequestContext::clone_host_state()` to preserve `budget`, `environment`, `locale`, and copy-on-write
private `context_attachments` while initializing all caller maps empty, avoiding cloning
deletion-sparse or over-reserved `IndexMap` backing tables (`crates/oxblade/tests/minimal_features.rs`).

### Static checking hooks and adapter guards

- **`blade:check` package hooks (`TemplateCheck`).** Companion packages inspect visited templates
  through `TemplateCheckContext` without accessing internal `oxblade::ast` types.
  `TemplateCheckContext::html_attributes()` scans raw UTF-8 bytes in linear time (using `NoCloser`
  memoization against quadratic unterminated-construct blowup), skips Blade comments, `@verbatim`,
  `@php`, `@code`, `<script>` and `<style>` bodies, and raw PHP tags, and classifies interpolated values as
  `HtmlAttributeValue::Dynamic`. `Report::add` includes `DiagnosticKind` in deduplication so a warning
  cannot mask an error at the same code and span (`crates/oxblade-laravel/tests/wp67_template_checks.rs`).
- **Single `laravel-rust-core` resolution.** CI verifies that `oxblade-laravel`'s normal dependency
  graph resolves to a single `laravel-rust-core` copy while temporary `core_compat.rs` hooks wait on
  upstream framework APIs.

Parser nesting needs no limit setting: 100,000 nested `@if`, loops, parentheses, lists, operators, prefixes,
method chains, components and `<div>`s end in a value or an error on a 2 MiB thread stack
(`crates/oxblade/tests/wp17_limits.rs`).

`oxblade` never panics on a template or on data: a failure is an `oxblade::Error` with a span and the view
chain. A panic is a bug; report it.

## What oxblade does not guarantee

- **HTML encoding isn't JavaScript encoding.** `@click="tab = '{{ key }}'"`, `x-data="{ a: '{{ a }}' }"` and
  `onclick="go('{{ id }}')"` are not safe: the browser decodes the entities before the script runs, so a value
  like `'; alert(1); '` escapes the string. Use `@js(key)`. The checker (`check`) warns (`script-attribute-echo`)
  for echoes in `x-*`, `:*`, `@*` and `on*` attributes (`an_html_echo_inside_a_javascript_attribute_…`,
  `the_checker_warns_…`).
- **`@json` in a double-quoted attribute breaks out**, because JSON's own quotes are `"`. Use a single-quoted
  attribute for `@json`, or `@js` in a double-quoted one. **`@js` in a single-quoted attribute breaks out** for
  the opposite reason.
- **Unquoted attribute values** (`<a title={{ v }}>`): markup is encoded, but a space ends the value and
  starts a new attribute (`onmouseover=…`). Always quote.
- **URLs.** `href="{{ url }}"` encodes the characters but doesn't check the scheme: `javascript:alert(1)`
  passes. Validate a URL from data before it reaches an `href`, `src` or `action`.
- **CSS and `<style>`.** Encoding doesn't make a value safe inside `style="…"` or a `<style>` block
  (`url(…)`, `expression(…)`, `}` closing a rule). Pass such values through an allow-list.
- **Raw output.** Sanitize text before wrapping it in `Value::html(…)` or `Html::new(…)`.
  `@lang` and `@choice` write raw translation results, including substitutions and missing-key text.
  Use `{{ __(key, replacements) }}` or `{{ trans_choice(key, count, replacements) }}` for dynamic
  keys and replacements in HTML text or quoted attributes.
- **Markdown in HTML mail.** Escaped slot text is still parsed as Markdown. Links, images and
  formatting can remain active. Pass untrusted text through a Markdown-escaping step when it
  must appear literally.
- **Attribute names.** Names select behavior, including URL and script contexts. Use an application
  allow-list when accepting attribute names from data.
- **Symlinks and custom loaders.** The filesystem loader follows symlinks inside a root. A custom `Loader`
  that builds paths from the name itself has to validate it.
- **Error pages.** Errors can carry paths, source positions and template identifiers. The adapter
  attaches template source in framework debug mode. Show these diagnostics only to developers.
- **Resource limits are approximate.** They bound output, iterations, depth, expansion and metered engine work, not wall-clock
  time or every intermediate value.

## Untrusted templates (`RestrictedEnvironment`)

Ordinary environments trust their templates. For untrusted inline template source,
`EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build()` provides a separate sealed
environment with no loader, no application registrations, and explicit borrowed JSON-only input:

- **Assets protected.** Host code and services, files and configuration, request and session data,
  other tenants' views and inputs, and bounded per-call compute and memory.
- **Enforcement boundary.** A fail-fast restricted compiler path with depth/token/AST/allocation
  ceilings, exhaustive AST admission rejecting executable side tables and unlisted operations
  (including `@class`, `@style`, raw echoes, calls, methods, collections, includes, components and
  regions), a private `CheckedProgram` handle stored in a single environment-local slot (2 MiB cap,
  exact-byte + identity match, nonblocking compile permit), full JSON preflight on every call
  (including warm hits and feature-unification-safe bounded number inspection), a dedicated
  borrowed-value evaluator with no ambient `errors`/`user`/`loop`, and four separate phase budgets
  (preparation P, compile/admission C, evaluation E, reserved diagnostic D).
- **Out of scope.** Literal markup authored in the template (including `@verbatim`) is emitted as
  HTML and is not sanitized. HTML escaping does not make unquoted attributes, scripts, styles or
  URLs safe. Sanitize output or isolate it in the browser if untrusted authors can produce markup
  other users view. Process-wide quotas, input buffering and wall-clock timeouts belong to the host.

See [the restricted policy design](decisions/restricted-policy.md).

## Testing

- `cargo test -p oxblade --all-features --test wp17_output_safety --test wp17_limits`
- `cargo test -p oxblade --all-features --test wp21_limits --test wp21_lexer` covers the configured limits
  and lexer recovery. [WP21's decision record](decisions/wp21.md) describes the fixes.
- `cargo test -p oxblade --test restricted_policy` and `cargo test -p oxblade --lib restricted::`
  cover restricted policy v1 admission, exact outputs, phase budgets, numeric boundaries and cache
  isolation; `cargo test -p oxblade-laravel --test restricted_cli` covers `blade:check --restricted`.
- Fuzzing, on rz or in CI, never on the Pi: `fuzz/seed.py` fills `fuzz/corpus` from `conformance/cases`, then
  `RUSTC_BOOTSTRAP=1 cargo fuzz run <target> --fuzz-dir fuzz -- -max_len=16384 -timeout=30`. Targets:
  `lex_parse`, `expressions`, `render`, `escape`, `json_js`, `migrate_cli`, `restricted`. A crash lands in
  `fuzz/artifacts/<target>/`. On 2026-12-14 against `0.6.6` (`-max_len=16384 -timeout=30`, ~48–50 s per
  target with ASan enabled), parser and compiler targets completed with 0 OOMs, 0 timeouts, and 0 crashes:
  `lex_parse` (30,254 execs, cov 6,337), `expressions` (100,218 execs, cov 19,569), `render` (30,261 execs,
  cov 29,081), and `restricted` (441,698 execs, cov 3,589).
- An outside review of the escaping and the trusted-markup design is still due before 1.0.

## Reporting a problem

See the [security policy](../SECURITY.md) for supported versions and response times.

Report a vulnerability privately, not in a public issue: use "Report a vulnerability" under the repository's
Security tab on GitHub (`bowerbird-si/oxblade`). Send:

- the oxblade version or commit and, for the adapter, the Laravel for Rust version;
- the smallest template and data that show it, with the output you got and the output you expected;
- for a panic, abort or hang, the input and the limits in use.

A bug that only produces wrong HTML (not unsafe HTML) can go in a normal issue with a conformance case.
