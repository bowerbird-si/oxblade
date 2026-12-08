# Status

Work packages, their Linear issues and their state. The orchestrating session updates this file; work
packages update their own row in their pull request.

| WP | What | Linear | Depends on | State |
| --- | --- | --- | --- | --- |
| WP01 | Foundation: contracts, lexer, expression and template parsers, whitespace | GIN-3079 | | done (renderer-side W6 and W9 go to WP09) |
| WP02 | Conformance harness: PHP oracle, case format, seed corpus, CI check, Rust runner | GIN-3080 | | done (Rust rendering waits for WP09) |
| WP03 | Encoders: `e()`, `@json`, `@js` | GIN-3081 | | done |
| WP04 | Attribute bag | GIN-3081 | | done |
| WP05 | `Shape` trait, descriptors, derives | GIN-3082 | | done |
| WP06 | Migration CLI, first stage | GIN-3083 | | done (32 of 63 examples byte-identical, rest explained) |
| WP07 | Evaluator and library core (operators, methods, `php::` bridge, `format`) | | WP01 | done |
| WP08 | Collections (Laravel names, Rust semantics) | GIN-3069 | WP07 | done |
| WP09 | Renderer core, compile, engine, loader, limits, errors | GIN-4506 | WP01, WP07 | done (engine core; Blade parity fixes WP09b); performance package next |
| WP10 | Components, slots, `@aware`, class components | GIN-4506 | WP09, WP04 | done |
| WP11 | Laravel adapter (Engine, helpers, routes, abilities, trust transport, hot reload) | GIN-2934 | WP09 | done (WP11a foundations, WP11b Engine wiring via GIN-4506) |
| WP12 | `check` | GIN-2936 | WP05, WP09 | done (checker; `blade:check` command wired in WP11b) |
| WP13 | Translations | GIN-3070 | WP09 | done: `Translator`, `JsonTranslator`, replacements and Laravel plural rules (280 locales), 4,523 Laravel fixture records. WP22 wires template helpers, the adapter and the language migration CLI. |
| WP14 | Extension points (directives, conditions, composers, precompilers, stringable) | GIN-3074 | WP09 | done (GIN-4506) |
| WP15 | Pagination views | GIN-3070 | WP11 | done (HTML matches Laravel in conformance) |
| WP16 | Mail Markdown components | GIN-3071 | WP11 | done: all eight components, default and custom theme CSS, and published HTML/text overrides covered by Laravel HTML and text byte comparisons. The explicit `markdown_mail` helper supplies the two rendered bodies pending [laravel/rust-framework#866](https://github.com/laravel/rust-framework/issues/866). |
| WP17 | Speed, fuzzing, security | GIN-2935 | WP09 | done: benchmarks (WP17a, GIN-4507), fuzzing and robustness tests (WP17b, GIN-4537); the five bugs found are fixed in WP21 |
| WP18 | README, guides, demo app, credits | GIN-2939 | all | done (docs published at oss.bowerbird.si/oxblade/) |
| WP19 | Migration CLI, second stage (skeletons, diff mode) | GIN-2937 | WP06 | done |
| WP20 | Performance and stack safety (program cache, lazy `loop`, frame slots, encoder depth limits) | GIN-4535 | WP09, WP17a | done: WP20 (GIN-4535) and WP20b (GIN-4562); 8 of 9 warm scenarios within 1.3x MiniJinja, collection pipeline 1.81x (see PERFORMANCE.md) |
| WP21 | Render resource limits and linear-time lexing (fixes from WP17b) | GIN-4562 | WP17b | done |
| WP22 | Translation runtime: `__`, `trans`, `trans_choice`, `@lang`, `@choice`, adapter dictionaries and locales, `oxblade lang` | GIN-4641 | WP13 | done |
| WP23 | Template and framework parity: multiple fragments, `@dd`/`@dump`, adapter view entry points, attribute bag API, `secure_url`, `action`, `auth()`, Vite build directories, finder locations | GIN-4642 | WP09, WP11 | done; `@fonts` waits on [laravel/rust-framework#863](https://github.com/laravel/rust-framework/issues/863) |
| WP24 | Migration CLI correctness: higher-order collections, key-preserving filters, loose comparisons, actionable TODOs; 32 of 63 examples identical after WP36 stopped inferring prop types from defaults (see the WP24 and WP36 decision records) | GIN-4643 | WP19 | done |
| WP25 | Mail Markdown and paginator coverage: 181 pagination records and six full emails byte for byte with Laravel | GIN-4644 | WP15, WP16 | done |
| WP26 | Checker parity with the runtime registrations from WP22 and WP23 | | WP22, WP23 | done |
| WP29 | First release packaging, kit upgrade and user and security docs | GIN-4664 | WP27, WP28 | done (0.1.0–0.3.6 released on crates.io) |
| WP63 | Per-render work limit, shared budgets, translation and component metering | | WP21 | done (0.3.5–0.3.7) |
| WP66 | Structural marker instrumentation, capture replay, attribute bag methods, `Value::marked_html`, `Slots::marked`, `MarkedHtml::to_bytes` | | WP09, WP10 | done (0.3.6–0.3.7) |
| WP87 | Template closure directives (`EnvironmentBuilder::closure_directive`, `#56`) | | WP14, WP12 | done (0.3.7) |
| WP93 | Multi-engine comparison benchmarks (`oxblade`, `minijinja`, `rustblade`, `askama`, `sailfish`) | | WP20 | done (0.3.7 baseline in PERFORMANCE.md) |
| WP99 | Restricted Policy v1 for untrusted templates (`RestrictedPolicy::v1`, `RestrictedEnvironment`, `blade:check --restricted`, `#78`) | | WP21 | done (0.4.0) |
| WPfmt2 | Formatting bridge to laravel-rust-format | GIN-4536 | WP07 | done (955 of 955 conformance cases; lockfiles updated to 0.1.7) |
