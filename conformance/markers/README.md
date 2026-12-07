# WP66 native marker differential

This opt-in harness compares marker-enabled oxblade with views mounted by
Livewire 4.4.11 and Laravel 13.39.0 on PHP 8.4. The views run in an empty app
with trusted generator inputs. The corpus scan does not render or execute any
upstream template or install its application.

Point `OXBLADE_LIVEWIRE_AUTOLOAD` at a Composer autoloader containing the pinned
PHP versions. Use PHP and the same dependency versions as the native recordings
in [WP66](../../design/decisions/wp66-structural-instrumentation.md).

```sh
python3 -B conformance/markers/check-detector.py
scripts/corpus fetch
python3 -B conformance/markers/corpus-audit.py /path/to/oxwire
```

The corpus scan uses the pinned PHP sources and the PHP side of paired
conformance fixtures. It also checks the authored WP66 fixture strings and
Oxwire's tracked conformance views. It lowers unknown component tags as
anonymous components, without importing upstream bindings or code. The
combined directive-occurrence exclusion rate must not exceed 0.5%. The
separate capture-suppression count is reported per pinned project and per
project with Livewire in its package metadata or authored views. It is not
part of the token-sequence gate.

```sh
python3 -B conformance/markers/audit.py 1139 65000
python3 -B conformance/markers/precision.py target/wp66-native/trace-1139-65000-exclusions.jsonl
python3 -B conformance/markers/generate.py 1139 65000
OXBLADE_NATIVE_MARKER_BATCH="$PWD"/target/wp66-native/native-1139-65000.jsonl \
OXBLADE_NATIVE_MARKER_EXCLUSIONS="$PWD"/target/wp66-native/trace-1139-65000-exclusions.jsonl \
  cargo test --locked -p oxblade --lib native_marker_batch -- --ignored --nocapture
```

Repeat with 65,000 rows for seed 2789 and 75,000 rows for seed 6197.
No rate cap applies to generated templates.
The token-sequence detector compares actual compiled directive occurrences
and their prepared-source spans before and after the pinned precompiler. The
trace follows Blade's actual replacement cursor, records escape status and
order relative to echoes, and preserves the guard or depth of directly lowered
loop exits. For every generated row, compare native flag-off bytes with
flag-on bytes after stripping only the native precompiler's recorded writes
and restoring any new marker-boundary newline consumption. The strip runs at
each view's output boundary, reapplying Laravel's normal leading trim. Authored
marker-shaped comments are left alone. A strip difference without an exclusion fails the run. The Rust test checks
the oxblade strip invariant before applying any differential exclusion.
A native precompiler error (such as PCRE rejecting a 32 KiB literal argument)
is counted separately and excluded from native parity, the edit-ledger
comparison, and the native strip cross-check. The mounted and tracing
oracles must agree on which rows fail in the precompiler. Oxblade still
runs its own strip invariant on those rows.
The Rust planner and the PHP trace record the same edit ledger, in application
order. Each record includes the authored match and splice, the ranges immediately
before and after the edit, the replacement bytes, and whether the edit ends with
a PHP close tag. The site batch compares the entire ledger against edits observed
from Livewire. The native strip identifies each surviving write from that ledger
and checks PHP tokens at the recorded boundaries. It does not treat every
recognized Blade directive as ending with a close tag.

The full native marker comparison requires exact markers-off bytes to match
between engines. Report baseline mismatches by family separately from
token and capture exclusions. Known stock lexer differences remain tracked
in [#119](https://github.com/bowerbird-si/oxblade/issues/119). Literal
unknown statements can advance the cursor without adding a directive token.
The precision check compares the explicit precompiler invocation against
Livewire's registered precompiler hook.

Run the exhaustive directive-name family separately to make sure random
sampling cannot miss a spelling. The batch also checks marker rewrite
coordinates before either renderer executes the view.

```sh
python3 -B conformance/markers/audit.py names
python3 -B conformance/markers/generate.py names
OXBLADE_NATIVE_MARKER_SITES="$PWD"/target/wp66-native/trace-names-14832-sites.jsonl \
  cargo test --locked -p oxblade --lib native_precompiler_sites_batch -- --ignored --nocapture
OXBLADE_NATIVE_MARKER_BATCH="$PWD"/target/wp66-native/native-names-14832.jsonl \
OXBLADE_NATIVE_MARKER_EXCLUSIONS="$PWD"/target/wp66-native/trace-names-14832-exclusions.jsonl \
  cargo test --locked -p oxblade --lib native_marker_batch -- --ignored --nocapture
```

The Rust and PHP generator inputs use equivalent syntax. In the repeated
comparison family only, the oracle replaces the single literal `$a<!$b`
spelling with its authored Rust spelling `a<!b` before comparing bytes.
Generated data and audit reports stay under `target/wp66-native`.

The directive-argument site matrix takes its outer names from oxblade's
directive registry and its opener and closer names from the ported
precompiler. It tests original, uppercase, title-case and mixed-case names,
with and without an escape, both inside arguments and directly after the
statement. It covers lexical forms even when the runtimes cannot execute
them: for example, an unpaired closer, a statement before the first
`@case`, or a Rust-only directive.

The executable matrix supplies paired arguments and the necessary branch
or block contexts. Both engines render those pairs, with and without
markers, and compare the entire response after removing Livewire's generated
root attributes. This preserves significant trailing bytes, including
Blade's layout footer newline. The native precompiler is also checked at
the source coordinates of every executable example. Capture bodies are not
replayed into the test output. Preserving marker sites through a capture is
a separate work package.

```sh
python3 -B conformance/markers/audit.py argument-sites
python3 -B conformance/markers/audit.py arguments
python3 -B conformance/markers/generate.py arguments
```

Use the reported counts in the filenames and run `native_precompiler_sites_batch`
against both `trace-argument-sites-*-sites.jsonl` and
`trace-arguments-*-sites.jsonl`. Run `native_marker_batch` against
`native-arguments-*.jsonl` and `trace-arguments-*-exclusions.jsonl`.

To verify overlaps, run `audit.py overlaps` and `generate.py overlaps`, then
run the same two Rust batch tests against the resulting site and render files.
The five families cover unknown calls, arrays, quoted parentheses and brackets,
more than one overlap, and LF, CRLF and CR boundaries. Cases whose token sequence
changes remain visible in the trace and precision checks.

Run `audit.py protected-arguments` and `generate.py protected-arguments`
for directive-like names followed by parentheses across a verbatim block,
Blade comment, PHP block (Rust `@code` equivalent), or raw echo. Check the
site and render batches as above. Blade deletes comments, gives verbatim and
PHP blocks raw placeholders, and leaves raw echo delimiters visible to the
precompiler. The four families check those distinct boundaries, including
adjacent and spaced parentheses, attributes, and CRLF.

Run `audit.py comment-in-token` and `generate.py comment-in-token` to check
comments attached to recognized directives and raw echoes. The comments sit
between a directive name and its arguments, inside the arguments, and inside a
quoted argument. The same batch covers comments in protected PHP blocks and
their Rust `@code` equivalents. Compare the projected sites and the full renders
with the same Rust batch tests.

`audit.py` records the authored PHP source, the exact bytes at entry to the
registered native morph hook, and the edit ledger on every generated row.
`generate.py` also captures the hook input in the mounted app and checks that
it agrees with the standalone trace. Run `native_precompiler_sites_batch`
against every resulting sites file, including the three seeds. The batch
checks input bytes independently of marker edits and still checks the input
on a native precompiler error. The corpus audit writes
`trace-corpus-7003-sites.jsonl` for the same input assertion. Corpus components
are resolved as anonymous, with no application-specific callbacks or classes.

Run `audit.py protected-in-token` and `generate.py protected-in-token` for
protected syntax inside directives and comments. Run
`audit.py protected-in-token-sites` for the additional lexical probes that
cannot render in both engines, including literal PHP tags that split a Blade
directive argument ([#119](https://github.com/bowerbird-si/oxblade/issues/119)).

Run `audit.py component-tags` and `generate.py component-tags` for component-call
boundaries with anonymous and class-based targets. The mounted class fixture
uses a real Blade constructor. Rust gets the same parameter names from its
component registration. The separate `audit.py component-tag-sites` batch
checks input and edits even for non-portable forms, including inline PHP,
quoted PHP close tags, Unicode echo trimming, short and escaped bindings,
event attributes, and slot-name combinations. Slot markers inside a forwarded
component capture are still suppressed under design A, so the lexical batch
checks their input without requiring replay of the captured write.


The component batch also checks anonymous namespace directories containing
directive spellings, package index views, and both prefixed and unprefixed
anonymous paths. The trace and mounted oracle use the actual registered
Blade view names. The named `php-halt-compiler-inline-html` deviation
is checked against both projected spellings and the native edit ledger,
but is not part of input-byte equality.

## Smart keys

Regenerate the focused native recording and the seeded batch with the same
Composer install. The batch independently checks the bytes entering Livewire's
registered key precompiler, its composed keys, and equivalent rendered HTML.
It also renders each Rust view with both switches off, then with keys off
and markers stripped using the recorded edits. Both must match the unregistered
view.

```sh
php8.4 conformance/wp66/record-keys.php /path/to/app /path/to/vendor
python3 -B conformance/wp66/generate-keys.py 66 105000 |
  php8.4 conformance/wp66/record-keys.php /path/to/app /path/to/vendor --batch \
  > target/wp66-native/keys-66-105000.jsonl
OXBLADE_NATIVE_KEY_BATCH="$PWD"/target/wp66-native/keys-66-105000.jsonl \
  cargo test --locked -p oxblade --lib native_key_batch -- --ignored --nocapture
```

Repeat with `generate-keys.py 92 512 --quoted` and a separate output file
to check nested spellings, the discovery lookbehind, and ordered replacement
of overlapping quoted assignments. `reminted_regions_match_root_loop_boundaries_and_key_frames`
compares independently re-minted region responses with the same bodies rendered
as full responses, including relocated loop tails and the post-loop mount.

## Typed splices

`typed-splices.json` records a Livewire mount with separately mounted children,
a selected island update with a fresh child key, and a single-file PHP
closing-tag boundary for the split-template splice. The Laravel integration
test compares those exact bytes after the oracle removes only Livewire's
transport attributes and island envelopes. Regenerate with the pinned setup:

```sh
php8.4 conformance/markers/typed-splices.php > conformance/markers/typed-splices.json
```
