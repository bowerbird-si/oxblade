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

Completion is only valid for a directive writing directly to the region body's
output. Control flow such as `@if` and `@foreach` still writes to that output.
Stacks, sections, fragments, component slots, separate view buffers and eager
or lazy block bodies use captures instead. A request there errors at the
directive's span without setting the completion flag. Interrupted captures
cannot be safely published as stack entries, sections, slots or fragments, or
handed to a callback that can replace their bytes. This includes the Rust
writers passed to `cx.stacks().push()` and `prepend()`.

A top-level lazy callback can render its body and forward the captured HTML
once without charging it again, then request completion. It can also skip the
capture entirely. Calling `Body::render()` after the request returns an error
without evaluating the body or clearing the request. A caught capture error
discards the failed output but does not refund work already charged. With a
shared `RenderState`, completed pushes and once claims remain on the handle.
Pending layout requests, import aliases, component slot contents and translation
replacements are restored to the capture-start snapshot when a caller recovers
from a rejected completion. Other caught errors retain the pre-completion behavior.
Plain-text mode prohibits region body capture even for opted-in regions.

The opt-in is part of the existing region registration in `CompileConfig` and
affects shared compilation, precompile and selection compatibility. The callback
identity is not part of the key. Views that don't use an early completion request
render the same bytes.
