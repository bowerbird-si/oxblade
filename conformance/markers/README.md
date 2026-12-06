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
combined exclusion rate must not exceed 0.5%.

```sh
python3 -B conformance/markers/audit.py 1139 42000
python3 -B conformance/markers/precision.py target/wp66-native/trace-1139-42000-exclusions.jsonl
python3 -B conformance/markers/generate.py 1139 42000
OXBLADE_NATIVE_MARKER_BATCH=target/wp66-native/native-1139-42000.jsonl \
OXBLADE_NATIVE_MARKER_EXCLUSIONS=target/wp66-native/trace-1139-42000-exclusions.jsonl \
  cargo test --locked -p oxblade --lib native_round4_batch -- --ignored --nocapture
```

Repeat with seeds 2789 and 6197. No rate cap applies to generated templates.
Only a source-level token-sequence change excludes a row. A relocation across
literal text alone does not count. The trace uses Blade's actual replacement
cursor, includes escape status and the order relative to echoes, and retains
the guard or depth when Livewire lowers a loop exit directly to PHP. Literal
unknown statements can advance the cursor without adding a directive token.
The precision check compares the explicit precompiler invocation against
Livewire's registered precompiler hook.

The Rust and PHP generator inputs use equivalent syntax. In the repeated
comparison family only, the oracle replaces the single literal `$a<!$b`
spelling with its authored Rust spelling `a<!b` before comparing bytes.
Generated data and audit reports stay under `target/wp66-native`.
