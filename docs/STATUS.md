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
| WP07 | Evaluator and library core (operators, methods, `php::` bridge, `format`) | | WP01 | queued |
| WP08 | Collections (Laravel names, Rust semantics) | GIN-3069 | WP07 | queued |
| WP09 | Renderer core, compile, engine, loader, limits, errors | GIN-4506 | WP01, WP07 | done (engine core; Blade parity fixes WP09b); performance package next |
| WP10 | Components, slots, `@aware`, class components | GIN-4506 | WP09, WP04 | done |
| WP11 | Laravel adapter (Engine, helpers, routes, abilities, trust transport, hot reload) | GIN-2934 | WP09 | done (WP11a foundations, WP11b Engine wiring via GIN-4506) |
| WP12 | `check` | GIN-2936 | WP05, WP09 | done (checker; `blade:check` command wired in WP11b) |
| WP13 | Translations | GIN-3070 | WP09 | queued |
| WP14 | Extension points (directives, conditions, composers, precompilers, stringable) | GIN-3074 | WP09 | done (GIN-4506) |
| WP15 | Pagination views | GIN-3070 | WP11 | done (HTML matches Laravel in conformance) |
| WP16 | Mail Markdown components | GIN-3071 | WP11 | pipeline and engine wiring done; larger corpus left |
| WP17 | Speed, fuzzing, security | GIN-2935 | WP09 | queued |
| WP18 | README, guides, demo app, credits | GIN-2939 | all | queued |
| WP19 | Migration CLI, second stage (skeletons, diff mode) | GIN-2937 | WP06 | queued |
