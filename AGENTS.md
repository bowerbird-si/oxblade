# oxblade

Blade templates for [Laravel for Rust](https://github.com/laravel/rust-framework): all of Laravel's Blade,
with Blade's markup and directives, Laravel's helpers, and Rust's expressions. A community package, not
affiliated with Laravel.

This package follows the bowerbird-si [package standards](https://github.com/bowerbird-si/package-kit/blob/56437ad8a04597c528b4e889b280136941912660/STANDARDS.md)
at the kit commit pinned in `kit.toml`. Read the applicable skill in `.agents/skills/` before you start.

| Task | Skill |
| --- | --- |
| The spec, decisions and build order | `new-package` |
| User documentation | `package-docs` |
| The README, badges and claims | `readme` |
| Version bumps, changelog and deprecations | `versioning` |
| Releases | `release-package` |
| Review before a release | `review-port` |
| Kit upgrades | `adopt-kit` |
| Outside issues and pull requests | `triage-contributions` |
| Framework gaps | `upstream-contribution` |

Read these before any change:

- [`design/SPEC.md`](design/SPEC.md): the specification. It was written as the plan; it is the authority on
  behaviour. Where it says "M0 decides" or leaves a choice open, decide, write the decision into
  `design/DECISIONS.md` with the reason, and keep going.
- [`design/EXAMPLES.md`](design/EXAMPLES.md): 63 PHP Blade and oxblade pairs with the HTML both must render.
- [`design/ARCHITECTURE.md`](design/ARCHITECTURE.md): crates, modules, the contracts between them and who owns what.
- [`design/STATUS.md`](design/STATUS.md): the work packages and their state.

## Rules

- Run `scripts/kit ci` before opening a pull request.
- Before every push, run the [README preflight](CONTRIBUTING.md#run-the-checks) and commit any regenerated counts.
- Record design decisions in `design/decisions/` and index them in `design/DECISIONS.md`.
- Use `kit upgrade` to replace vendored skills.
- Keep the package free of telemetry. Limit network calls to those the package needs.
- Maintainer commits and pull requests omit AI attribution. The kit checks commits authored as
  Bowerbird SI and configures Claude Code through `.claude/settings.json`. Contributions are welcome
  regardless of how they were written.

## Principles

1. **Blade first.** Markup and directives behave as Laravel 13's Blade, bytes included: whitespace (rules
   W1 to W12 in the spec), escaping (`e()`), the attribute bag, slots, stacks, `@json`, `@js`.
2. **Laravel first** for helpers: `route`, `__`, `number_format`, `Str`, `Number`, collection method names.
   Formatting helpers come from `laravel-rust-format-core`, never reimplemented here.
3. **Rust first** for the expression language: conditions are `bool`, integer division on integers,
   `Display` for printing, strict `==`, no implicit conversions. PHP's oddities exist only as explicit
   `php::…` functions (from `laravel-rust-format-core`'s `php` module). Never add PHP semantics to the
   language itself.
4. **PHP is the oracle.** Behaviour that the spec says matches Blade is proven by conformance cases in
   `conformance/cases/`, rendered by a pinned Laravel 13 (`conformance/php/`). Never edit an
   `expected.html` by hand; regenerate it. A feature without conformance cases is not done.
5. **No PHP code ported from php-src** (PHP License). Laravel, Carbon and other MIT code may be ported with
   attribution in `CREDITS.md`.

## Code

- Rust edition 2024, MSRV 1.99. `unsafe` is forbidden.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and
  `cargo test --workspace` must pass before a pull request. Run Clippy and tests with `--all-features`
  too. Doc comments on every public item; doctests where they help.
- Rendering never panics: every failure is an `oxblade::Error` with a span (file, line, column) and the
  chain of views and components that led there.
- Keep modules inside their owner's paths (see `design/ARCHITECTURE.md`). To change a shared contract
  (`ast`, `value`, `error`, `span`, the `Loader` trait), say so in the pull request and update
  `design/ARCHITECTURE.md` in the same pull request.
- Tests: unit tests next to the code, integration tests in `crates/*/tests/`, conformance cases in
  `conformance/cases/`. Snapshot tests use `insta`.
- Builds run on rz (Ryzen). Wrap heavy commands in `nice -n 10` and use `-j 6` at most, since several
  agents build at once. Never run builds on the Raspberry Pi.

## Git and pull requests

- `main` only moves through pull requests. One work package per branch, named `wp/<id>-<slug>`.
- Commit as the repository's configured author (a GitHub no-reply address). No AI attribution lines in
  commits.
- Pull request body: Summary, Tests (commands run and results), and a `Linear: GIN-…` line naming the work
  package's own Linear issue (never an epic or parent issue).
- CI runs on GitHub-hosted runners (`.github/workflows/ci.yml`): fmt, clippy, tests, docs, and the
  conformance check. Actions are pinned by full SHA with a version comment. No repository secrets.

## Layout

| Path | What |
| --- | --- |
| `crates/oxblade` | The engine: lexer, parser, AST, values, evaluator, renderer, library, checker. No framework dependency |
| `crates/oxblade-macros` | `#[derive(Shape)]`, `#[derive(View)]`, `#[oxblade::helper]`, `#[oxblade::methods]`, `#[oxblade::component]` |
| `crates/oxblade-laravel` | The Laravel for Rust adapter: `Engine`, helpers, route aliases, abilities, pagination views, console commands |
| `crates/oxblade-cli` | The `oxblade` binary: `migrate`, `report` (PHP Blade to oxblade) |
| `crates/oxblade-mail` | Laravel's Markdown mail components |
| `conformance/` | PHP oracle (`php/`), cases (`cases/`), the Rust runner |
| `docs/` | User guides published on oss.bowerbird.si |
| `design/` | Spec, architecture, decisions, status and threat model |
| `kit.toml` | Package kit pin and settings |
