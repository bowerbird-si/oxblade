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

## Validate view and fragment selections

The core filesystem loader accepts dot-separated view names, with an optional namespace.
The Laravel adapter delegates to the framework finder, which also accepts explicit
slash-separated filenames and spaces in path segments. Use an application allow-list when
a request chooses a view.

Each missing fragment name contributes the whole rendered view. Validate names against an
allowlist if the requested fragment controls what a caller may see.

## Resource limits

The evaluation allowance defaults to 1,073,741,824 units per render chain. Expressions and
dispatch have a base cost. Collection traversal and comparisons, text processing, and
known-size constructions also spend work. Reading stored collection length or emptiness
does not scan the collection. Exhaustion returns a source-positioned `ErrorKind::Limit`
with the message `render work limit exceeded`.

The default is about 4.61 times the heaviest render measured when setting it, a 10,000-row
report with five string helpers per row on shared multi-KiB values (233,070,007 units).
A report at the 8 MiB output ceiling used 8,400,900 units. The HTML and plain-text mail
digests used 254,148 and 254,114 evaluation units, respectively. The [WP63 decision](../design/decisions/wp63.md)
records all four fixtures. The 8 MiB output ceiling is separate and unchanged.

Use `Environment::builder(loader).work_limit(units)` to tighten the ceiling for a
specific environment. In Laravel, configure the builder with
`BladeEngine::extend(|builder| builder.work_limit(units))`. The shape of `Limits` is unchanged.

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
