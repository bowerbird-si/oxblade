# Template performance

WP17a measured oxblade and MiniJinja 2.24.0 on 2026-12-04 on rz, an AMD
Ryzen 5 3600, with Rust 1.100.0. The comparison uses the version resolved by Laravel for Rust 0.2.0 and
the dependency features in its manifest. This is a comparison of the public
engine APIs with memory-backed templates. The whole-path case models the
framework's serialization boundary.

## What was measured

- Every pair must render identical HTML before measurement. Row fixtures contain
  HTML-sensitive text and run 1,000 loop iterations or calls. The collection
  case selects 750 of 1,000 rows, sorts by rank, groups into 10 groups, and
  renders the selected rows.
- **Warm** reuses an environment after a successful render. MiniJinja retains
  compiled templates between calls. In WP17a, oxblade compiled each distinct
  template once per render. WP20 adds an environment cache for plain sources.
- **Cold** uses a fresh environment per iteration. The timer includes loading
  sources from memory, compiling the entry template and its dependencies, and
  rendering. Environment construction and destruction are outside the timer.
- Prebuilt input data stays outside timing except in **Rust struct to HTML**,
  which measures Rust struct → JSON → engine input → rendered string. The
  MiniJinja path includes converting the JSON to MiniJinja's native value tree.
  Both paths use HTML escaping and include the normal output string allocation.

## WP17a baseline render medians

Times are in microseconds per render. The ratio is oxblade divided by
MiniJinja. Pass means the unrounded ratio is at most 1.30. The spec asks for
the struct-to-HTML path to be reported separately.

| Scenario | Warm oxblade (µs) | Warm MiniJinja (µs) | Warm ratio and gate | Cold oxblade (µs) | Cold MiniJinja (µs) | Cold ratio and gate |
| --- | ---: | ---: | --- | ---: | ---: | --- |
| Plain text | 1.924 | 0.357 | 5.39× fail | 1.961 | 1.398 | 1.40× fail |
| Interpolation | 3.613 | 0.686 | 5.27× fail | 3.706 | 3.145 | 1.18× pass |
| Conditionals | 8.737 | 0.748 | 11.69× fail | 9.365 | 6.052 | 1.55× fail |
| 1,000-row loop | 2,647.922 | 399.707 | 6.62× fail | 1,880.000 | 379.576 | 4.95× fail |
| 1,000 includes | 3,702.370 | 512.262 | 7.23× fail | 3,508.780 | 497.249 | 7.06× fail |
| Layout | 11.003 | 1.418 | 7.76× fail | 11.370 | 8.684 | 1.31× fail |
| 1,000 components | 6,219.779 | 901.506 | 6.90× fail | 6,199.579 | 927.690 | 6.68× fail |
| 1,000 components with named slots | 6,257.796 | 2,445.757 | 2.56× fail | 6,533.111 | 2,562.310 | 2.55× fail |
| Collection pipeline, 1,000 input rows | 3,023.179 | 499.796 | 6.05× fail | 3,057.632 | 511.099 | 5.98× fail |
| Rust struct to HTML, 1,000 rows | 2,082.600 | 1,100.266 | 1.89× (report only) | 2,133.144 | 1,115.427 | 1.91× (report only) |

Cold interpolation was the only gate pass. Cold layout's 1.31× point
estimate is close to the cutoff. The individual 95% median intervals were
10.98–12.87 µs for oxblade and 8.41–8.84 µs for MiniJinja. Results are from
one run on a shared host.

## WP20 render medians

The benchmark fixtures, HTML comparisons, and timing boundaries are the same as
WP17a. Each row reports warm and cold medians in microseconds on rz. The current
run shared the host with other builds. MiniJinja also moved between the two runs,
so the gate uses the paired measurements from WP20.

| Scenario | Warm oxblade (µs) | Warm MiniJinja (µs) | Warm ratio | Cold oxblade (µs) | Cold MiniJinja (µs) | Cold ratio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain text | 0.272 | 0.573 | 0.47× **pass** | 2.647 | 2.258 | 1.17× |
| Interpolation | 2.116 | 1.398 | 1.51× fail | 5.385 | 3.601 | 1.50× |
| Conditionals | 2.889 | 1.068 | 2.71× fail | 13.761 | 6.144 | 2.24× |
| 1,000-row loop | 348.361 | 587.535 | 0.59× **pass** | 328.405 | 500.807 | 0.66× |
| 1,000 includes | 1,192.646 | 759.910 | 1.57× fail | 1,235.404 | 773.235 | 1.60× |
| Layout | 3.413 | 1.550 | 2.20× fail | 15.803 | 11.603 | 1.36× |
| 1,000 components | 4,406.808 | 1,535.319 | 2.87× fail | 4,615.930 | 3,229.296 | 1.43× |
| 1,000 components with named slots | 5,404.938 | 5,032.265 | 1.07× **pass** | 4,751.476 | 4,041.549 | 1.18× |
| Collection pipeline, 1,000 input rows | 1,693.524 | 817.589 | 2.07× fail | 1,521.382 | 1,183.206 | 1.29× |
| Rust struct to HTML, 1,000 rows | 1,048.963 | 1,764.053 | 0.59× (report only) | 1,003.093 | 1,898.506 | 0.53× |

Three of the nine warm render scenarios reach 1.30× in this run. The two
largest oxblade reductions were plain text (1.924 to 0.272 µs) and the
1,000-row loop (2,647.922 to 348.361 µs). The whole struct-to-HTML path
took 1,048.963 µs, including its JSON boundary. Cold runs still compile
and retain programs and have their own results above.

### What still costs time

The final profiling run sampled each warm oxblade case at 999 Hz for three
seconds. The cases below yielded 340 to 527 retained samples each.
Percentages are inclusive sampled CPU, so categories can overlap.

| Warm path above 1.30× | Remaining work seen in the profile |
| --- | --- |
| Interpolation and conditionals | Interpolation still sets up a view evaluator and reads open-ended data layers. Scoped branch evaluation accounted for 44% of conditional samples. Blade branches can introduce bindings, and composers and helpers must see the correct layer. |
| Includes | Include dispatch accounted for 72%, including execution of the child view. Reused programs and borrowed frames save copying, while each include still has its own view scope, whitespace and output budget. |
| Layout | Expression evaluation accounted for 14%, and section insertion for 8%. Layout dispatch keeps deferred evaluation and the section ordering and capture semantics. |
| Components | Attribute evaluation accounted for 27%, and component invocation for 62%. The next reduction needs a compiled representation that lowers component props and attribute bags while preserving dynamic tags, prop coercion, forwarded bags, awareness, capture, and lifecycle hooks. |
| Collection pipeline | Sort dispatch accounted for 33%, group/transform dispatch for 24%, and selector traversal for 18%. The next reduction is in the collection module's sort keys and selector traversal. The renderer work package leaves that module outside its edit scope. |

The render ratios therefore fall short of the all-scenarios gate. This pass
keeps dynamic data lookup, resource accounting, and Blade's byte-parity
oracle in place across the remaining paths.

## WP20b paired render measurements

The same fixtures and output byte comparisons ran on rz. Each of three
Criterion invocations measured oxblade immediately before MiniJinja for
each warm and cold pair, using a 0.3-second warmup, a 0.6-second measurement
target, 20 samples and 10,000 resamples. Each time cell is the median of
the three Criterion median point estimates, in microseconds. The ratio
cells use the median of the three within-run ratios. The warm gate is
1.30× using the unrounded ratio. Cold and struct-to-HTML measurements are
reported separately.

The baseline runs began at 11:08:02, 11:09:21 and 11:10:11. The respective
one-, five- and fifteen-minute loads from `uptime` were
`7.06, 10.67, 26.36`, `9.78, 10.71, 25.08` and `10.48, 10.69, 24.31`.
The baseline reached the warm gate in three scenarios. Warm ratios for
plain text, interpolation, conditionals, the loop, includes, layout,
components, named slots and collections were 0.52×, 2.02×, 2.75×, 0.72×,
1.49×, 2.02×, 2.97×, 1.11× and 1.78×.

The final runs reused one benchmark executable. They began at 11:27:20,
11:28:13 and 11:29:06, with loads `41.04, 38.74, 30.26`,
`35.48, 37.38, 30.27` and `34.28, 36.94, 30.51`.

| Scenario | Warm oxblade (µs) | Warm MiniJinja (µs) | Warm ratio and gate | Cold oxblade (µs) | Cold MiniJinja (µs) | Cold ratio |
| --- | ---: | ---: | --- | ---: | ---: | ---: |
| Plain text | 0.202 | 0.405 | 0.50× **pass** | 1.649 | 1.501 | 1.10× |
| Interpolation | 0.845 | 0.795 | 1.06× **pass** | 3.507 | 2.550 | 1.34× |
| Conditionals | 0.958 | 0.799 | 1.20× **pass** | 9.102 | 4.425 | 2.05× |
| 1,000-row loop | 268.618 | 371.167 | 0.73× **pass** | 265.031 | 401.267 | 0.66× |
| 1,000 includes | 655.615 | 555.567 | 1.13× **pass** | 642.547 | 516.718 | 1.27× |
| Layout | 1.650 | 1.414 | 1.17× **pass** | 9.089 | 7.411 | 1.23× |
| 1,000 components | 633.943 | 912.826 | 0.68× **pass** | 639.274 | 925.304 | 0.70× |
| 1,000 components with named slots | 2,957.488 | 2,447.444 | 1.21× **pass** | 3,034.254 | 2,633.015 | 1.12× |
| Collection pipeline, 1,000 input rows | 916.004 | 504.828 | 1.81× fail | 940.069 | 556.247 | 1.72× |
| Rust struct to HTML, 1,000 rows | 653.900 | 1,166.907 | 0.56× (report only) | 640.224 | 1,140.224 | 0.57× |

**8 of 9** warm scenarios reach the gate. These timings precede the
separate owned-data depth guard described in the [WP20b decisions](decisions/wp20b.md).

With the guard in place, three paired runs at 12:28 (load `27.83, 42.68, 51.41`, same Criterion options)
gave median warm times of 0.794 µs for interpolation against MiniJinja's 0.692 µs (1.15×), 237.4 µs for
the loop, 1.716 µs for layout and 873.3 µs for the collection pipeline against 517.6 µs (1.69×). The guard
walks the input once per render and adds no measurable time; the gate results are unchanged.

The baseline profile sampled each warm oxblade case at 999 Hz for three
seconds. Between 515 and 605 samples per case were retained across the
baseline and intermediate profiles. The shares below include callees and
can overlap.

| Path | Baseline samples | Change measured in WP20b |
| --- | --- | --- |
| Interpolation | Named view execution 46%, expression evaluation 16%, and echo 16%. | Run compiled read-only templates against input layers directly. |
| Conditionals | Scoped branches 46%, expression evaluation 22%, and lookup 16%. | Evaluate strict Boolean branches without allocating frames. |
| Includes | Include dispatch 75%, including the child, and expression evaluation 26%. | Reuse a known read-only child program when the include has no argument data. |
| Layout | Named view execution 72%, scoped work 25%, and section insertion 6%. | Borrow deferred expressions and assemble eligible static sections and yields without an evaluator. |
| Components | Component invocation 69%, attribute handling 22%, and lookup 12%. | Send bound values straight to the known child when it only prints declared props. |
| Collection pipeline | Selector dispatch 25%, grouping 20%, and stable sort 15%. | The collection implementation keeps a single sort key inline and avoids allocating a temporary list for scalar group keys. |

The collection pipeline needs about 28% less warm time to meet the gate
at the measured MiniJinja time. Its final profile retained 641 samples.
Selector dispatch accounted for 27%, including 17% in `data_get`. Grouping
accounted for 19%, stable sorting 14%, and echoing 9%. Further reductions
therefore depend on selector traversal, group construction and comparison
in the collection library. WP20b’s renderer changes preserve the
collection pipeline and its fallible comparisons.

## WP17a conformance compilation and memory

The measured `conformance/cases` contained 1,221 oxblade sources
(104,695 bytes), including nested layouts, partials and components. The
median for attempting the whole batch was **10.19 ms** (95% interval
10.14–10.26 ms) using the engine compiler with the fixture extensions.
The batch compiled 1,220 sources. The
[class-skips-slots fixture](../conformance/cases/components/class-skips-slots/template.blade.html)
returned `expected @endpush`. Every timed batch includes its compile attempt.

The 1,220 successful programs retained **4,458,748 bytes (4.25 MiB)**.
This counts requested allocations for the programs, their shared-pointer
headers and the retaining vector after releasing the compiler's diagnostic
source map. The fixture inputs were already loaded before tracking began.
Dropping the programs returned the measured allocation balance to zero.
The spec's compile and memory targets for 490 production views require
measurement with that corpus. A frozen copy of this corpus
returned the same retained byte count and a 10.83 ms median.

## WP20 conformance compilation and memory

The updated corpus contained 1,226 sources (105,149 bytes).
Compilation attempts took a median of **11.49 ms** (95% interval
11.40–12.16 ms). The 1,225 successful programs retained
**4,580,213 bytes (4.37 MiB)** and released all tracked bytes on drop.
The corpus includes a switch fixture that intentionally fails to compile
because non-ASCII whitespace appears before its first arm. The two corpus runs
used different source sets, so their deltas include the fixture changes.

## WP17a profiles

pprof sampled the same optimized render executable used for the timings.
Each scenario below yielded 1,041–1,614 retained CPU samples. Percentages
are inclusive shares of each scenario's retained samples, so they can
overlap. The profiler skips samples interrupted in libc and other blocked
system libraries. These shares do not measure allocator CPU time or
wall-clock savings directly.

| Path | Observed hotspot | Concrete change to measure |
| --- | --- | --- |
| Plain, conditionals, layout | Lexing, parsing and validation accounted for 67%, 72% and 67% of samples. | Keep immutable programs and their diagnostic source maps in the environment. Preserve the spec's generation and source checks in debug mode. |
| 1,000-row loop | Eager `loop_value` construction accounted for 39%. It builds a ten-key map on each iteration even when the template never reads `loop`. Name binding and lookup accounted for 16%, and echo formatting and escaping for 12%. | Represent loop metadata as a small typed value with lazy field lookup, use indexed slots for lexical locals, and escape borrowed strings directly into the charged output buffer. |
| 1,000 includes | `Evaluator::nested` accounted for 25% and loop metadata for 23%. The nested evaluator clones the parent scopes, including the loop map, on each include. | Borrow parent frames and add a local overlay for include arguments. Keep the existing isolation behavior for isolated includes. |
| 1,000 components and 1,000 named-slot components | Nested evaluator setup accounted for 17% and 18%, attribute handling for 20% and 10%, and generating component lookup candidates for 5% in both. | Construct isolated component scopes directly, normalize static prop names when compiling, and reuse resolved candidates within a render. Preserve separate buffers for slot content and its whitespace rules. |
| Collection pipeline | Predicate closure calls accounted for 21%, sorting for 11% and grouping for 8%. The closure clones its captured evaluator on each invocation, and the single-selector sort allocates a key vector for every selected row. | Borrow captured frames and give the predicate a small parameter frame. Store the single sort key inline and keep the existing stable ordering. |
| Struct to HTML | Loop metadata accounted for 31%, lexical binding and lookup for 16%, and JSON serialization for 6%. | Prioritize the loop and frame changes before changing the framework's serialization boundary. |

### Optimizations proposed by WP17a

- **Frame-slot lowering.** The binding and lookup stacks account for 16% of
  loop samples, about 10–11% for includes and components, and 8% for named
  slots. Replacing lexical name maps with fixed slots addresses much of
  that work. If it removes half to three quarters of those stacks, a
  first estimate is **8–12% less loop CPU, 5–8% less include/component CPU
  and 4–6% less named-slot CPU**. Keep runtime lookup for layered view
  data and dynamically resolved scopes. The separate cost of building
  loop metadata is outside this estimate.
- **Caching programs across renders.** Compiler stacks suggest a **rough
  67–72% upper bound** for plain text, conditionals and layout, before
  paying for cache lookup, invalidation and render setup. That represents
  roughly 1.3, 6.3 and 7.4 µs of the corresponding warm medians. A
  persistent cache can only help subsequent renders, and compiler stacks
  account for at most 1.1% of these profiled 1,000-row scenarios because
  they already compile each distinct source only once per render. Avoiding
  repeated include or component dispatch needs a separate optimization.

## Multi-engine comparison (0.3.7 baseline)

Measured on 2026-12-08 (`2026-12-08T00:14:29Z`) on an AMD Ryzen 5 3600 (6 cores /
12 logical CPUs, Linux x86_64; load average `2.37, 3.38, 4.30`) with
`rustc 1.100.0 (0ef1bc386 2026-11-09)` against commit `83127f47`.

### Engines and configurations

| Engine | Version | Mode | Features / notes |
| --- | --- | --- | --- |
| `oxblade` | `0.3.6` (`83127f47`) | Runtime interpreter | Default features; in-memory loader, cached `Program`, per-render resource limits |
| `minijinja` | `3.1.0` | Runtime interpreter | `json`, `urlencode`, `loop_controls`, `preserve_order`, `serde`; auto-escape HTML |
| `rustblade_runtime` | `0.5.0` | Runtime interpreter | Default features; `MemoryLoader`, cached `Compiled` template, `RenderRequest::data` |
| `rustblade_compiled` | `0.5.0` | Compile-to-Rust (`view!` proc-macro) | `features = ["derive"]`; borrows Rust slices directly |
| `askama` | `0.16.1` | Compile-to-Rust (`#[derive(Template)]`) | Default HTML escaper (numeric entities `&#38;`, `&#60;`, `&#62;`); borrows Rust slices |
| `sailfish` | `0.11.9` | Compile-to-Rust (`#[derive(TemplateSimple)]`) | Default HTML escaper; borrows Rust slices; no layout inheritance or macro/component syntax |

### Warm render medians

Each benchmark asserts equivalent HTML across all engines before timing (for
Askama, the pre-benchmark assertion normalizes `&#38;`/`&#60;`/`&#62;` to
`&amp;`/`&lt;`/`&gt;` outside the timed loop). Warm runs pre-compile templates
and pre-build engine data outside the timed loop, except `struct_to_html_1000`,
which includes converting a 1,000-row Rust `Page` struct on every iteration
(`serde_json::to_value` for oxblade, `Value::from(Serde(&page))` for MiniJinja,
`RustBlade::render("main", &page)` for RustBlade runtime, and direct borrowed
fields for compiled engines).

Times are Criterion median point estimates in microseconds read from
`new/estimates.json` (`--warm-up-time 0.5 --measurement-time 1.0 --sample-size 20 --nresamples 10000 --noplot`).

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

Key observations from the warm medians:

- **Among runtime interpreters:** oxblade is the fastest of the three on the
  1,000-row loop (290.6 µs vs 293.6 µs for RustBlade runtime and 318.4 µs for
  MiniJinja 3.1), matches MiniJinja within 1.03× on 1,000 components/macros
  (923.1 µs vs 898.5 µs, and 1.63× faster than RustBlade runtime at 1,501.9 µs),
  and runs the 1,000-row struct-to-HTML path faster than RustBlade runtime
  (520.8 µs vs 608.9 µs) while trailing MiniJinja's direct `Serde` wrapper
  (419.9 µs) by ~101 µs because oxblade still passes through `serde_json::to_value`.
- **Against compile-to-Rust engines:** compiled engines skip runtime data lookup,
  dynamic scope stacks, and per-render output/iteration budgets, running the
  1,000-row loop in 24–79 µs (3.7×–12.1× faster than oxblade's interpreter) and
  1,000 components in 67–127 µs (7.3×–13.8× faster). This sets the baseline for
  zero-copy native struct access (planned for 0.4.0) and compile-to-Rust mode
  (planned for 0.5.0).

### Clean compile time, template-edit rebuild, and release binary size

Measured with `benches/comparison/measure_build.sh` (`cargo build --release -j 2 --offline`,
`CARGO_INCREMENTAL=0`, `PCRE2_SYS_STATIC=1`) using a minimal single-engine binary
rendering the 1,000-row loop template from an empty target directory. The
template-edit column edits one literal tag (`<li>` to `<li class="r">`) in the
template file and times the resulting incremental release build (`0.00 s` for
runtime engines that reload templates without recompiling Rust).

| Engine | Clean build (`-j 2`) | Template edit rebuild | Unstripped binary | Stripped binary |
| --- | ---: | ---: | ---: | ---: |
| `oxblade` (0.3.x default) | 92.51 s | 0.00 s | 16,284.1 KiB | 12,629.1 KiB |
| `minijinja` 3.1 | 16.14 s | 0.00 s | 2,347.8 KiB | 1,705.3 KiB |
| `rustblade_runtime` 0.5 | 9.57 s | 0.00 s | 1,381.3 KiB | 1,076.2 KiB |
| `rustblade_compiled` 0.5 | 10.50 s | 0.21 s | 515.3 KiB | 378.9 KiB |
| `askama` 0.16 | 6.93 s | 0.19 s | 443.6 KiB | 335.8 KiB |
| `sailfish` 0.11 | 5.93 s | 0.17 s | 450.1 KiB | 342.4 KiB |

In 0.3.x, `oxblade` compiles its full default feature set in one crate: Markdown
rendering (`comrak`), static PCRE2 (`pcre2-sys`) and `regex`, timezone data
(`jiff`), CLDR locale and formatting helpers (`laravel-rust-format-core`), and
the static checker (`oxblade::check`). That accounts for the 92.51 s clean build
and 12.3 MiB stripped binary and directly motivates the feature split in 0.5.0.

## Feature split and zero-copy struct access (0.5.0)

### Zero-copy `TemplateData` / `Environment::render_data`

Measured on 2026-12-08 on the same AMD Ryzen 5 3600 host (`rustc 1.100.0`) with
`benches/comparison` (`engines`, `struct_to_html_1000`, 1,000-row Rust `Page` struct
with HTML escaping):

| Engine / path | Median (µs) | vs `oxblade` JSON |
| --- | ---: | ---: |
| `oxblade_native` (`#[derive(TemplateData)]` + `render_data`) | 227.785 | 2.38× faster |
| `minijinja` 3.1 (`Value::from(Serde(&page))`) | 423.457 | 1.28× faster |
| `oxblade` (`serde_json::to_value`) | 541.581 | 1.00× |
| `rustblade_runtime` 0.5 (`RustBlade::render`) | 600.368 | 0.90× |

### Opt-out Cargo features (`measure_build.sh`)

Measured on 2026-12-08 on the same host (`JOBS=2 benches/comparison/measure_build.sh`,
`cargo build --release -j 2 --offline`, `CARGO_INCREMENTAL=0`, `PCRE2_SYS_STATIC=1`):

| Engine | Clean build (`-j 2`) | Template edit rebuild | Unstripped binary | Stripped binary |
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

Disabling the five opt-out features (`markdown`, `format`, `check`, `derive`, `structural`)
cuts the standalone clean release build by 63% (86.76 s → 32.13 s) and the stripped binary
by 72% (12.6 MiB → 3.55 MiB) while keeping full runtime template rendering, layouts,
components, slots, collections, translations, and zero-copy `TemplateData` support. Adding
only `features = ["derive"]` enables `#[derive(TemplateData)]` and `Environment::render_data`
with no stripped binary-size overhead (3,630.7 KiB). Compiling static templates ahead of time
with `oxblade::aot::Builder` (`default-features = false`) lets the linker dead-strip the
runtime interpreter, bringing the stripped binary down to **339.6 KiB** (-97.4% vs default
`oxblade`, smaller than Sailfish and RustBlade compiled, and within 3.8 KiB of Askama) with
a **0.28 s** incremental rebuild on template edits.

### Compile-to-Rust mode (`oxblade::aot`) render medians

Measured on 2026-12-08 on the same AMD Ryzen 5 3600 host (`rustc 1.100.0`) with
`benches/comparison` (`engines`, `--warm-up-time 0.5 --measurement-time 1.0 --sample-size 20 --nresamples 10000 --noplot`, Criterion medians from `new/estimates.json` in microseconds).
Every scenario asserts byte-for-byte HTML equality with runtime `oxblade` before timing, and
runs with active `AotBudget` output and iteration limits:

| Scenario | `oxblade` runtime (µs) | `oxblade_compiled` (µs) | Speedup vs runtime | `rustblade_compiled` (µs) | Askama 0.16 (µs) | Sailfish 0.11 (µs) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain text | 0.365 | 0.015 | 24.3× | 0.038 | 0.019 | 0.021 |
| Interpolation | 1.021 | 0.132 | 7.7× | 0.194 | 0.188 | 0.051 |
| Conditionals | 1.289 | 0.197 | 6.5× | 0.289 | 0.187 | 0.057 |
| 1,000-row loop | 290.574 | 89.955 | 3.2× | 78.553 | 69.545 | 24.070 |
| 1,000 includes | 819.629 | 94.010 | 8.7× | 84.001 | 62.427 | 23.719 |
| Layout | 2.154 | 0.431 | 5.0× | 0.367 | 0.119 | — |
| 1,000 components / macros | 923.080 | 93.195 | 9.9× | 126.978 | 66.811 | — |
| Rust struct to HTML, 1,000 rows | 520.789 | 88.635 | 5.9× | 84.979 | 70.788 | 24.161 |

## 0.6.6 render medians (2026-12-14)

Refreshed on 2026-12-14 on the same AMD Ryzen 5 3600 host (`rustc 1.100.0`, shared-host load
`17.38, 19.98, 14.97`) against `oxblade 0.6.6` (identical runtime code to `0.6.5`; `0.6.6` is
documentation-only) using `benches/comparison` (`engines`, `--warm-up-time 0.5 --measurement-time 1.0 --sample-size 20 --nresamples 10000 --noplot`, Criterion medians from `new/estimates.json` in microseconds).

| Scenario | `oxblade` runtime (µs) | `oxblade_compiled` (µs) | Speedup vs runtime | MiniJinja 3.1 (µs) | RustBlade runtime (µs) | RustBlade compiled (µs) | Askama 0.16 (µs) | Sailfish 0.11 (µs) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain text | 0.393 | 0.022 | 17.9× | 0.219 | 0.389 | 0.039 | 0.023 | 0.021 |
| Interpolation | 1.104 | 0.137 | 8.1× | 0.563 | 0.770 | 0.208 | 0.153 | 0.055 |
| Conditionals | 1.403 | 0.273 | 5.1× | 0.567 | 1.079 | 0.282 | 0.154 | 0.058 |
| 1,000-row loop | 316.819 | 90.720 | 3.5× | 302.611 | 297.220 | 82.574 | 59.472 | 24.560 |
| 1,000 includes | 886.535 | 93.495 | 9.5× | 492.023 | 635.145 | 82.862 | 54.984 | 24.005 |
| Layout | 2.325 | 0.474 | 4.9× | 1.220 | 2.126 | 0.383 | 0.106 | — |
| 1,000 components / macros | 965.984 | 96.374 | 10.0× | 870.045 | 1,605.520 | 137.427 | 56.233 | — |
| Rust struct to HTML, 1,000 rows | 540.493 (246.320 native) | 106.283 | 5.1× | 465.645 | 771.751 | 101.442 | 68.510 | 26.639 |

Across the `0.5.0`–`0.6.6` hardening changes (spread-key provenance, `u64` integer formatting,
pre-allocation encoding limits, `MessageBag::has()` metering, and nested-render stack-frame
splitting), warm medians stay within normal shared-host variance of the `0.5.0` baseline:
zero-copy `oxblade_native` (`246.3 µs`) remains 2.19× faster than the JSON path (`540.5 µs`) and
1.89× faster than MiniJinja (`465.6 µs`), and `oxblade_compiled` (`oxblade::aot`) delivers
3.5×–17.9× speedups over runtime rendering while preserving active `AotBudget` limits.

### Reproduce multi-engine comparison

```sh
cargo bench --manifest-path benches/comparison/Cargo.toml --bench engines -- \
  --warm-up-time 0.5 --measurement-time 1.0 --sample-size 20 --nresamples 10000 --noplot
JOBS=2 benches/comparison/measure_build.sh
```

## Reproduce

Run from the repository root on rz.

```sh
export CARGO_TARGET_DIR=target/wp17a
export CRITERION_HOME="$PWD/target/wp17a/criterion"
nice -n 10 cargo bench -p oxblade-benches --bench render --features profile -j 6 -- \
  --warm-up-time 1 --measurement-time 2 --sample-size 30 --nresamples 10000 --noplot
nice -n 10 cargo bench -p oxblade-benches --bench corpus -j 6 -- \
  --warm-up-time 1 --measurement-time 2 --sample-size 30 --nresamples 10000 --noplot
nice -n 10 cargo bench -p oxblade-benches --bench corpus --features memory -j 6
nice -n 10 cargo bench -p oxblade-benches --bench render --features profile -j 6 -- \
  '^(plain|conditionals|layout|loop|includes|components|named_slots|collections|struct_to_html)/warm/oxblade$' --profile-time 8
```

For WP20, substitute `target/wp20` for `target/wp17a`. The WP20 timing
run used the same Criterion options. The WP20 profile run used
`--profile-time 3` and also included interpolation.

Criterion writes the median point estimates, in nanoseconds, to each benchmark's
`new/estimates.json` under `target/wp17a/criterion`. The time estimates printed by
Criterion in the terminal are a different statistic. The optional profile run
uses pprof at 999 Hz and writes `flamegraph.svg` and `stacks.txt` under each
selected benchmark's `profile` directory.
