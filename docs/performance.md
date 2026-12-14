# Performance and caching

How oxblade caches compiled programs in memory, what `blade:cache` and `BladeEngine::warm` do, and how to tune limits.

Oxblade parses each Blade template into a `Program` (the parsed template tree with its compile-time decisions applied) and keeps the last `Program` for each view name in memory. Understanding where each cache lives avoids surprises between debug mode, production servers and one-shot CLI runs.

## Core compilation cache (`oxblade`)

An `Environment` holds one cached `Program` per view name. The compile configuration is fixed when the environment is built, so it is not part of the lookup.

- **Hit condition:** a render reuses the cached `Program` without re-lexing or re-parsing when the view name, the exact source bytes and the source's file ID within that render all match.
- **Recompilation:** a miss compiles again and replaces the entry. Besides edited sources, this happens when the same view gets a different file ID in another render (for example, when it is loaded after a different set of includes), when two renders miss the same view at the same time (each compiles independently), and on every render once a `prepare_source` or `precompiler` hook is registered without a `Registration` (the `_with_registration` variants keep the cache).
- **Filesystem loader:** `FilesystemLoader` reads `.blade.html` files directly from disk on each `load` call. It has no mtime cache and writes no compiled files to disk.
- **Validating ahead of time:** `env.compile_views(names)` compiles each named view and returns every load or compile error, but it does **not** populate the render cache.

To amortize compilation in a standalone binary or web server, construct one `Environment` at startup, wrap it in `Arc` (or application state) and reuse it across requests.

## Laravel adapter caching (`oxblade-laravel`)

`BladeEngine` maintains an in-memory cache keyed to each live `ViewFinder` identity:

- **Production (`app.debug = false`):** resolved view source bytes are retained in memory so repeated requests avoid hitting the filesystem on every render. Cached `Program` hits still require the exact bytes and file ID described above.
- **Debug (`app.debug = true`):** source lookup bypasses the source byte cache and reads from disk on every request so edits take effect immediately.
- **Selected regions (since 0.3.4):** `render_region_with_request` reopens current sources rather than serving stale cached bytes.
- **Translations:** JSON translation dictionaries under `lang/` are cached per directory and locale configuration.

### Warming the cache with `BladeEngine::warm` and `blade:cache`

`BladeEngine::warm(&app)` (and the `blade:cache` console command) walks discovered views, linked `#[derive(oxblade::View)]` templates and `catalogue_view(...)` entries and compiles them into that process's live in-memory cache.

```rust
let compiled_count = engine.warm(&app).await?;
```

> **In-memory only:** neither `BladeEngine::warm` nor `blade:cache` writes a compiled artifact to disk. Running `cargo run -- blade:cache` in a separate CLI process verifies that every view compiles, but it cannot warm an already running web server process. Call `engine.warm(&app)` during server startup if you want cold-start compilation moved off the first HTTP request.

## Per-render resource limits

Every render runs under an `oxblade::engine::Limits` budget to bound memory and CPU use even on deeply nested includes or large collections.

| Field | Default | What it bounds |
| --- | --- | --- |
| `depth` | `64` | Maximum nested view/component renders (including the entry view) and built-in traversal depth |
| `output` | `8 MiB` (`8 * 1024 * 1024`) | Maximum HTML bytes written, including intermediate captures (sections, slots, stacks) |
| `iterations` | `100_000` | Total loop iterations across `@for`, `@foreach`, `@forelse` and `@while` |
| `expansion` | `100_000` | Maximum items produced by expanded collections, stack captures and explicit `@once` keys |
| `work` | `1_073_741_824` (`DEFAULT_WORK_LIMIT`) | Maximum evaluation work units across expressions, dispatch, scans, comparisons and constructions |

Override defaults through `Options`:

```rust
use oxblade::engine::{Environment, Limits, Options};
use oxblade::loader::MemoryLoader;

let options = Options::default().with_limits(
    Limits::default()
        .with_depth(32)
        .with_output(2 * 1024 * 1024)
        .with_iterations(20_000)
        .with_expansion(20_000),
);

let env = Environment::builder(MemoryLoader::new())
    .options(options)
    .build();
```

In Laravel for Rust, pass the same `Options` to `BladeEngine::new().options(options)`.

### Evaluation work limit

Expression evaluation work is bounded by default (`Limits::work == DEFAULT_WORK_LIMIT`, `1 << 30`). Narrow or customize the ceiling with `Limits::with_work` or `EnvironmentBuilder::work_limit` (or pass `UNLIMITED_WORK_LIMIT` for trusted offline jobs):

```rust
use oxblade::engine::{Environment, DEFAULT_WORK_LIMIT};
use oxblade::loader::MemoryLoader;

let env = Environment::builder(MemoryLoader::new())
    .work_limit(DEFAULT_WORK_LIMIT / 4)
    .build();
```

In Laravel, call `BladeEngine::new().extend(|b| b.work_limit(DEFAULT_WORK_LIMIT / 4))`.

### Shared allowances across multiple renders

When one HTTP response performs multiple synchronous renders (for example, discovery renders plus nested callbacks or replays), create one `SharedBudget` with `engine.shared_budget()` or `SharedBudget::new(limits)` (optionally narrowed with `.with_work_limit(units)`) and derive per-render handles with `RenderBudget::from_shared(&shared)`. Output, iterations, expansion and work debit atomically from the shared pool while `depth` still applies independently to each synchronous call chain. Call `budget.remaining_work()` on a `RenderBudget` to inspect the remaining evaluation work allowance (returns `UNLIMITED_WORK_LIMIT` when work is unrestricted). See [Extending oxblade](extending.md#share-the-discovery-allowance) for the full middleware pattern.

## Engine comparison benchmarks

The standalone harness in `benches/comparison/` compares `oxblade` (runtime JSON, runtime zero-copy `TemplateData`, and ahead-of-time `oxblade::aot`) against two other runtime template interpreters (`minijinja` 3.1.0, `rustblade` 0.5.0 runtime) and three other compile-to-Rust template engines (`rustblade` 0.5.0 `view!`, `askama` 0.16.1, `sailfish` 0.11.9) across eight scenarios. Every scenario asserts equivalent HTML output across all engines before timing (Askama's default HTML escaper emits numeric entities such as `&#38;` rather than `&amp;`; those are normalized only in the pre-benchmark check).

Measured on 2026-12-14 on an AMD Ryzen 5 3600 (6 cores / 12 logical CPUs, Linux x86_64) with `rustc 1.100.0` against `oxblade 0.6.6` (identical runtime code to `0.6.5`). Warm render times are Criterion medians in microseconds (`new/estimates.json`).

| Scenario | oxblade runtime (µs) | oxblade compiled (µs) | MiniJinja 3.1 (µs) | RustBlade runtime (µs) | RustBlade compiled (µs) | Askama 0.16 (µs) | Sailfish 0.11 (µs) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain text | 0.393 | 0.022 | 0.219 | 0.389 | 0.039 | 0.023 | 0.021 |
| Interpolation | 1.104 | 0.137 | 0.563 | 0.770 | 0.208 | 0.153 | 0.055 |
| Conditionals | 1.403 | 0.273 | 0.567 | 1.079 | 0.282 | 0.154 | 0.058 |
| 1,000-row loop | 316.819 | 90.720 | 302.611 | 297.220 | 82.574 | 59.472 | 24.560 |
| 1,000 includes | 886.535 | 93.495 | 492.023 | 635.145 | 82.862 | 54.984 | 24.005 |
| Layout | 2.325 | 0.474 | 1.220 | 2.126 | 0.383 | 0.106 | — |
| 1,000 components / macros | 965.984 | 96.374 | 870.045 | 1,605.520 | 137.427 | 56.233 | — |
| Rust struct to HTML, 1,000 rows | 540.493 (246.320 native) | 106.283 | 465.645 | 771.751 | 101.442 | 68.510 | 26.639 |

Compile time and release binary size measured on 2026-12-08 for a minimal single-engine binary rendering the 1,000-row loop (`cargo build --release -j 2 --offline`, `CARGO_INCREMENTAL=0`, `PCRE2_SYS_STATIC=1`):

| Engine | Clean build (`-j 2`) | 1-line template edit | Unstripped binary | Stripped binary |
| --- | ---: | ---: | ---: | ---: |
| `oxblade` (default features) | 86.76 s | 0.00 s | 16,651.3 KiB | 12,899.6 KiB |
| `oxblade_minimal` (`default-features = false`) | 32.13 s | 0.00 s | 4,627.9 KiB | 3,630.8 KiB |
| `oxblade_minimal_derive` (`default-features = false, features = ["derive"]`) | 35.54 s | 0.00 s | 4,642.7 KiB | 3,630.7 KiB |
| `oxblade_compiled` (`oxblade::aot`, `default-features = false`) | 38.00 s | 0.28 s | 448.8 KiB | 339.6 KiB |
| `minijinja` 3.1 | 14.49 s | 0.00 s | 2,347.8 KiB | 1,705.3 KiB |
| `rustblade_runtime` 0.5 | 9.86 s | 0.00 s | 1,381.3 KiB | 1,076.2 KiB |
| `rustblade_compiled` 0.5 | 10.39 s | 0.19 s | 515.3 KiB | 378.9 KiB |
| `askama` 0.16 | 7.64 s | 0.20 s | 443.6 KiB | 335.8 KiB |
| `sailfish` 0.11 | 5.95 s | 0.18 s | 450.1 KiB | 342.4 KiB |

**Reading the trade-offs:**

- **Runtime speed:** among the runtime interpreters, `oxblade` tracks within 1.07× of RustBlade runtime on the 1,000-row loop (316.8 µs vs 297.2 µs), stays within 1.11× of MiniJinja on 1,000 components/macros (966.0 µs vs 870.0 µs, and 1.66× faster than RustBlade runtime), and runs 1.89× faster than MiniJinja on struct-to-HTML when using `#[derive(TemplateData)]` + `Environment::render_data` (246.3 µs vs 465.6 µs). Ahead-of-time `oxblade::aot` compiles static templates to direct Rust code with active `AotBudget` limits and compile-time `AotRaw` trust enforcement, running 3.5×–17.9× faster than runtime `oxblade` (22 ns plain text, 137 ns interpolation, 474 ns layout, 90.7 µs 1,000-row loop, 96.4 µs 1,000 components).
- **Compile time and binary size:** disabling the five default opt-out features (`markdown`, `format`, `check`, `derive`, `structural`) cuts the runtime binary by 72% (12.6 MiB → 3.55 MiB) and clean build time by 63% (86.8 s → 32.1 s). Using `oxblade::aot` with `default-features = false` lets the linker dead-strip the runtime interpreter altogether, yielding a **339.6 KiB** stripped binary with **0.28 s** incremental template-edit rebuilds. See [Compile-to-Rust mode](compile-to-rust.md).

See `design/PERFORMANCE.md` for full methodology, historical WP17a/WP20/WP20b profiles, and reproduction commands.

## Next steps

- Review the threat model behind limits and allowlists in [Template safety](template-safety.md).
- Diagnose `ErrorKind::Limit` failures in [Troubleshooting](troubleshooting.md).
