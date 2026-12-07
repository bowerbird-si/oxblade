# Issue 55. Echo source transforms

Date: 2026-12-06. See [issue #55](https://github.com/bowerbird-si/oxblade/issues/55).

## Context

A package that adds syntax inside `{{ … }}` had only the source hooks. A precompiler sees the whole
template as text, so it has to find echoes the way the lexer does: skip directive arguments, parse
component tags for attribute echoes, apply the rules for `@{{`, `@@{{`, `{{{`, `{!!` and comments, and
keep the masked markers intact. It cannot fail, and the rewritten text shifts every diagnostic that
follows it in the view.

## Decision

`EnvironmentBuilder::echo_source(registration, callback)` registers a transform that sees the source
of one escaped echo before it is parsed. The lexer still decides what an echo is, so the transform
runs exactly where the parser read an echo: template echoes and echoes in component attribute values.
Raw echoes, legacy echoes and `@{{ … }}` are left out, as are comments, verbatim and code blocks,
which never reach the parser as echoes.

- Blade comments are removed before the callback runs, so it sees the expression the parser sees.
- Transforms chain in registration order. `None` keeps the original source and the existing
  comment-aware span mapping. `Some(text)` is parsed against the echo's own span with every reported
  position mapped to a UTF-8 boundary inside it. A callback error keeps its message and takes the
  original echo body span, even if the callback supplied one.
- The callback list lives in the environment's extensions. The directive table carries only the
  registration keys and keeps its auto-traits. The environment cache, `render_str`, template
  expansion and `parse_source` for the checker all pass the callbacks to the parser.
- The compile configuration records each transform's `Registration` as an `(id, version)` pair, like
  the source hooks of [WP61](wp61.md), so a shared loader cache never serves a program compiled under
  another transform or version. An echo transform leaves the source bytes unchanged, so it cannot
  rely on a cache key that includes the prepared text, as the unkeyed source hooks do. A registration
  is therefore required. Bound region selections and re-mintable descriptors also include the ordered
  registration pairs. The descriptor digest is unchanged when there are no echo transforms.
- All replacements in one template compilation, including intermediate results from a chain,
  count toward an 8 MiB limit. This uses the same cap as directive expansion and reports a
  `SourceSize` limit rather than a request budget error. A budgeted cold compilation also charges
  each replacement to the work allowance before it can reach the next hook or the expression parser.

## Consequences

- Positions inside a rewritten echo are approximate: tokens past the original echo's end collapse
  onto that end. The checker uses the mapped field token span and keeps its diagnostics, but does not
  offer fixes for approximate spans. A package can give more detail in the message of a callback error.
- A Blade `Blade::extend` callback is textual, so it also sees `{{{ … }}}` and `@{{ … }}`. The
  conformance case `extensions/echo-source` pairs the two only where they agree.
