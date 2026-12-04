# WP20b render performance

## Needs from WP21

The baseline collection profile spends 25% of retained samples in selector
dispatch (17% in `data_get`), 20% in grouping, and 15% in stable sorting.
These stacks can overlap. WP21 implemented inline sort keys for one selector
and removed the temporary list for scalar grouping during the measurement
work. The remaining collection hot path still owns selector traversal,
group construction and fallible stable comparison. Those functions live
outside WP20b’s renderer and evaluator paths.

## Rendering changes

- Compilation identifies views consisting of text, comments, simple reads
  and strict Boolean branches. The root renderer can run those views
  against data layers and request facts directly. Repeated non-isolated
  includes with empty arguments use the same path once their program is
  known. View-event callbacks still take the general path.
- Repeated anonymous components with an empty caller body can use the
  compiled child shape when it declares all its inputs as props with no
  defaults and only prints declared props. The selected call uses unique
  bound attributes and the evaluator has no registered receiver methods.
  Values are evaluated in attribute order. Objects and collections still
  undergo normal attribute conversion, including its failure and callback
  behavior. Other calls use the general component lifecycle.
- Deferred layouts borrow the expressions from their active program, so
  evaluation still happens after rendering the child. A root with a single
  literal extends directive can also execute eligible sections directly.
  Its parent uses the general renderer when it requires full evaluation.
  Literal section, yield and layout names borrow the compiled text and keep
  the existing value-byte check.
- Evaluator dispatch passes the active output, collection expansion and
  data depth limits to built-in functions and methods, including mutating
  collection methods. Standalone evaluators use a data depth of 64.
  Captured evaluators carry the same depth as their source. This is the
  dispatch change required by WP21.

Rust-owned lists and maps use a separate 128-container safety ceiling.
The configured view and operation depth governs traversal. The separate
ceiling protects native Rust cloning and destruction, which can occur
before an operation runs. The engine inspects incoming owned layers by
reference before typed annotation or evaluator cloning. It dismantles
oversized trees iteratively and retains a marker in their input field.
Reading that field raises `Limit` with the message
`owned render data depth limit exceeded` and the reading expression's span.
Native expression results are checked before the evaluator can clone them
for the next operation. Borrowed JSON uses the operation-specific depth
limits.

The public `Value::List(Vec<_>)` and `Value::Map(ValueMap<_>)`
representations stay intact. The small-stack regression covers `flatten`,
`to_json`, `==`, `contains` and a direct echo using 100,000-level owned
input, and checks the exact JSON for a 100-level tree. The performance
table was measured before this additional safety ceiling.

The render APIs and the loader, AST and value contracts have the same shape.
No dependencies were added.

## Verification commands

The commands ran from the repository root on rz.

```sh
export CARGO_TARGET_DIR=target/wp20b PCRE2_SYS_STATIC=1
export CRITERION_HOME="$PWD/target/wp20b/criterion"

cargo fmt --all
cargo fmt --all -- --check
git diff --check
nice -n 10 cargo clippy --workspace --all-targets --all-features -j 6 -- -D warnings
nice -n 10 cargo clippy -p oxblade --all-features --lib --test wp20_performance --test wp17_limits -j 6 -- -D warnings
nice -n 10 cargo test --workspace --all-features -j 6
nice -n 10 cargo test -p oxblade --all-features -j 6 --test wp20_performance --test wp17_limits
nice -n 10 cargo run -p oxblade-conformance --features render -j 6 -- --check

pair='^(plain|interpolation|conditionals|loop|includes|layout|components|named_slots|collections|struct_to_html)/(warm|cold)/(oxblade|minijinja)$'
for repeat in 1 2 3; do
    uptime
    nice -n 10 cargo bench -p oxblade-benches --bench render --features profile -j 6 -- \
        "$pair" --warm-up-time 0.3 --measurement-time 0.6 --sample-size 20 --nresamples 10000 --noplot
done

# Copy the render executable reported by Cargo and reuse it across the final three runs.
mkdir -p target/wp20b/measure/delivery
nice -n 10 cargo bench -p oxblade-benches --bench render --features profile -j 6 --no-run --message-format=json \
    > target/wp20b/measure/delivery/build.json
bench=$(python3 -c 'import json,sys; print(next(o["executable"] for o in map(json.loads, sys.stdin) if o.get("target", {}).get("name") == "render" and o.get("executable")))' \
    < target/wp20b/measure/delivery/build.json)
cp "$bench" target/wp20b/measure/delivery/render-bench
bench=target/wp20b/measure/delivery/render-bench
for repeat in 1 2 3; do
    uptime
    nice -n 10 "$bench" --bench "$pair" --warm-up-time 0.3 --measurement-time 0.6 --sample-size 20 --nresamples 10000 --noplot
done
export CRITERION_HOME="$PWD/target/wp20b/profile-delivery"
uptime
nice -n 10 "$bench" --bench '^(conditionals|includes|layout|collections)/warm/oxblade$' --profile-time 3
```

The baseline profile additionally included interpolation, components and
named slots. The intermediate profiles used the four-case filter above.
Timing and final profile results are in [PERFORMANCE.md](../PERFORMANCE.md).

Intermediate warm/cold timing batches and profile starts used these
one-, five- and fifteen-minute loads from `uptime`.

| Run | Start | Loads |
| --- | --- | --- |
| First renderer batch 1 | 11:17:31 | 18.97, 24.28, 25.89 |
| First renderer batch 2 | 11:18:31 | 15.94, 22.29, 25.09 |
| First renderer batch 3 | 11:19:21 | 13.46, 20.76, 24.43 |
| Layout batch 1 | 11:21:04 | 9.01, 16.78, 22.58 |
| Layout batch 2 | 11:22:19 | 13.98, 16.76, 22.13 |
| Layout batch 3 | 11:23:42 | 28.93, 20.29, 22.89 |
| Baseline profile | 11:11:01 | 9.18, 10.36, 23.49 |
| Intermediate profile | 11:20:13 | 8.94, 18.39, 23.43 |
| Final profile | 11:29:56 | 27.72, 34.62, 30.05 |

## Verification results

Formatting and `git diff --check` passed. The conformance runner passed
all 955 cases after each completed renderer batch. The final paired
benchmark verified equal output from both engines for each fixture.

The all-feature workspace build linked both focused targets.
`wp20_performance` passed all 10 tests and `wp17_limits` passed all 37
when their executables were run directly.

The initial workspace Clippy run stopped while the concurrent translation
module still lacked the exports its integration test imports. A later
workspace test linked successfully and stopped at a translation fixture
whose expected whitespace had been updated during the build. The
orchestrator verified the final translation sources and fixtures together
in its separate worktree.
The first handoff’s focused Clippy attempt stopped while launching `rustc` for
`laravel-rust-format-core`. Cargo reported OS error 2 before the compiler
could execute. The duplicate Cargo test rerun was canceled once the
focused binaries had passed. The combined workspace gate is owned by the
orchestrator.

After the owned-depth change, the final shared-checkout commands were:

```sh
export CARGO_TARGET_DIR=target/wp20b PCRE2_SYS_STATIC=1
RUST_TEST_THREADS=1 nice -n 10 cargo test -p oxblade --all-features -j 6 --test wp20_performance --test wp17_limits --no-fail-fast
nice -n 10 cargo clippy -p oxblade --all-features --lib --tests -j 6 -- -D warnings
nice -n 10 cargo run -p oxblade-conformance --features render -j 6 -- --check
```

All 11 WP20 and 37 WP17 tests, package Clippy, and all 955 conformance cases
passed. The parallel limit-test run failed the lexer timing assertion
under load. Running the same focused suites serially passed that
assertion as well.
