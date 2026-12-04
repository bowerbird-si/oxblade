# WP17b robustness and output-correctness decisions

- **The fuzz crate is outside the workspace.** `fuzz/Cargo.toml` has its own empty `[workspace]` table and
  its own lockfile (seeded from the root one), so `cargo test --workspace` and CI never build it. Its
  `corpus/` and `target/` are ignored; `fuzz/artifacts/` is committed.
- **Fuzz with the pinned stable toolchain and `RUSTC_BOOTSTRAP=1`, not nightly.** `rust-toolchain.toml` pins
  1.100.0 (MSRV 1.99), and a nightly may be older than the engine's edition and let-chains. cargo-fuzz's
  sanitizer flags need the nightly switch, which `RUSTC_BOOTSTRAP=1` gives the pinned compiler. Command:
  `RUSTC_BOOTSTRAP=1 cargo fuzz run <target> --fuzz-dir fuzz -- -max_len=16384 -timeout=30 -rss_limit_mb=3072`.
  `cargo fuzz` rejects `-j`; set `CARGO_BUILD_JOBS=6` and `nice -n 10`.
- **The migration CLI is fuzzed by including its modules by path.** `oxblade-cli` is a binary crate with no
  library target and `pub(crate)` items, and adding a `lib.rs` is outside this work package. The `migrate_cli`
  target declares the same module names with `#[path]`, so the `crate::` references resolve. It leaves out
  `diff` and `merge`, which replay git history and write files; the translation path (`migration::migrate`)
  is what takes arbitrary source. The target also lexes and parses the migrated output, so a translation
  that emits something the engine can't read without panicking shows up too. If the CLI gains a library
  target, switch the target to it and delete the `#[path]` list.
- **Seeds come from `conformance/cases` through `fuzz/seed.py`**, which is rerunnable. Templates seed
  `lex_parse`; template, NUL byte and `data.json` seed `render`; each `data.json` seeds `json_js` and
  `escape`; expression text pulled out of echoes and directive arguments seeds `expressions`; every PHP
  Blade file seeds `migrate_cli`.
- **The `render` target takes `template NUL json`.** A form feed in the template starts another view;
  `include`, layout and component names resolve to one of those views by a hash of the name, so
  self-recursion is common and the depth limit gets exercised. Limits are small (depth 12, 64 KiB output,
  2,000 iterations, 2,000 elements), and the target asserts that a successful render never exceeds the
  output cap. It renders twice, with and without double encoding. libFuzzer's `-timeout` and
  `-rss_limit_mb` turn a hang or an unbounded allocation into a saved artifact.
- **`escape` is differential and decodes back.** The reference implementation is a four-line `match` in the
  target, written independently of `encode::e`. The target also checks that decoding gives the input,
  that `e_with_double_encode(e(x), false)` is stable, and that a rendered text, quoted attribute and
  single-quoted attribute equal `e(x)` byte for byte.
- **`json_js` compares numbers with a relative tolerance of 1e-14.** `serde_json`'s default float parser can
  be one unit in the last place off (`3333…3` with 53 digits parses to `…326e52`, the encoder prints the
  correctly rounded neighbour), so an exact comparison reports a bug in the test's parser. Everything else
  is exact: strings, keys, nesting, order-insensitive object equality, integer values.
- **The output tests are differential, then structural.** Render once with the placeholder `ZZZ`, then with
  each tricky value; the second output must equal the first with the placeholder replaced by an independent
  reference escape. That shows data changes nothing but its own text, whatever the markup around it, without
  restating each template's expected HTML. `@json` and `@js` are checked by decoding (a decoder for the
  JavaScript literal is in the test) plus "only one `</script` appears" and "no raw U+2028/U+2029".
- **Blade's whitespace handling is part of the expectation.** Slot content and attribute-bag values are
  `trim`med with PHP's character set (space, tab, LF, CR, NUL, VT), so contexts that pass through them use
  the trimmed reference; merging a value read back from the bag encodes twice, as Laravel's `merge` does.
  Neither is a bug, and the tests say so.
- **Directives need a non-word character before `@`.** `y@endsection` and `@endif@endif` aren't directives
  in Blade, and they aren't here. The nesting tests put a newline or space between them, otherwise they
  would test the parse-error path instead of the nesting.
- **Deep-nesting tests run on a 2 MiB thread and one case per test.** That is what a test thread gets and
  about what a server worker gets; a stack overflow aborts the whole test binary, so each case is separate
  and a known failure is `#[ignore]`d with the reason. Deep data is built by hand (`Value::Array(vec![v])`):
  `json!` serializes the nested value recursively and overflows the test's own stack.
- **A known bug keeps its test, ignored, with a failing assertion that describes the fix.** The five
  engine issues are in `design/threat-model.md` under "Known issues". Ignored tests that abort the process
  (allocation failure, stack overflow) are meant to be run one at a time under `ulimit -v`.
- **The adapter-level checks are not here.** `config()` denying keys outside the allow-list
  (`crates/oxblade-laravel/src/helpers.rs`) and the provenance transport belong in
  `crates/oxblade-laravel/tests/`, outside this package's paths; `wp11b_engine.rs` covers the allowed read
  only. The engine has no `env()`, `config()` or file helper at all, which `wp17_output_safety.rs` asserts.
- **`SECURITY.md` reports through GitHub's private vulnerability reporting.** No email address, per the
  rule for public pages, and none is invented, so the section names the mechanism rather than a contact.
