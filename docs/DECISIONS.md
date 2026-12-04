# Decisions

Choices the spec left open, and why they were made. Newest last. Each entry: date, work package, decision,
reason.

- **2026-12-04, setup.** The repository starts private under `bowerbird-si`; CI runs on GitHub-hosted
  runners (Rutger). Crates are `oxblade`, `oxblade-macros`, `oxblade-laravel`, `oxblade-cli` and
  `oxblade-mail`; nothing is published before Rutger's go.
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
