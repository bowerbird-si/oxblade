# WP17a performance measurement decisions

- **Compare output bytes before measuring.** Use in-memory sources, equivalent markup and the same
  inputs. The MiniJinja pin is the exact version in Laravel for Rust 0.2.0's lockfile, with its manifest
  features. MiniJinja imports macros for reusable components and uses a captured heading and
  `caller()` for the two slots. Its `selectattr`, `sort` and `groupby` do the same filter, sort and
  grouping work as oxblade's pipeline. The fixture makes sorted group order and first-seen group
  order coincide.
- **Measure through public render entry points.** Warm reuses the environment after a successful
  render. Cold times the first render after constructing a fresh environment outside the timer.
  oxblade's per-render program map means even the warm case currently compiles each distinct
  template once per render. This measures the cost a caller pays today. The struct-to-HTML case
  times the framework's JSON boundary in both engines and MiniJinja's conversion from JSON.
- **Measure compilation and retained bytes separately.** Compile every oxblade source under
  `conformance/cases`, including nested layouts, partials and components. Use the environment's
  compiler with the fixture directives, conditions and source transforms. Read the sources and
  allocate the result vector before timing. Print failed paths in preflight and keep those
  compile attempts in every timed batch. Use the instrumented allocator in a separate run.
  Report live requested bytes for retained successful programs and their shared pointers after
  releasing the diagnostic source map.
- **Profile the existing implementation.** Keep optimization estimates tied to sampled stacks and
  distinguish the measured cost from the portion an implementation might eliminate. Frame-slot
  lowering and a persistent program cache require renderer changes outside WP17a.
