# WP43 phase 3b — Finish opted-in region bodies early

2026-12-05. Supersedes the callback result and compile-time placement sketch in
[WP43](wp43.md). The [phase 3a API](wp43-phase3a.md) stays unchanged.

Create a region registration with `Registration::new(id, version)` and opt in
with `registration.allow_early_completion()`. A function directive can call
`DirectiveContext::complete_region(&self) -> Result<()>`. There is no block
registration marker. The checker checks argument values and body expressions as
before, including labeled arguments. A request outside an active body or inside
a body whose registration did not opt in is a render error at the directive.

The active body owns a completion flag. The renderer observes it after the
directive callback, unwinds nested template control flow and stops only that
region body. View finalization applies Blade's byte-based left trim and skips
bypassed layouts. Inline callers resume after the region, and a selected entry
returns only its own output. Nested region bodies get independent flags.

A lazy callback can forward its captured prefix once without a second output
charge, or skip the capture entirely. The completion request does not refund
charges or roll back completed work. If an outer lazy callback catches an error,
failed capture bytes are discarded, but completed effects and a pending region
completion survive. With a shared `RenderState`, completed pushes and once
claims remain on that handle for later renders. Plain-text mode prohibits
region body capture even for opted-in regions.

The opt-in is part of the existing region registration in `CompileConfig` and
affects shared compilation, precompile and selection compatibility. The callback
identity is not part of the key. Views that don't use an early completion request
render the same bytes.
