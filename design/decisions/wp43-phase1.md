# WP43 phase 1 — Compile and render independent regions

2026-12-05. Implements the first phase of the [approved region design][design].

- The parser retains the region's syntax for static tools. The compiler indexes call sites by
  opener span. Bodies share immutable node storage with the syntax tree and have their own row
  compilation, layout separator and entry in declaration order. Lexical imports share an
  immutable arena, with one entry per import and one index per region. The
  compiler rejects transfers that can statically be seen to cross the boundary. Dynamic depths
  are checked at the boundary, never returned as control flow to the caller.
- The package registers a trusted catalogue of logical loader keys. An inline invocation without
  a catalogue key can run, but cannot mint a selection. This includes raw string and component
  templates. Anonymous lookups that do not return a key remain unselectable. Explicit
  component aliases can use their actual loader key. Standalone entry checks the catalogue,
  source revisions, effective compiler configuration, kind, and both directive boundaries
  before invoking the callback.
- A body starts from package-supplied data, preceding lexical imports from its defining
  source, and request facts. The prologue can add bindings and change the region state.
  Stacks, sections and once keys are shared with the enclosing render. Slot capture and
  component-local state do not leak across the boundary. Each standalone entry starts anew.
- Phase 4 uses the shared loader cache and [WP40's compile configuration][config].
  Add effective region directive pairs, registration IDs and versions to WP54's ordinary
  parser settings. Both region names participate in directive collision checks.
  Source transforms also key the original revision and generated token and diagnostic mappings.
  Both normal rendering and precompile reuse compatible programs across environments. The
  Finder replaces superseded transformed inputs in the same compile slot, comparing the
  full compile key before reuse. The legacy cache path and keys are unchanged without a
  region registration. Generated errors map
  to the template directive call site. Prepare and precompiler hooks diagnose against their
  resulting source text because those hooks do not return an origin map.
- The renderer uses WP54's exact-source program index for all renders. Two texts with the
  same diagnostic name keep their own programs and spans, so revisiting the first text
  preserves implicit `@once` without dropping the second text.
- Request callbacks can access host-only typed values on the response budget handle. This
  leaves the public `RequestContext` struct layout intact. View hooks, region callbacks
  and callbacks within region bodies carry the active budget even when the caller
  supplied no handle. Ordinary inline and eager directive callbacks preserve a request
  without a budget, as in 0.3.0. See [WP58](wp58.md). Each body execution, including an
  empty repeat, consumes one expansion unit before running its prologue.
- Both opener evaluation sites share the labeled and spanned argument path from phase 2.
  The checker validates the declared body scope and defers the opener's scope to the
  package. It reports an unguarded read of the possibly absent request user unless the
  package or child binds that name definitely. Lazy blocks and early region completion
  remain separate phases.

[design]: https://github.com/bowerbird-si/oxblade/pull/50
[config]: https://github.com/bowerbird-si/oxblade/pull/48
