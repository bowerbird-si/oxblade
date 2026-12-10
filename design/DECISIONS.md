# Decisions

Choices the spec left open, and why they were made. Newest last. Each entry: date, work package, decision,
reason.

- **2026-12-04, setup.** The repository starts private under `bowerbird-si`; CI runs on GitHub-hosted
  runners (the owner). Crates are `oxblade`, `oxblade-macros`, `oxblade-laravel`, `oxblade-cli` and
  `oxblade-mail`; nothing is published before the owner's go.
- **2026-12-04, setup.** The engine starts as an AST interpreter over a resolved tree. The spec's M0
  comparison with a compiled instruction list happens once the renderer exists (WP09); the simpler design
  stays unless the other is clearly faster.
- **2026-12-04, WP05.** Shape definitions use separate Serde directions. A registry stores qualified
  Rust names and source locations and resolves recursive edges by reference. Flattened fields retain
  their source type and declaration order so the checker can resolve struct keys and recognize
  dynamic map keys. Concrete linked types register through inventory. Generic instantiations enter
  the registry when a concrete model uses them.
- **2026-12-04, WP05.** Custom Serde functions describe an unchecked value in the direction where
  they run. An explicit shape override supplies the wire type. The Decimal integration describes
  rust_decimal's default Serde mode. Apps that set alternate Decimal wire formats can annotate those
  fields with the corresponding shape.
- **2026-12-04, WP02.** Use paired templates and a shared tagged `data.json` per case. Plain JSON covers
  lists and records, and explicit tags preserve collections, HTML, objects, dates, error bags, ordered
  array keys, and float bits. Keep one generated `expected.html` per case, with PHP 8.4 as the CI reference.
  Each case boots a fresh Laravel process so render state stays local.
- **2026-12-04, WP02.** Follow the parity matrix for missing fragments. Laravel 13.39 returns the full
  view for an unknown fragment, as recorded in `directives/fragment-missing`. The Syntax section's
  earlier statement that a missing fragment raises an error conflicts with that result.
- **2026-12-04, WP02.** W11's surrounding spaces apply to the opening slot tag. Laravel 13.39 compiles the
  closing tag with a leading space only. An ASCII identifier immediately after it joins the generated
  directive name, so it remains text. The adjacency fixtures use punctuation to isolate the spacing rule.
- **2026-12-04, WP03.** The encoders accept a borrowed `JsonValue` view. Its ordered array keys
  retain PHP's list/object distinction, while `serde_json::Value` objects retain their object
  shape. Numbers outside PHP's signed integer range follow PHP JSON decoding into a double.
  Explicit `@json` flags replace Blade's defaults. `@js` combines caller flags with Laravel's
  required flags. Encoding returns typed errors so the renderer can apply the directive's
  error policy and attach the source span.
- **2026-12-04, WP04.** The component and slot renderer inserts static fragments and already
  escaped interpolations via `insert_literal`, sanitizes bound attributes via `insert_bound`,
  and forwards bags via `forward`. Prop extraction happens before these bag entry paths. This
  preserves the spec's single escape for a literal echo and keeps existing entities intact
  during forwarding. Conditional transformations use Rust callbacks with Boolean conditions.
- **2026-12-04, WP01.** Template nodes, expressions, statements and patterns each have a half-open
  UTF-8 byte span. The source map resolves spans to one-based lines and Unicode scalar columns.
  Give the lexer a directive table before parsing. It retains source spelling through spans in
  both modes, and lossless mode treats PHP expressions as opaque. The template parser lowers
  W2/W5 newline removal, W11 slot padding and the discarded W12 switch prefix into the tree.
  W6/W9 require rendered output, so the renderer owns those trims and the leading trim of
  inherited views. Template directives keep the original argument span alongside parsed operands.
- **2026-12-04, WP01.** Runtime strings and trusted HTML use `Cow<str>`, lists use vectors,
  and maps use insertion-ordered string keys. Keep the framework's JSON tree borrowed by
  reference. The render-local object trait starts with type identification and shared ownership
  through `Rc`. WP07 owns object dispatch and evaluation. Group directives by typed operation
  and expose conditional branches, loop patterns, sections, and slot/tag attributes directly in
  the AST so the compiler and checker can share one representation.
- **2026-12-04, WP15.** The framework's paginator JSON has no page parameter name, appended query
  values, or window size. Numbered links replace the final value in `first_page_url` and preserve
  its encoded parameter and URL bytes. The view adapter starts with Laravel's window width of
  three and recomputes `UrlWindow` when `on_each_side` sets a width. It ignores the serialized
  window. Numbered range generation is lazy, so a renderer can apply its iteration limits.
- **2026-12-04, WP15.** Simple pagination has no total or last page number. Cursor pagination has
  no page numbers, item offsets, or numbered links. Cursor navigation uses the serialized next
  and previous URLs. An empty cursor page with both URLs absent can come from several cursor
  states, so the adapter treats it as a single page. `links()` exposes a view and data for the
  renderer to resolve, allowing overrides under `vendor/pagination`.
- **2026-12-04, WP15.** Laravel 13.39 defaults to the Tailwind views and ships the older Bootstrap 3
  markup under `bootstrap-3` and `simple-bootstrap-3`. The oxblade bundles named `default` and
  `simple-default` use those Bootstrap 3 sources.
- **2026-12-04, WP06.** The CLI pins Mago 1.59.0 for the workspace's Rust 1.99 minimum. Mago
  1.62 and 1.63 require Rust 1.100. The temporary Blade reader returns contiguous source slices,
  and Mago parses PHP inside those slices or synthetic statement wrappers. The CLI writes
  matching paths with the `.blade.html` suffix and resolves the optional default config from
  the working directory.
- **2026-12-04, WP06.** The migration config's `[types]` keys use migrated expression names
  such as `city.score` and kinds such as `int`, `float`, `bool`, `string`, `list`, and `map`.
  `[classes]` maps PHP classes to Rust paths, alongside the spec's `[helpers]` and `[shared]`.
  Conversions with unknown types emit line-specific warnings. PHP truthiness and loose equality
  use explicit helpers because even strings of one type can differ from Rust's answer.
  A `switch` with loose comparisons selects a numbered case once and leaves fall-through and
  break in Blade. Mixed-validity PHP blocks stay inert as a unit so the CLI cannot leave a
  partially translated sequence of assignments active.
- **2026-12-04, WP06.** The corpus and documentation fixtures verify lossless reading, translation,
  and reporting separately from the in-progress engine. The comparison snapshot records exact
  source matches. The hand-written examples can assume view-model types, middleware values,
  and registered component methods that the default CLI run has no way to infer.
- **2026-12-04, WP16.** Use Comrak 0.57 (BSD-2-Clause) for Laravel's CommonMark core and tables. In the
  initial seven PHP cases, Comrak matched five verbatim and pulldown-cmark 0.13 (MIT) matched two.
  Comrak already matched multiline table markup, the legacy alignment attributes, and generated text
  escaping. Keep raw HTML as Laravel does and customise Markdown link and image rendering to apply
  League's URL policy and preserve newlines in alt text. Append the document's final newline when needed.
- **2026-12-04, WP16.** Implement the ordered CSS cascade over MIT-licensed dom_query with cssparser
  for tokenisation. css-inline 0.25 (MIT) changed the doctype, attribute order, table structure, and
  declaration formatting in the PHP comparison. Laravel's inliner sorts rules by specificity and source
  position, moves replaced declarations to the winning position, then appends the element's existing
  inline declarations. Match that ordering explicitly. Preserve embedded style elements and skip at-rules
  when inlining. Serialize the mail tree with the legacy HTML formatting and UTF-8 output measured
  against PHP's DOMDocument. HTML5 tree repair can differ from libxml on arbitrary raw markup.
- **2026-12-04, WP16.** Expose Markdown parsing at the same slot boundaries as Laravel and finish HTML
  or text after the component render. The caller selects the format and supplies the shared mail metadata
  and helper bindings. The Laravel for Rust adapter still needs an explicit mail-format signal before
  wiring these stages. `Template::is_plain_text()` alone does not distinguish the two Markdown mail renders.
- **2026-12-04, WP16 (orchestrator).** `oxblade-mail` depends, unmodified, on four MPL-2.0 crates from Servo
  (`cssparser`, `cssparser-macros`, `selectors`, `dtoa-short`), pulled in by `dom_query`. MPL-2.0 is file-level
  copyleft: it applies only to changes in those crates' own files, so distributing oxblade under MIT OR
  Apache-2.0 is unaffected. The licence rule for dependencies is therefore MIT, Apache-2.0, BSD, ISC, Zlib, or
  MPL-2.0 used unmodified. `CREDITS.md` lists them.
- **2026-12-04, WP11a.** Laravel for Rust 0.2 has no general `View::with`. Use
  `prepare_view(model).with(...).build()` for plain-data overrides and `view(model)` when building
  a framework view directly. Both constructors report serialization errors. A builder override
  drops provenance for the whole field, even when its replacement has matching bytes. The reader
  uses JSON pointers, requires the original view layer to supply the visible field, and keys
  the resulting trust by JSON node identity. Framework assertions still see the original JSON
  representation.
- **2026-12-04, WP11a.** Alias declarations list placeholders in URI order when they declare model
  keys, so positional values resolve the same keys as named ones. Framework URI field selectors take
  precedence. The released framework exposes typed routing only, so the optional `route-named`
  feature accepts a fallback resolver an application can wire to newer framework APIs. Policy names
  are explicit at check time because the framework's policy methods carry no public name metadata.
- **2026-12-04, WP27.** Apply one validated attribute path, share render budgets and follow
  Blade's `@empty` and legacy echo rules. See [WP27](decisions/wp27.md).
- **2026-12-04, WP28.** Carry limits through Laravel view operations and mail, and confine CLI
  writes to their destinations. See [WP28](decisions/wp28.md).
- **2026-12-04, WP29.** Release archives use registry formatting helpers and retain a
  path-only test dependency from macros to the engine. Document the engine APIs and hide
  its internal compiler pipeline in rustdoc. See [WP29](decisions/wp29.md).
- **2026-12-04, WP30.** Bound owned props, typed view data and translation matcher construction.
  Reconcile the paginator checker and fragment contract with the renderer. See [WP30](decisions/wp30.md).
- **2026-12-04, WP31.** Bound component data and service projections before recursive conversion.
  Align paginator method calls and page-key lookup with the checker. See [WP31](decisions/wp31.md).
- **2026-12-04, WP32.** Send numbered pagination maps through the collection dispatcher and bound
  typed input to the adapter's first-view helper. See [WP32](decisions/wp32.md).
- **2026-12-04, WP33.** Keep integer page keys in an adapter object, and align checked collection
  keys and map chunks with their runtime types. See [WP33](decisions/wp33.md).
- **2026-12-05, WP35.** Register components for a tag prefix, resolved after exact names and before
  anonymous views, and let package service providers contribute engine extensions at boot. Invoked
  tag names never become compiled-view cache keys. See [WP35](decisions/wp35.md).
- **2026-12-05, WP36.** Provide the PHP helpers migrated views call, check every emitted `php::` call
  against the runtime, keep migrated props untyped unless `[types]` declares them, and leave
  component-like text inside script template literals alone. See [WP36](decisions/wp36.md).
- **2026-12-05, WP37.** Fix the release review's six findings in prefix resolution, PHP helper limits,
  migration output, decoded object iteration and the adapter checker. The migration default changes in
  0.2.0. See [WP37](decisions/wp37.md).
- **2026-12-05, WP26.** `blade:check` checks the registrations the renderer uses: the package
  snapshot from boot, app components, tag prefixes, function directives and helpers with declared
  signatures. Parity tests compare runtime dispatch with checker signatures in both directions.
  See [WP26](decisions/wp26.md).
- **2026-12-05, WP39.** Migrated ternaries and `??` keep the collection echo, CSS helpers treat
  canonical decimal keys as positional, and Rust component and extension code can push, prepend
  and run once on named stacks. See [WP39](decisions/wp39.md).
- **2026-12-05, WP43 phase 1.** Compile region bodies as independent entries, reopen trusted loader
  keys for standalone rendering, and key shared programs by their compile configuration. See
  [WP43 phase 1](decisions/wp43-phase1.md).
- **2026-12-05, WP44.** Fix the 0.2.1 review's engine and checker findings: stack names and once keys
  count against render limits, checker signatures match dispatch with checker/renderer parity pairs,
  class component views defer runtime-bound calls, and CSS helpers classify keys with PHP `is_numeric`
  as Laravel does. The CSS change is breaking, so the release is 0.3.0. See [WP44](decisions/wp44.md).
- **2026-12-05, WP45.** Fix the review's migration findings: keep explicit `collect(...)`, follow PHP
  8.4's implicit index after negative keys, and keep numeric CSS keys positional. See [WP45](decisions/wp45.md).
- **2026-12-05, WP46.** Check class component views along their real render path: class props and
  exposed methods carry into their includes, not into ordinary callers of the same file. Collection
  methods dispatch on list/map unions. A test checks every renderable conformance fixture.
  See [WP46](decisions/wp46.md).
- **2026-12-05, WP47.** Keep collection identity through collection methods in migration, and migrate
  every conformance case in a round-trip test against Laravel's bytes. See [WP47](decisions/wp47.md).
- **2026-12-05, WP43.** [Regions](decisions/wp43.md) compile into separately enterable template bodies
  with explicit scope and trusted loader keys.
  [Phase 2](decisions/wp43-phase2.md) makes labels and argument spans visible to directive callbacks.
  [Phase 3a](decisions/wp43-phase3a.md) adds a single-use lazy body for custom blocks.
  [Opener sites](decisions/wp43-site.md) give directive and component callbacks stable per-revision keys.
  [Phase 3b](decisions/wp43-phase3b.md) lets directives finish opted-in region bodies early.
- **2026-12-05, WP40.** Compile registered tag namespaces as WP35 components with strict source
  tag pairing, and expose explicit request facts to components. See [WP40](decisions/wp40.md).
- **2026-12-05, WP41.** Register paired Rust callbacks over evaluated arguments and a rendered
  body. Keep captured bytes charged and allow one unchanged forward. See [WP41](decisions/wp41.md).
- **2026-12-05, WP48.** Fetch a pinned views-only upstream corpus and ratchet per-project migration,
  compile and byte-parity counts. Run third-party Blade PHP in an isolated oracle. See [WP48](decisions/wp48.md).
- **2026-12-05, WP49.** Fix the corpus's migration findings: no zero-pending compile failures remain,
  and CSS at-rules and unknown directives stay literal. See [WP49](decisions/wp49.md).
- **2026-12-05, WP50.** Fix the third review's migration findings: translated collection methods keep
  PHP keys or report pending, named slots keep PHP truthiness, and every zero-pending migrated case
  must pass `blade:check`. No migration exception skips a whole case. See [WP50](decisions/wp50.md).
- **2026-12-05, WP51.** Fix the third review's checker findings: missing class views, collection
  union types, `@use` aliases and loop depths. The checker corpus compares the exact multiset of
  expected errors. See [WP51](decisions/wp51.md).
- **2026-12-05, WP53.** Migrate dynamic reads through explicit PHP offset helpers and recover
  verified collection overloads without changing native Rust indexing. See [WP53](decisions/wp53.md).
- **2026-12-05, WP52.** Let the migration config list an application's directives, conditions and
  include aliases, translate only their arguments, and keep numeric branches one type.
  See [WP52](decisions/wp52.md).
- **2026-12-05, WP53.** Migrate untyped offsets through `php::offset_get`, keep only behaviour-changing
  collection methods pending, and fix the corpus render regressions. See [WP53](decisions/wp53.md).
- **2026-12-05, WP54.** Close the final corpus, migration and compiler-cache review findings.
  See [WP54](decisions/wp54.md).
- **2026-12-05, WP55.** Numeric string range endpoints are a deliberate exception to Rust-first typing.
  Preserve PHP's comparison in migrated integer-counter loops. See [WP55](decisions/wp55.md).
- **2026-12-05, WP56.** Fix the last 0.3.0 check: unproven collection receivers and chunk elements
  report pending, `php::array_unique`, `php::array_merge` and `php::pow` move to a later release,
  and expected range errors include their location. See [WP56](decisions/wp56.md).
- **2026-12-05, GIN-4841.** Resolve opt-in migration presets to generic extension rename tables.
  See [Migration rename tables and presets](decisions/migration-renames.md).
- **2026-12-05, WP57.** Let separate renders share an explicit request-scoped stack and once store,
  without sharing compiled or rendered output. See [WP57](decisions/wp57-shared-render-state.md).
- **2026-12-05, WP58.** Preserve callback limit compatibility and fix nesting trust, deferred
  marker accounting and capture lifetime. See [WP58](decisions/wp58.md).
- **2026-12-05, WP59.** Expose package boot errors, lazy body interruption and render mode.
  Preserve deferred parent markers on unchanged block forwards. See [WP59](decisions/wp59.md).
- **2026-12-05, GIN-3088.** Pass an explicit response budget through Laravel's existing view
  path and preserve the rendered view's trust. See [nested Laravel views](decisions/laravel-nested-views.md).
- **2026-12-05, WP60.** Record only an explicitly wrapped Laravel response view, preserving
  the trust and separation of its original data layers. See [WP60](decisions/wp60.md).
- **2026-12-05, WP61.** Route directive expansions through the loader cache contract and
  cache deterministic source transforms. See [WP61](decisions/wp61.md).
- **2026-12-05, WP64.** Preserve patch-release rendering behavior, bind Laravel nested
  results to the exact live view, and replace superseded cache entries. See [WP64](decisions/wp64.md).
- **2026-12-05, WP62.** Share cumulative resource limits across synchronous discovery renders,
  with local nesting and a separate response budget. See [WP62](decisions/wp62-shared-budget.md).
- **2026-12-05, issue 56.** Add template closures: a body sub-program that a package binds as a
  callable value, entered in a fresh renderer, with no sections or fragments in a body.
  See [Template closures](decisions/issue-56-template-closures.md).
- **2026-12-05, WP66.** Plan opt-in structural markers, borrowed mount and loop facts, and runtime
  attribute-bag methods. The marker planner ships first, targeting 0.3.5.
  See [WP66](decisions/wp66-structural-instrumentation.md).
- **2026-12-05, WP63.** [Meter evaluation work](decisions/wp63.md) without adding a field to `Limits`.
- **2026-12-05, WP65.** Dispatch selected-region renders through the registered Laravel engine
  without executing the caller. See [WP65](decisions/wp65.md).
- **2026-12-06, restricted policy.** Plan an engine-owned policy for untrusted templates in 0.4:
  a sealed restricted environment, JSON-only input, an allow-listed language admitted before any
  of it runs, and bounded compile, preparation, evaluation and diagnostics. See
  [Restricted policy](decisions/restricted-policy.md).
- **2026-12-06, WP73.** Let a response opt in to sharing completed sections across renders using
  `RenderState`. See [WP73](decisions/wp73.md).

- **2026-12-06, WP67.** Keep PHP arithmetic and scalar ordering in explicit migration helpers.
  See [WP67](decisions/wp67.md).
- **2026-12-06, WP74.** Keep Markdown helpers on by default and let standalone builds omit their
  parser. See [WP74](decisions/wp74-markdown-feature.md).
- **2026-12-06, WP75.** Re-mint bound region selections from authenticated mount descriptors.
  See [WP75](decisions/wp75.md).
- **2026-12-06, WP72.** Preserve PHP variable state through element writes and loop bindings.
  See [WP72](decisions/wp72.md).
- **2026-12-06, issue 55.** Let a package rewrite the source of an escaped echo before it is
  parsed, keyed by its registration in the compile configuration.
  See [Echo source transforms](decisions/issue-55-echo-source.md).
- **2026-12-10, issue 174.** Keep directive spellings inside quoted `{{ … }}` echoes literal rather
  than synthesizing Laravel's compiled PHP source (`<?php ... ?>`) into echoed strings; tracked as a
  deliberate deviation in `docs/getting-started.md` and `conformance/cases/compiler/directive-in-quoted-echo`.
