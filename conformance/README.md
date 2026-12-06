# Blade conformance

Laravel 13.39.0 is the byte oracle. The Composer lock pins the framework and its dependencies. Use PHP 8.4 with Intl and mbstring to regenerate the checked-in fixtures. Each case runs in a fresh Laravel CLI application with an array session, English locale, a UTC clock frozen at 2026-12-04 10:00:00, `precision=14`, and `serialize_precision=-1`.

## Add a case

Create `cases/<group>/<name>/` and add:

- `template.blade.php` and `template.blade.html` containing the equivalent PHP and Rust Blade templates. Use Rust expressions and explicit `php::` helpers where matching the PHP bytes calls for PHP semantics.
- `data.json` containing the input object. Use `{}` when there is no data.
- Optional view pairs under `views/`, using `.blade.php` and `.blade.html` for every view. Put anonymous components under `views/components/`.
- Optional `setup.json` for request or application state. The table below lists its keys.

Run the generator to write `expected.html`. Keep the emitted bytes, including any leading spaces, newline variants, or lack of a final newline.

For a documented difference in rendered bytes, capture oxblade's output in `expected.html` and add a case-local
`README.md` quoting the Laravel output and explaining the difference. Create `expected.laravel.html` to mark the
adjustment, then run the PHP generator to fill it. The generator writes and checks the Laravel snapshot without
touching `expected.html`. The Rust runner still compares its render with `expected.html`. If both outputs match,
use a normal case without `expected.laravel.html`. An `expected_render_error` with a case note also
counts as a documented adjustment, and its Laravel bytes are still checked against `expected.html`.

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
| `shared_section_views` | Render these named views before the entry template, concatenating their outputs. PHP keeps one factory alive as if inside a surrounding render. Rust attaches a section-sharing `RenderState` to each render. |
| `fragments`, `fragment_if` | Select an ordered list of fragment names, or pass JSON null to select every capture. An optional boolean defaults to true. |
| `prepend_locations` | Register case-relative directories with Laravel's `View::prependLocation`. Pair their views just like those in `views/`. |
| `double_encode` | Set false to disable double encoding of escaped echoes. |
| `vite` | Load the fixture manifest with `"manifest"`, or enable the fixed development URL with `"hot"`. |
| `register` | Use `"methods"` for the spec's example receivers. |
| `expected_error` | Require the named PHP exception class and an empty `expected.html`. |
| `expected_render_error` | Require this exact oxblade render error instead of comparing HTML. The PHP oracle still generates and checks its own successful output. Use only for a documented divergence and never with `expected_error`. |
| `expected_warnings` | Require the ordered list of PHP diagnostics as `{"level": 2, "message": "..."}` objects. |

The oracle registers `@money`, `@weekend`, the `@fixtureRow` include alias, a `fixture` anonymous component namespace pointing at `views/packages/`, the fixture `<x-alert>` class component, and the routes in `php/registrations.php`. The WP09 adapter can mirror these registrations.

With `"register": "extensions"`, the oracle also rewrites `{{ $ECHO_SOURCE }}` through `Blade::extend`
and the runner mirrors it with `EnvironmentBuilder::echo_source`. That case pairs the two only where
they agree: Blade's extension is textual and also sees `{{{ … }}}` and `@{{ … }}`.

## Regenerate and check

From the repository root:

```sh
composer install --working-dir=conformance/php --no-interaction
PHP_BIN=php8.4 conformance/generate.sh
PHP_BIN=php8.4 conformance/generate.sh --check
cargo run -p oxblade-conformance --features render -- --check
cargo run -p oxblade-conformance -- --list
```

Omit `PHP_BIN` if `php` already points to PHP 8.4. Pass `GROUP` or `GROUP/NAME` after the script name or after `--check` to narrow the run. The CI job fragment uses `--check` to compare committed expectations without rewriting them.

A PHP error prints the case ID and exception. The oracle records warnings on stderr before passing them to Laravel's usual error handler. Declaring an expected error requires PHP to throw that class. An undeclared warning, a missing declared warning, or an unexpected success fails the check. For an HTML mismatch, the script prints a unified diff. Use `od -An -tx1c` on both outputs when line endings, invisible characters, or trailing spaces are at issue.

The Rust runner validates case structure, JSON objects, source encoding, and the presence of all view pairs and expected files. With the `render` feature, `oxblade_conformance::check` compares exact bytes or expected error classes and reports the first differing byte of each render. The runner supplies a `Renderer` implementation using the public `Environment` API. Pass `--check GROUP` or `--check GROUP/NAME` to narrow a render run. Set `OXBLADE_CONFORMANCE_UNUSED_ECHO_SOURCE=1` to rerun with a no-op echo source transform and verify unchanged output.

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

## Generated numeric differential

`numeric-differential.py` generates 23,566 small templates from a fixed seed. It
compares pending markers against the pinned main migrator. Object-bearing
templates must match main byte-for-byte. The remaining clean migrations
must render and match PHP 8.4, and a render error is a mismatch.
Generated components explicitly initialize local arrays that the harness never
supplies. Fixtures for unproven caller writes separately pin the v0.3.3 render
error and converted source. The 87 numeric and flow families include PHP and
Blade early exits, numbered jumps across nested loops, switch fall-through,
`match` within loops, guarded directives, loop binding reuse, first assignments
on only some paths, indexed writes, aliased foreach bindings, nullable loop
locals, and for counters read after exhaustion or an early exit. The PHP side uses the
existing Laravel oracle with batches of isolated views. Fractional modulo
operands are explicitly cast where PHP would otherwise emit a deprecation.

The additional 1,294 write cases in `write_matrix.py` cross PHP-valid receiver,
write, and observation combinations. These cover positional, associative,
sparse, nested and copied arrays, object handles, strings, false, null and
missing values. Array observations check JSON shape, count, reverse, keys,
touched offsets, insertion order and strict key types. Destructuring cases
vary the pattern, loop placement, empty iterations and reassignment. The
seed varies inputs, including literal versus computed right-hand sides. The
matrix also checks object handles passed through array helpers and patterns,
and computed destructures from variables, lookups, match arms and fallbacks.
`--matrix-only` runs this part by itself.

The matrix runs the PHP oracle even for pending conversions and expects the
exact deprecation for false-to-array writes. It reports marker increases
separately because an older clean result is not proof of correct output.
The named plain round-5, round-6 and round-7 regression cases must convert
cleanly. The deep multibyte byte write stays pending. The 75 explicit
object-source probes exercise the same whole-template fallback as the
object-bearing cases elsewhere in the seed.


Build the pinned main and current CLI executables in separate Cargo target directories.
Build the `oxblade-conformance` corpus example with the `render` feature, then run:

```sh
python3 -B conformance/numeric-differential.py \
  --main target/main-baseline/debug/oxblade \
  --current target/debug/oxblade \
  --renderer target/debug/examples/corpus \
  --work-dir target
```

Override the seed with `--seed 0x89D` or `--seed 0xD170` to exercise different
orders of the same matrix.
Run `object-differential.py --main … --current … --work-dir target`
to compare compiled migration text, skeletons and diagnostics across all
conformance fixtures.

A successful run with the default seed, a v0.3.3 `--baseline` binary, and
`--write-regression crates/oxblade-cli/tests/fixtures/wp67-numeric-regressions.json`
refreshes the fixed 300-case subset. The normal CLI test suite checks the stored
PHP bytes, the per-file pending budgets, and the static checker without running PHP.

## Oxblade release differential

Run `cargo test --locked --manifest-path conformance/differential/Cargo.toml` to
compare the published v0.3.3 release with this checkout. The harness shares the
fixture adapter and checks conformance cases and the WP66 marker seeds without
registration and with registration under default, explicitly disabled, and enabled
requests. Fixtures that require newer shared sections or numeric helpers are
compared across marker modes on the current engine only. The enabled comparison
uses recorded output positions to remove generated marker comments, restore newly
consumed PHP closing-tag newlines, and reproduce stock view trimming. Successful
unregistered corpus cases with a release baseline also compare the minimum work
ceiling. The separate workspace keeps the registry copy out of the main
workspace's package selection. Both copies can share one Cargo target directory.
