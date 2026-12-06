# Blade conformance

Laravel 13.39.0 is the byte oracle. The Composer lock pins the framework and its dependencies. Use PHP 8.4 with Intl and mbstring to regenerate the checked-in fixtures. Each case runs in a fresh Laravel CLI application with an array session, English locale, a UTC clock frozen at 2026-12-04 10:00:00, `precision=14`, and `serialize_precision=-1`.

## Add a case

Create `cases/<group>/<name>/` and add:

- `template.blade.php` and `template.blade.html` containing the equivalent PHP and Rust Blade templates. Use Rust expressions and explicit `php::` helpers where matching the PHP bytes calls for PHP semantics.
- `data.json` containing the input object. Use `{}` when there is no data.
- Optional view pairs under `views/`, using `.blade.php` and `.blade.html` for every view. Put anonymous components under `views/components/`.
- Optional `setup.json` for request or application state. The table below lists its keys.

Run the generator to write `expected.html`. Keep the emitted bytes, including any leading spaces, newline variants, or lack of a final newline.

### Data

Plain JSON arrays are lists and plain JSON objects represent associative arrays. Tagged values can nest.

| Value | JSON |
| --- | --- |
| Laravel collection | `{"$collection": [1, 2]}` |
| Trusted HTML | `{"$html": "<em>ready</em>"}` |
| PHP object, including an empty JSON object | `{"$object": {"name": "Ana"}}` |
| Error bags | `{"$errors": {"default": {"email": ["Invalid address"]}}}` |
| Carbon date | `{"$date": "2026-12-03T14:30:00+01:00[Europe/Amsterdam]"}` |
| IEEE-754 float | `{"t": "float", "v": "-0", "bits": "8000000000000000"}` |
| Signed integer given as text | `{"t": "int", "v": "9223372036854775807"}` |
| Ordered PHP array with integer or string keys | `{"t": "map", "v": [[7, "seven"], ["name", "Ana"]]}` |
| Length-aware paginator | `{"$paginator": {"items": ["Ana"], "total": 1, "per_page": 15, "current_page": 1}}` |

Use `v` for a float's text representation, including `NAN`, `INF`, `-INF`, and `-0`. When given, `bits` takes precedence. The oracle also accepts `{"t": "date", "v": "..."}`. The float, integer, ordered map and date forms follow the [laravel-rust-format fixture conventions](https://github.com/bowerbird-si/laravel-rust-format/blob/main/docs/parity.md).

### Setup

| Key | Effect |
| --- | --- |
| `session`, `old_input` | Load session keys and flash form values. Set `session._token` explicitly when testing `@csrf`. |
| `user`, `abilities` | Set the web guard's user and define named gate results as booleans. |
| `environment`, `context`, `url` | Set the Laravel environment, context keys, and request URL. Defaults are `production` and `https://example.test/places`. |
| `fragment`, `fragment_if` | Request a fragment by name, optionally gated by a boolean defaulting to true. |
| `fragments`, `fragment_if` | Select an ordered list of fragment names, or pass JSON null to select every capture. An optional boolean defaults to true. |
| `double_encode` | Set false to disable double encoding of escaped echoes. |
| `vite` | Load the fixture manifest with `"manifest"`, or enable the fixed development URL with `"hot"`. |
| `register` | Use `"methods"` for the spec's example receivers. |
| `expected_error` | Require the named PHP exception class and an empty `expected.html`. |
| `expected_render_error` | Require this exact oxblade render error instead of comparing HTML. The PHP oracle still generates and checks its own successful output. Use only for a documented divergence and never with `expected_error`. |
| `expected_warnings` | Require the ordered list of PHP diagnostics as `{"level": 2, "message": "..."}` objects. |

The oracle registers `@money`, `@weekend`, the `@fixtureRow` include alias, a `fixture` anonymous component namespace pointing at `views/packages/`, the fixture `<x-alert>` class component, and the routes in `php/registrations.php`. The WP09 adapter can mirror these registrations.

## Regenerate and check

From the repository root:

```sh
composer install --working-dir=conformance/php --no-interaction
PHP_BIN=php8.4 conformance/generate.sh
PHP_BIN=php8.4 conformance/generate.sh --check
cargo run -p oxblade-conformance --features render -- --check
cargo run -p oxblade-conformance -- --list
```

Omit `PHP_BIN` if `php` already points to PHP 8.4. Pass `GROUP/NAME` after the script name or after `--check` to run a single case. The CI job fragment uses `--check` to compare committed expectations without rewriting them.

A PHP error prints the case ID and exception. The oracle records warnings on stderr before passing them to Laravel's usual error handler. Declaring an expected error requires PHP to throw that class. An undeclared warning, a missing declared warning, or an unexpected success fails the check. For an HTML mismatch, the script prints a unified diff. Use `od -An -tx1c` on both outputs when line endings, invisible characters, or trailing spaces are at issue.

The Rust runner validates case structure, JSON objects, source encoding, and the presence of all view pairs and expected files. With the `render` feature, `oxblade_conformance::check` compares exact bytes or expected error classes and reports the first differing byte of each render. The runner supplies a `Renderer` implementation using the public `Environment` API. Pass `--check GROUP` or `--check GROUP/NAME` to narrow a render run.

## Fixture scope

The example fixtures come from `design/EXAMPLES.md`, the examples and syntax sections of `design/SPEC.md`, and focused tests derived from Laravel's compiler. The debug example's active `@dd` exits the PHP process and uses runtime-specific output. The corpus covers both debug directives in an inactive branch. The documentation's migration-only database query has no render pair.

### Compiler cases

`compiler-whitespace` exercises the Laravel compiler's directive families in paired
templates. Case names identify the directive and the byte pattern, including CR,
CRLF, tabs, no-break spaces, padding before CRLF, multiple newlines, and EOF.
The mixed-case cases cover built-in compiler methods. Custom directives and raw
block sentinels have separate lexical rules. Keep the fixture files in their
original byte form when editing them.

`compiler` covers interactions such as multi-level inheritance, stack order across
included views, keyed and nested loops, explicit include data, once keys shared
across directives and views, and escaped syntax in text, HTML and JavaScript.
It also renders hostile strings through the escaped, trusted HTML, JSON and JS
paths. Only `$html` tagged fixture data is used for trusted Rust echoes.

Both groups were derived from the pinned Laravel 13 compiler and its view
factory. See [WP02b](../design/decisions/wp02b.md) for oracle decisions and remaining
render differences.

## Oxblade release differential

Run `cargo test --locked --manifest-path conformance/differential/Cargo.toml` to
compare the published v0.3.3 release with this checkout. The harness shares the
fixture adapter and checks every conformance case and the WP66 marker seeds
without registration and with registration under default, explicitly disabled,
and enabled requests. The enabled comparison removes only the fixture marker
comments and pins the exact spaces preserved when an initial comment prevents
Blade from trimming the start of a view. Successful unregistered corpus cases also compare the minimum work
ceiling. The separate workspace keeps the registry copy out of the main workspace's package
selection. Both copies can share one Cargo target directory.
