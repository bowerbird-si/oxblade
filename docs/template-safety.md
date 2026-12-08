# Template safety

Keep templates and view roots under application control. Treat values from requests, users
and external services as untrusted data.

## Choose the output form for the context

- Use `{{ value }}` in HTML text and quoted HTML attributes. Validate URL schemes and CSS values
  before passing them to a view. Keep attribute names under application control.
- Use `@js(value)` in a script block or an expression in a double-quoted JavaScript attribute.
  Use `@json(value)` with its defaults in a script block, an application/json data block or a
  single-quoted attribute. An explicit `@json` flag list replaces Blade's default HTML-safe flags.
  Keep the default flags or include `hex_tag`, `hex_amp`, `hex_apos` and `hex_quot` explicitly when
  embedding JSON in a script. `@js` always adds its required flags. Borrowed JSON integers through
  `u64::MAX` are emitted as exact decimal digits. JavaScript numbers can lose precision above
  `2^53 - 1` when read back, including through `JSON.parse`. JSON encoding charges output and
  expansion. Its depth comes from the directive's argument (default 512). Partial-output mode
  can continue past that depth.
- Reserve `Html` and raw echoes for content the application trusts as markup.
- `@lang` and `@choice` write their resolved result as raw output for Blade compatibility.
  This includes replacement values and the original key when a translation is missing. Use
  `{{ __(key, replacements) }}` or `{{ trans_choice(key, count, replacements) }}` for dynamic keys
  and replacements in HTML text or quoted attributes.
- In HTML Markdown mail, escaped slot text is still parsed as Markdown. Links, images and
  formatting can remain active. Pass untrusted text through a Markdown-escaping step when
  it must appear literally.

```blade
{{-- Safe in HTML text and quoted attributes --}}
<p>{{ user.bio }}</p>
<a href="{{ validated_url }}" title="{{ user.name }}">Profile</a>

{{-- Safe in script blocks and JS event attributes --}}
<script>const user = @js(user);</script>
<script type="application/json" id="boot">@json(state)</script>

{{-- Safe dynamic translations (escaped) instead of raw @lang --}}
<p>{{ __('Hello, :name', { name: user.name }) }}</p>
```

## Validate view and fragment selections

The core filesystem loader accepts dot-separated view names, with an optional namespace.
The Laravel adapter delegates to the framework finder, which also accepts explicit
slash-separated filenames and spaces in path segments. Use an application allow-list when
a request chooses a view.

Each missing fragment name contributes the whole rendered view. Validate names against an
allowlist if the requested fragment controls what a caller may see.

### Serialized region and marked HTML carriers

When persisting structural region selections (`SelectionDescriptor::to_bytes`) or marked slot
carriers (`MarkedHtml::to_bytes`) across requests, treat the bytes as trusted markup and
capability metadata. Their trailing 32-byte BLAKE3 checksum detects corruption, not forgery.
Store them server-side or inside an HMAC-signed snapshot and call `from_trusted_bytes` only
after verifying the signature and mount association. Never pass unauthenticated request input.

## Resource limits

Use `Error::limit_kind()` to distinguish limits without parsing diagnostic text. If
request data exhausted a budget (`LimitKind::is_budget()`), map it to a client error.
Treat authoring limits as server errors and log the diagnostic for the template maintainer.

```rust
use oxblade::{
    engine::{Environment, Limits, RECOMMENDED_WORK_LIMIT},
    error::{ErrorKind, LimitKind},
    loader::MemoryLoader,
};
use serde_json::json;

let env = Environment::builder(MemoryLoader::new().view("page", "{{ items.multiply(20000).len() }}"))
    .work_limit(RECOMMENDED_WORK_LIMIT)
    .limit_ceiling(
        Limits::default()
            .with_depth(32)
            .with_output(2 * 1024 * 1024)
            .with_iterations(50_000)
            .with_expansion(50_000),
    )
    .build();

let err = env.render_json("page", &json!({ "items": [1, 2, 3, 4] })).unwrap_err();
if err.kind == ErrorKind::Limit {
    match err.limit_kind() {
        Some(kind) if kind.is_budget() => {
            // Map Output, Dump, Iterations, Expansion, Work, or Depth to a client/4xx error.
            assert_eq!(kind, LimitKind::Expansion);
        }
        _ => {
            // Authoring limits (SourceSize, DirectiveExpansion, NestingDepth) are 5xx server errors.
        }
    }
}
```

Evaluation work is metered and **bounded by default** via `Limits::work`
(`oxblade::engine::DEFAULT_WORK_LIMIT`, 1,073,741,824 units). Exhaustion returns a
source-positioned `ErrorKind::Limit` with `LimitKind::Work` and the message
`render work limit exceeded`. Expressions, dispatch, collection traversal, text processing
and known-size constructions spend work. Length and emptiness checks use collection metadata
where available.

The default ceiling (`DEFAULT_WORK_LIMIT`, equal to `RECOMMENDED_WORK_LIMIT`) is calibrated
on the measured corpus at about 4.61 times the heaviest realistic render: a 10,000-row report
used 233,070,007 units on five string helpers per row, an 8 MiB report used 8,400,900 units,
a 10,000-row report of three-word policy teasers used 700,007, and the HTML and plain-text mail
digests used 254,153 and 254,114 units, while pathological large-string comparison loops stop
well under a second. The separate 8 MiB output ceiling is unchanged. Pass
`oxblade::engine::UNLIMITED_WORK_LIMIT` (`Limits::default().unlimited_work()`) if a trusted
offline job needs an unrestricted allowance.

Adjust the ceiling per environment with `Environment::builder(loader).work_limit(units)` or
`Options::default().with_limits(Limits::default().with_work(units))`. In Laravel, configure the
builder with `BladeEngine::extend(|builder| builder.work_limit(units))` or
`BladeEngine::new().options(...)`.

To keep a set of limits as an upper bound, call `EnvironmentBuilder::limit_ceiling(ceiling)`
after everything else that configures the builder, including extensions and `options`. It
lowers the configured depth, output, iteration, expansion and evaluation work limits to the
ceiling where they are higher, and keeps any limit that is already tighter. A later `options`
call replaces the limits again.

Use `RenderBudget::with_work_limit(units)` to narrow an explicit request budget, or
`SharedBudget::with_work_limit(units)` to narrow a shared allowance across synchronous
roots. Both return handles to the original counters. They do not reset, increase, or
reserve work. Nested synchronous renders and recipe replays inherit work from the active render
scope, even if a callback supplies its own budget. Ordinary implicit callbacks still see no
request budget and their nested renders start fresh output, iteration, expansion, and depth
allowances. An explicit request budget shares those counters too. A charge against multiple shared
pools undoes any partial debit if a later pool rejects it. Another thread may briefly see the
lower balance and reject a charge. Earlier successful charges are not refunded when a render fails.

This is defense in depth, not a sandbox, a memory quota, or a wall-clock deadline. It
does not bound application callback execution, compilation, or request and recipe preparation.

The Laravel adapter shares the render budget across pagination subviews and repeated views.
Markdown mail post-processing charges for its final output and bounds CSS inlining work.
The adapter rejects JSON fields nested more than 128 containers deep before building view layers.
Typed view preparation also bounds Serde nesting. Pass the model or override by reference if the
caller needs to dispose of deeply nested source data iteratively.

## Untrusted templates (`RestrictedEnvironment`)

Ordinary `Environment` instances trust their templates as application code. When a package or
application renders inline template source supplied by untrusted authors (for example, stored
notification templates), build a separate sealed restricted environment:

```rust
use oxblade::engine::{EnvironmentBuilder, RestrictedPolicy};
use serde_json::{Map, Value, json};

let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();

let mut data = Map::new();
data.insert("name".into(), json!("Ada <admin>"));
data.insert("items".into(), json!(["one", "two"]));

// Validate source on save without evaluating it.
let source = "<p>Hello {{ name }}</p>@foreach(item in items)<li>{{ item }}</li>@endforeach";
env.check_str(source).unwrap();

// Render over explicit borrowed JSON data with no loader or request context.
let html = env.render_str(source, &data).unwrap();
assert_eq!(html, "<p>Hello Ada &lt;admin&gt;</p><li>one</li><li>two</li>");
```

Policy v1 allows only literal text, Blade comments, double-encoded `{{ }}` / `{{{ }}}` echoes,
`@if` / `@unless` / `@elseif` / `@else`, `@foreach` / `@forelse` over JSON arrays with a single
borrowed item binding, `@checked` / `@selected` / `@disabled` / `@readonly` / `@required` / `@bool`,
and a small expression subset (literals, single-segment paths, field/index access, `!`, `??`,
`&&`, `||`, `==`, `!=`). Raw echoes (`{!! !!}`), `@class`, `@style`, `@code`, `@let`, calls,
methods, collections, ranges, includes, layouts, components and custom registrations are rejected
with `ErrorKind::Check`.

**Escaping vs. HTML sanitization:** Restricted mode double-encodes interpolated data values and
protects the server and unexposed host data with finite preparation, compile, evaluation and
diagnostic ceilings. It does **not** sanitize the template's own literal HTML (including
`@verbatim`), nor does HTML escaping make unquoted attributes, `<script>`, `<style>` or `href` URL
schemes safe. Sanitize the rendered HTML or serve it in an isolated origin if hostile template
authors can write markup viewed by other users.

To validate stored template files from a Laravel app CLI without inheriting application engine
registrations, run `blade:check --restricted <file>...`.

## Reporting vulnerabilities

See the [Security policy](../SECURITY.md) for private disclosure instructions, response timelines,
supported versions and published advisories.
