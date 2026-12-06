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

Override defaults through `Options`:

```rust
use oxblade::engine::{Environment, Limits, Options};
use oxblade::loader::MemoryLoader;

let options = Options {
    limits: Limits {
        depth: 32,
        output: 2 * 1024 * 1024,
        iterations: 20_000,
        expansion: 20_000,
    },
    ..Options::default()
};

let env = Environment::builder(MemoryLoader::new())
    .options(options)
    .build();
```

In Laravel for Rust, pass the same `Options` to `BladeEngine::new().options(options)`.

### Opt-in evaluation work limit

In the 0.3.x line, expression evaluation work is unlimited by default (`DEFAULT_WORK_LIMIT == usize::MAX`). When templates process untrusted or semi-trusted user data, opt into an evaluation ceiling with `RECOMMENDED_WORK_LIMIT` (`1 << 30`):

```rust
use oxblade::engine::{Environment, RECOMMENDED_WORK_LIMIT};
use oxblade::loader::MemoryLoader;

let env = Environment::builder(MemoryLoader::new())
    .work_limit(RECOMMENDED_WORK_LIMIT)
    .build();
```

In Laravel, call `BladeEngine::new().extend(|b| b.work_limit(RECOMMENDED_WORK_LIMIT))`.

### Shared allowances across multiple renders

When one HTTP response performs multiple synchronous renders (for example, discovery renders plus nested callbacks or replays), create one `SharedBudget` with `engine.shared_budget()` or `SharedBudget::new(limits)` (optionally capped with `.with_work_limit(RECOMMENDED_WORK_LIMIT)`) and derive per-render handles with `RenderBudget::from_shared(&shared)`. Output, iterations, expansion and work debit atomically from the shared pool while `depth` still applies independently to each synchronous call chain. See [Extending oxblade](extending.md#share-the-discovery-allowance) for the full middleware pattern.

## Next steps

- Review the threat model behind limits and allowlists in [Template safety](template-safety.md).
- Diagnose `ErrorKind::Limit` failures in [Troubleshooting](troubleshooting.md).
