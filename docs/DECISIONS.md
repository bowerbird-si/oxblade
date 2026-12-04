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
