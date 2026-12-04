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
  compiled templates between calls. oxblade currently compiles each distinct
  template once per render, including with a reused environment.
- **Cold** uses a fresh environment per iteration. The timer includes loading
  sources from memory, compiling the entry template and its dependencies, and
  rendering. Environment construction and destruction are outside the timer.
- Prebuilt input data stays outside timing except in **Rust struct to HTML**,
  which measures Rust struct → JSON → engine input → rendered string. The
  MiniJinja path includes converting the JSON to MiniJinja's native value tree.
  Both paths use HTML escaping and include the normal output string allocation.

## Render medians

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

## Conformance compilation and memory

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
The spec's compile and memory targets for 490 Nomad views require
measurement with the Nomad views themselves. A frozen copy of this corpus
returned the same retained byte count and a 10.83 ms median.

## Profiles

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

### Deferred optimizations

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

Criterion writes the median point estimates, in nanoseconds, to each benchmark's
`new/estimates.json` under `target/wp17a/criterion`. The time estimates printed by
Criterion in the terminal are a different statistic. The optional profile run
uses pprof at 999 Hz and writes `flamegraph.svg` and `stacks.txt` under each
selected benchmark's `profile` directory.
