# Performance and caching

Understand how oxblade caches compiled templates in memory, what `blade:cache` and `BladeEngine::warm` actually do, and how to configure per-render and shared limits.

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

The standalone harness in `benches/comparison/` compares `oxblade` against two other runtime template interpreters (`minijinja` 3.1.0, `rustblade` 0.5.0 runtime) and three compile-to-Rust template engines (`rustblade` 0.5.0 `view!`, `askama` 0.16.1, `sailfish` 0.11.9) across eight scenarios. Every scenario asserts equivalent HTML output across all engines before timing (Askama's default HTML escaper emits numeric entities such as `&#38;` rather than `&amp;`; those are normalized only in the pre-benchmark check).

Measured on 2026-12-08 on an AMD Ryzen 5 3600 (6 cores / 12 logical CPUs, Linux x86_64) with `rustc 1.100.0`. Warm render times are Criterion medians in microseconds (`new/estimates.json`).

| Scenario | oxblade (µs) | MiniJinja 3.1 (µs) | RustBlade runtime (µs) | RustBlade compiled (µs) | Askama 0.16 (µs) | Sailfish 0.11 (µs) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain text | 0.365 | 0.222 | 0.381 | 0.038 | 0.019 | 0.021 |
| Interpolation | 1.021 | 0.549 | 0.771 | 0.194 | 0.188 | 0.051 |
| Conditionals | 1.289 | 0.549 | 1.003 | 0.289 | 0.187 | 0.057 |
| 1,000-row loop | 290.574 | 318.390 | 293.573 | 78.553 | 69.545 | 24.070 |
| 1,000 includes | 819.629 | 473.180 | 627.248 | 84.001 | 62.427 | 23.719 |
| Layout | 2.154 | 1.213 | 2.120 | 0.367 | 0.119 | — |
| 1,000 components / macros | 923.080 | 898.462 | 1,501.923 | 126.978 | 66.811 | — |
| Rust struct to HTML, 1,000 rows | 520.789 | 419.924 | 608.867 | 84.979 | 70.788 | 24.161 |

Compile time and release binary size for a minimal single-engine binary rendering the 1,000-row loop (`cargo build --release -j 2 --offline`, `CARGO_INCREMENTAL=0`, `PCRE2_SYS_STATIC=1`):

| Engine | Clean build (`-j 2`) | 1-line template edit | Unstripped binary | Stripped binary |
| --- | ---: | ---: | ---: | ---: |
| `oxblade` (0.3.x default) | 92.51 s | 0.00 s | 16,284.1 KiB | 12,629.1 KiB |
| `minijinja` 3.1 | 16.14 s | 0.00 s | 2,347.8 KiB | 1,705.3 KiB |
| `rustblade_runtime` 0.5 | 9.57 s | 0.00 s | 1,381.3 KiB | 1,076.2 KiB |
| `rustblade_compiled` 0.5 | 10.50 s | 0.21 s | 515.3 KiB | 378.9 KiB |
| `askama` 0.16 | 6.93 s | 0.19 s | 443.6 KiB | 335.8 KiB |
| `sailfish` 0.11 | 5.93 s | 0.17 s | 450.1 KiB | 342.4 KiB |

**Reading the trade-offs:**

- **Runtime speed:** among the runtime interpreters, `oxblade` leads on the 1,000-row loop, matches MiniJinja within 1.03× on 1,000 components/macros (and runs 1.63× faster than RustBlade runtime), and includes per-render output/iteration/expansion budgets and Laravel Blade semantics on every render. Compile-to-Rust engines bypass dynamic maps and budgets to render 3.7×–12× faster on large loops, at the cost of recompiling Rust on template edits.
- **Compile time and binary size:** in 0.3.x, `oxblade` ships Markdown (`comrak`), static PCRE2 (`pcre2-sys`) and `regex`, timezone (`jiff`) and CLDR locale tables (`laravel-rust-format-core`), and the static checker (`oxblade::check`) in one default crate, resulting in a 12.3 MiB stripped binary and 92.5 s clean build at `-j 2`. Feature gating and crate splitting are planned for 0.4.0, and compile-to-Rust mode for 0.5.0.

See `design/PERFORMANCE.md` for full methodology, historical WP17a/WP20/WP20b profiles, and reproduction commands.

## Next steps

- Review the threat model behind limits and allowlists in [Template safety](template-safety.md).
- Diagnose `ErrorKind::Limit` failures in [Troubleshooting](troubleshooting.md).
