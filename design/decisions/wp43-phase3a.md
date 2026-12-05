# WP43 phase 3a — Lazy function block bodies

2026-12-05.

Register a lazy block with `block_directive_fn_lazy(name, end, |args, body: Body, out, cx| ...)`.
Registration returns `Result<Self>` and uses the eager block's collision rules. There is also a
`_with_signature` variant for typed argument checks. Both use the same syntax and AST as eager
blocks, so the checker always visits the opener and body. `CompileConfig` records lazy
registrations separately from eager ones, without keying on callback identity.

The opener arguments run before the callback. `Body<'_>` borrows the active renderer, so it
cannot escape the callback. `Body::render(&self) -> Result<Html>` takes the capture operation
before running it, so a second call errors even after a failed first call. The operation runs in
the block's normal nested scope, at the time of the call. It shares stacks, once keys, component
state and the render budget, and forwards ordinary loop control after the callback. Not calling
it does no body work, which is what a cache hit needs. The returned HTML is owned and can be
stored independently of the handle. Plain-text renders cannot create this HTML capture.
A caught error discards the captured output, not completed stack pushes, once keys or
budget charges. A lazy callback receives the active budget in its request even if
the caller supplied no budget, so a separate render using that request shares the
response counters and still obeys tighter limits on its environment.

As with [WP41](wp41.md), rendering charges for the capture even if it is discarded. The callback
can forward the exact HTML once without a second charge. The writer holds the original allocation
until the credit is used or the callback ends, so dropping the returned HTML cannot let a
different allocation reuse its credit. Copies, repeats, rewrites and writes to other sinks charge
normally.

This phase does not add region entry or completion and does not depend on region sub-programs.
