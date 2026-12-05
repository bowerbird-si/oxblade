# WP66 — Structural instrumentation and attribute-bag methods

2026-12-05. GIN-3088. Design only, targeting oxblade **0.3.4**. Start implementation
after 0.3.3 ships. [WP63][work] is a prerequisite for the runtime work below, regardless
of which release first ships it.

A host such as a Livewire-compatible renderer needs to decorate executed Blade structures
and derive child identities from executed mount sites and loop/attribute facts. A source
transform cannot distinguish a taken exit from an untaken one or reuse an attribute's
evaluated value. Keep those facts in oxblade. The host owns marker strings, its key
composition and precedence rules, child discovery, replay validation and all protocol names.
The native attribute bag also needs a separately registered runtime method surface.
The acceptance contract is byte-identical markers and keys against native
Livewire 4.4.11, with the same client. Do not repair upstream marker or key
behavior. Unregistered renders retain stock Blade output and cost.

## Public surface

The following are proposed Rust signatures. Types in the first block are exported from
`oxblade::extend`. The two builder methods are on `EnvironmentBuilder<L: Loader>`,
including the Laravel adapter's existing `BladeExtensions` builder alias and
`with_registrations_from` path. `Registration` is the existing
`oxblade::region::Registration`. Use its id/version, not its region completion capability.
Borrowed views have private storage and no constructor. Public event enums are non-exhaustive.

```rust
impl<L: Loader> EnvironmentBuilder<L> {
    pub fn structural_instrumentation(self, registration: StructuralInstrumentation)
        -> Result<Self>;
    pub fn attribute_bag_method(self, registration: AttributeBagMethod)
        -> Result<Self>;
}

pub struct StructuralInstrumentation { /* private */ }
impl StructuralInstrumentation {
    pub fn new(identity: Registration) -> Self;
    pub fn markers(self, open: impl Into<Arc<str>>, close: impl Into<Arc<str>>) -> Self;
    pub fn smart_keys(self, selection: MountSelection) -> Self;
}

#[derive(Default)]
pub struct MountSelection { /* private */ }
impl MountSelection {
    pub fn prefix(self, id: impl Into<String>) -> Self;
    pub fn directive(self, name: impl Into<String>) -> Self;
    pub fn observe_attribute(self, name: impl Into<String>) -> Self;
}

#[derive(Clone, Default)]
pub struct StructuralRender { /* private */ }
impl StructuralRender {
    pub fn new() -> Self;
    pub fn markers(self, enabled: bool) -> Self;
    pub fn frames(self, enabled: bool) -> Self;
    pub fn frame_state(self, state: StructuralFrameState) -> Self;
    pub fn provisional_frames(self, enabled: bool) -> Self;
    pub fn observe<F>(self, sink: F) -> Self
    where F: for<'r> Fn(StructuralEvent<'r>) + Send + Sync + 'static;
}

/// Created by the host once per request. Clones share local state.
#[derive(Clone, Default)]
pub struct StructuralFrameState { /* private */ }
pub struct StructuralFrameEffects { /* opaque, immutable, request-local */ }
pub struct StructuralFrameSnapshot { /* opaque, immutable, request-local */ }
impl StructuralFrameSnapshot {
    pub fn as_frames(&self) -> StructuralFrames<'_>;
}
impl StructuralFrameEffects {
    pub fn slice(&self, range: std::ops::Range<usize>) -> Option<Self>;
}
impl StructuralFrameState {
    pub fn new() -> Self;
    pub fn from_snapshot(budget: &RenderBudget, snapshot: &StructuralFrameSnapshot)
        -> Result<Self>;
    pub fn snapshot(&self, budget: &RenderBudget) -> Result<StructuralFrameSnapshot>;
    pub fn recording_position(&self) -> Option<usize>;
    pub fn record<T>(
        &self, budget: &RenderBudget, render: impl FnOnce() -> Result<T>,
    ) -> Result<(T, StructuralFrameEffects)>;
    pub fn replay(
        &self, budget: &RenderBudget, effects: &StructuralFrameEffects,
    ) -> Result<()>;
}

pub struct MountSite<'r> { /* private */ }
impl<'r> MountSite<'r> {
    pub fn ordinal(&self) -> u32;
    pub fn source_identity(&self) -> &'r str;
}

pub struct StructuralFrames<'r> { /* private */ }
impl<'r> StructuralFrames<'r> {
    pub fn root_to_current(&self) -> &'r [StructuralFrame];
    pub fn current_is_null(&self) -> bool;
    pub fn to_owned_snapshot(&self, budget: &RenderBudget)
        -> Result<StructuralFrameSnapshot>;
}
pub struct StructuralFrame { /* private */ }
impl StructuralFrame {
    pub fn nested_loop_ordinal(&self) -> Option<usize>;
    pub fn iteration_index(&self) -> Option<usize>;
    pub fn attribute(&self) -> Option<ObservedAttribute<'_>>;
}

#[non_exhaustive]
pub enum ObservedAttribute<'r> {
    /// Evaluated lexical key-hook text, with the original quote form.
    #[non_exhaustive]
    Text { value: &'r str, quote: AttributeQuote },
    Bag(&'r AttributeValue),
}
#[non_exhaustive]
pub enum AttributeQuote { Double, Single }
#[non_exhaustive]
pub enum StructuralLoop { Foreach, Forelse, For, While }
#[non_exhaustive]
pub enum LoopPhase {
    Enter,
    IterationStart,
    NormalTail,
    Leave(LoopLeave),
}
#[non_exhaustive]
pub enum LoopLeave { Exhausted, ForelseTransition, Break }

#[non_exhaustive]
pub enum StructuralEvent<'r> {
    #[non_exhaustive]
    Loop {
        kind: StructuralLoop, phase: LoopPhase, span: Span,
        source_identity: &'r str, frames: StructuralFrames<'r>,
    },
    #[non_exhaustive]
    Attribute {
        name: &'r str, value: ObservedAttribute<'r>, span: Span,
        source_identity: &'r str, frames: StructuralFrames<'r>,
    },
}

impl<'r, 'a> DirectiveContext<'r, 'a> {
    pub fn mount_site(&self) -> Option<MountSite<'_>>;
    pub fn structural_frames(&self) -> Option<StructuralFrames<'_>>;
}
impl<'r, 'a> ComponentContext<'r, 'a> {
    pub fn mount_site(&self) -> Option<MountSite<'_>>;
    pub fn structural_frames(&self) -> Option<StructuralFrames<'_>>;
}

pub struct AttributeBagMethod { /* private */ }
impl AttributeBagMethod {
    pub fn new<F>(name: impl Into<String>, signature: Signature, invoke: F) -> Self
    where F: for<'a> Fn(&AttributeBag, &[Value<'a>], &AttributeBagMethodContext<'_>)
        -> Result<Value<'a>> + Send + Sync + 'static;
}
pub struct AttributeBagMethodContext<'r> { /* private */ }
impl AttributeBagMethodContext<'_> {
    pub fn render_entry(&self, name: &str, value: &AttributeValue) -> Result<Html>;
}
```

Install at most one structural registration per environment. Either capability can be
installed independently. Reject an empty identity/version, neither capability, a duplicate
registration, a smart selection with no sites, or an invalid name. Treat repeated selectors
as a set. Prefix IDs and directive names are case-sensitive and use their existing grammars,
without a tag namespace or an `@` sigil. Attribute names use existing attribute-name validation. A second `observe_attribute` on
the same selection replaces the name. Prefix IDs are explicit, not substring matches. The registration owns the bytes and has no
per-compilation callback. Validate each marker at builder registration before installing either capability.
It must be exactly one complete HTML comment: the bytes `<!--`, a payload, then
`-->`, with no other bytes. Reject `--` in the payload, a payload starting with
`>` or `->`, or a payload ending in `<!-`. The payload may be empty. Report an
invalid registration rather than accepting fragments, adjacent comments, tags or
whitespace outside the delimiters. A valid marker is context-neutral in HTML
data. Its payload is opaque and remains host-supplied.

Attach `StructuralRender` with `RenderBudget::with_extension` on the existing
`RequestContext::budget` path, including an explicit budget derived from `SharedBudget` if
the host uses one. No new `RequestContext` field. Both runtime flags default off.
`observe` installs an optional sink, not a way to enable frame execution. Ordinals are
available at selected sites even with frames off. Frame interpretation is enabled
in HTML mode when the smart capability and the runtime frame flag are both set.
The host supplies one `StructuralFrameState` for the request, forwards that
handle through synchronous child entry, and drops it when the request ends.
Enabling frames without a handle is a render configuration error, not permission
to create one per child. The sink gets borrowed facts, no mutable context,
budget, writer, or return channel. Reject state mutation re-entry from observer
delivery, including through a captured copy of the handle.

### Invocation-bound discovery extensions

The Laravel adapter adds an invocation method, not a stored attachment:

```rust
impl RecordedView {
    pub fn into_response_with_discovery_extension<T: 'static>(
        self, extension: T,
    ) -> laravel::http::Response;
}
```

Pass a possibly non-`Send` value, such as `StructuralRender`, only at conversion
time. Do not store it in `RecordedView`, the shared allowance, the capture
marker or the recipe. Preserve `RecordedView`'s 0.3.2 auto-traits, including
`Send`, and leave ordinary `IntoResponse` unchanged. The method enters the
existing request-validated, exact-live-view discovery scope for this
conversion. The first matching render consumes the extension after creating its
local budget from `SharedBudget`, or attaches it to the effective local budget
if no shared allowance is supplied. Preserve the existing counters and
ceilings. An unrelated view, subsequent claim or different request cannot see
the extension, and the scope drops it if unclaimed. Recipe replay takes
extensions only from its explicitly supplied budget and starts with a fresh
handle. Neither the captured inputs nor the worker retains discovery extensions.

## One compile plan

Lower a private plan in the existing compiler walk over the prepared parse. The parser
already identifies the opener, branches, exits and matching closer, but `Node.span` is not
a whole-block interval. Record the actual matching closer token span when the parser
consumes it. Also retain the forelse transition span. Use private side metadata, not
new public AST variants or looking ahead for a closer spelling. The plan is keyed by
parser node identity/occurrence, not by string match or a possibly remapped opener span.
Use both original token positions and the existing diagnostic/source mapping in expanded
templates. [WP43](wp43.md) regions and labels and [WP41](wp41.md) paired directives keep
their existing parsing and argument scopes. An arbitrary registered block is not a
registered condition. [Tag namespaces](wp40.md) already canonicalize before selection.
[WP47](wp47.md) and [WP48](wp48.md) migration/corpus behavior is unchanged.

**Lexical placement.** Lower each native write or key hook at its source token,
with the eligibility and execution position of the corresponding compiler hook.
Reuse the lexer/parser's protected ranges, quote/echo/argument and tag-end
machinery, extending it to expose the required boundary facts for ordinary tag
interiors and the native script/style exclusion ranges. Where native lexical
matching differs from HTML interpretation, the pinned precompiler decides.
Do not pair sites by requiring both boundaries to qualify, infer DOM parents,
scan rendered bytes or relocate operations on append or capture forwarding.

## Livewire 4.4.11 source and recordings

**Verified lexical recognition.** `SupportMorphAwareBladeCompilation::compileDirectives`
matches source directives and skips escaped ones and the paired script/style
ranges found by `findIgnoredTagRanges`. The open, close and taken-exit handlers
use `replaceMatchIfNotInsideAHtmlTag`. Its `isInsideHtmlTag` and
`hasClosingBracketInSegment` check a candidate source tag and track quotes and
Blade expression delimiters. The emitted PHP checks active component scope,
and for an exit whether control transfers. It never uses render output to decide
placement. Laravel `BladeCompiler::compileString` stores protected blocks and
compiles Blade comments before running these precompilers. [Marker placement][morph]
· [Tag and range checks][morph-ranges] · [Blade pipeline][blade-compiler]

`SupportCompiledWireKeys::compile` searches compiler text for quoted assignments
after masking self-closing Livewire tags for that search. It injects a PHP key
assignment before the authored spelling. `compileKeyExpression` concatenates
literal segments with `Blade::compileEchos` products, so a double-quoted ordinary
escaped echo contributes its escaped string, not a decoded attribute value.
`processComponentKey` reads the installed Blade component bag. `generateKey`
uses those facts and the loop frames, not rendered HTML. There is a legacy
`processElementKey` fallback through `Blade::render` for pre-v4.2 cached views.
It is not the path emitted by this version. `LivewireTagPrecompiler::__invoke`
calls its opening/closing/self-closing tag compilers, which extract the explicit
mount key from parsed source attributes and emit PHP or a mount directive.
[Key recognition and formatting][keys] · [Bag and key composition][key-runtime]
· [Mount-tag lowering][mount-tags]

The smart-key regex has no raw-element or tag-interior gate of its own. It can
match lookalikes in free text, repeats matching source spellings by replacement,
and passes only the double-quote capture to `compileKeyExpression`. In the
single-quote case the PHP assignment is therefore the empty string, even when
the authored value contains an echo. That empty value, repeat replacement and free-text matches are parity
requirements for key hooks, not required behavior of ordinary attribute
rendering. Unquoted assignments are not selected. [Key precompiler][keys]

**Native CLI recording.** Booted the conformance PHP app with the installed
Composer lock (Laravel 13.39.0, Livewire 4.4.11 at
`53f6c77b796cd7eb310300875afa877cfdf86bf5`). Registered parent and child
components, wrote temporary Blade sources under a fresh compiled-view directory,
flushed Livewire state between cases and ran `app('livewire')->mount(...)`.
No server or Docker. The table strips the outer root's transport attributes.
`O` and `C` represent the complete upstream comment bytes, with no added
whitespace. The key column below the table records the parent memo, not the
child's HTML attribute escaping.

| Authored source or case | Recorded bytes inside the root |
| --- | --- |
| `<iframe>@if(true)X @endif</iframe>` | `<iframe>` O `"X "` C `</iframe>` |
| `<textarea>@if(true)X @endif</textarea>` | `<textarea>` O `"X "` C `</textarea>` |
| `<script>@if(true)X @endif</script>` | `<script>X </script>` |
| `<style>@if(true)X @endif</style>` | `<style>X </style>` |
| `@verbatim<script>@if(true)X @endif@endverbatim\|@if(true)Y @endif` | `"<script>@if(true)X @endif\|"` O `"Y "` C |
| `<b title=">" @if(true)hidden @endif>Y</b>` | `<b title=">" hidden >Y</b>` |
| Untaken conditional containing an echo of trusted HTML with an open textarea tag | O C |
| Section has `@if(true)X @endif`, then gets yielded into a quoted title | `<div title="` O `"X "` C `"></div>` |

The two-row mount used a wrapper key recipe of `row-` plus each row's escaped
echo. Rows were `a&b` and `c`. With base `lw-3346338268-0` for that temporary
source, the two memo keys were the base plus `-0-row-a&amp;b` and
`-0-row-c`. The branch, empty-loop, switch and exit recordings in the
[consumer's decision][consumer] motivated the exact transfer fixtures below.
A separate call to `SupportCompiledWireKeys::compile` confirmed the quoted,
single-quote, unquoted, script-text and free-text cases described above.
Replay is an oxblade consumer contract, not part of this PHP probe. Both
discovery and replay must yield the following ordered trace for this shape,
with mount observations taken from the directive or component callback:

```text
Enter
IterationStart(index=0) -> Attribute(row-a&amp;b) -> Mount(site=0, suffix=-0-row-a&amp;b) -> NormalTail
IterationStart(index=1) -> Attribute(row-c)       -> Mount(site=0, suffix=-0-row-c)       -> NormalTail
Leave(Exhausted)
```

The child output between the two attribute events must not affect recognition of
the second site. Normal-tail clears the first row's frame attribute. Asserting
both the authored attribute events and the mount suffixes rules out either an
index fallback or accidental reuse of the first row's key.

Compile one zero-based ordinal sequence per program, including sites with explicit keys.
Visit inline function directives in execution/lowering order, branches and switch arms in
source order, and paired component mounts **after** visiting default/named slot bodies.
Traverse a region body once in its defining program and reuse the indices from its standalone
entry; do not generate a second sequence for a subprogram. Included views, layouts,
and separately compiled component views have their own sequences. Ordinals do not depend
on data, callback outcome, render count or which branch was taken. Select statically named
prefix tags that resolve to the selected prefix under the existing longest-prefix rule
after exact classes/aliases; ordinary tags, dynamic components and Rust calls without a
compiled opener are not selected. Only actual inline function-directive registrations
qualify, not aliases, template substitutions or block callbacks with the same spelling.
Selected sites in a syntactically valid compiled expansion participate in the expansion's
deterministic lowering order. Never collapse two generated sites that share a diagnostic
origin. Do not mix the ordinal into the existing opaque `Site::key()`.

Borrow the source identity from the executing view's logical loader lookup key, falling
back to `Source.name` for direct, inline or embedded sources, as the existing opener
path does. Name explicit inline sources distinctly if they need distinct bases.
The identity is not a path-normalization promise, a digest, a mount address or an
authorization input. A loader that wants portable identity must supply stable logical
names. No copying or hashing to expose the value.

## Cache and checker

Keep id/version, capability bits, open/close bytes, sorted site selectors and attribute
name, and an engine lowering revision in opaque `CompileConfig`. Include the name-only
resolution facts that affect selection (registered prefix IDs, exact class/alias tags and
function-vs-expansion directive classification when smart keys are installed). Finalize
these facts from the effective registries independent of builder call order. Never include a
callback pointer. Equality and hashing use the full settings. Preserve the existing
[WP54](wp54.md)/[WP61](wp61.md) prepared source, input revision, expansion mapping and file
ID checks, and [WP64](wp64.md)'s replacement rules for a superseded source revision.
A compile configuration without the registration is unchanged and can still use the
default loader hook. Never key the compiled or transformed source on runtime flags,
sinks, collected traces, frame values or bag methods. The same cached program renders with
and without markers and frame tracking. Do not put rendered output in these caches.

`Environment::parse_source` uses the same lexer context and structural planner. On the
untransformed path retain normal multi-error parser recovery, planning only well-formed
nodes. The transformed path uses its existing prepared diagnostics. Type-check the
original AST and hook expressions in their original scopes. Reuse an expression's
check at the same source occurrence instead of duplicating diagnostics. Instrumentation has no new symbols, expression types or application callback work.
Register bag signatures on the checker's native attributes receiver via
`Environment::configure_checker` (including Laravel's `blade:check`). Check arity,
ordered eager argument types and return type via the existing `Signature` machinery;
no type arguments or closures. A returned object describes its own type and method
signatures through existing checker registrations. Built-in chain methods still
produce the attributes receiver type. An absent extension follows the normal
unknown-method diagnostic, and a checked runtime bag method never executes during checking.

## Key hook parity

Key hooks mirror the Livewire 4.4.11 compiler and PHP frame functions. Share
source tokens and the compile walk, and apply each native hook's own eligibility.
Plan **each** hook if and only if the corresponding native precompiler inserts
it at that position, and run it only on the path executing the generated PHP.
Use the pinned source as the authority for hook-specific regex boundaries,
quote and expression handling, protected masking, ignored ranges and
precompiler ordering. The native compiler defines both marker and key positions. In oxblade the selector
and mount registrations supply the host names. There is no rendered HTML scan.

| Hook site | Planned hooks and execution |
| --- | --- |
| Eligible foreach, for, while or forelse opener | `openLoop` before evaluation, `startLoopIteration` after binding on each entered iteration. A later excluded closer does not cancel them. |
| Eligible endforeach, endfor or endwhile | `endLoop` in the normal iteration tail, `closeLoop` after the loop. A prior excluded opener does not cancel them. |
| Eligible bare forelse `@empty` | `endLoop` on normal body tails, `closeLoop` only in the executed empty arm, before its body. `@endforelse` emits neither key hook. A populated forelse can leave its frame active. |
| Taken break or continue | Execute no synthetic key hooks. Run only the hooks reached by PHP control flow, including a target's post-loop close if reached. A skipped tail or close stays skipped. |
| Key text and component bag | Replay the quoted-selector search, self-closing host-tag masking and exact-spelling replacement of `SupportCompiledWireKeys::compile`. Keep native matches in free text, replacement multiplicity, and the empty single-quote assignment. Evaluate the generated double-quote recipe at its insertion point using the existing echo expressions and formatting. This is separate from the authored echo and has its own execution and work charges if native evaluates it again. The component hook follows native `withAttributes` placement, before slots, and updates the current key only on a bag hit. Selected mount arguments use native tag lowering and are not wrapper bag events. |

Start with native empty current facts and an empty ancestor stack. `openLoop`
increments the current count (unset becomes zero), pushes it and starts empty
facts. `startLoopIteration` increments the current index (unset becomes zero)
even if no open hook ran. `endLoop` retains only the current index.
`closeLoop` assigns the actual top of the stack, including PHP's null result
on an empty pop. Do not repair the stack from the engine's active AST loops.
Represent null current separately from an empty frame, use native field access
and assignment behavior on it, and match native failures where the PHP harness
raises one. A snapshot borrows the ordered non-null frames and reports null
current explicitly. Events report the executed hook's span and post-hook
state. Keep the live frames on the request handle across synchronous renders.
Ordinary rendering errors do not synthesize key hooks or undo a synchronous
child's already executed hooks.

Compose keys with the native `generateKey` traversal. For each frame, append
the non-null key, otherwise its set index, then its set count. Preserve native
scalar conversion, delimiter and null/empty handling, and explicit mount-key
precedence. No isolated loop frames, alternate key namespace, hidden isolation
ordinal, deduplication or remount fallback. Native duplicates remain duplicates.
Any duplicate-key diagnostic belongs in Oxwire, separately from oxblade's model.

## Runtime order and isolation

- **Marker writes.** Follow `prefixOpeningDirective`, `suffixClosingDirective`
  and `compileEarlyLoopExitDirective` independently at their compiled sites.
  Write the opener before the directive, the normal closer after its matching
  terminator if execution reaches that position, and the exit close before an
  eligible taken break or continue. Use the existing engine condition and depth
  validation. A false conditional exit writes nothing. Do not synthesize or
  suppress a write to balance output. A skipped closer, unmatched opener, extra
  close or split DOM parent is an upstream client limitation, not a reason to
  vary the bytes. Branch tokens and bare forelse `@empty` emit no HTML comment.

- **Attributes and mounts.** An executed attribute replaces the current frame's attribute
  fact without introducing element scope. A missing entry leaves it alone. A present
  null publishes a null bag value so the host can choose its fallback. For a
  non-mount Blade component observe the effective caller-side bag at the authored
  opener, after evaluating its supplied attributes and forwarding, **before**
  executing default or named slots. For classes, use the bag after prop extraction
  and the existing pre-slot `with_attributes` step. For anonymous/legacy views,
  use the installed caller bag at the opener, without evaluating callee `@props`
  or a callee view ahead of the slot. Callee prop extraction, defaults and later
  bag assignments do not republish a caller attribute. The event uses the caller
  source/span and affects subsequent slot children even if the component then
  discards the rendered slot. The effective caller bag of an actual selected
  prefix handler is never probed for observation, even if reached by a dynamically
  named call without an ordinal. Its own explicit key affects only that mount.
  A mount callback sees the snapshot immediately before dispatch, after its
  arguments and any emitted slot events. Class or nonselected directive callbacks
  can read frames too, but have no mount ordinal.
- **Views and captures.** A synchronous include (including isolated data) inherits active
  structural frames and render flags, and borrows its own source identity. The same holds for
  synchronous component bodies and layouts on the renderer. Caller-side slots inherit
  the caller's live frames and program, even when never echoed. The callee's
  placements are compiled in its own source, never gated or recategorized by
  caller, capture, or eventual destination. Eager/lazy blocks, sections, fragments,
  pushes and slots execute the same operations when their bodies run. Markers are
  ordinary metered writes into that buffer. Forwarding, duplicating, yielding or
  discarding it does not reevaluate a placement or deliver a second event.
  Use the existing buffer credit, capture lifetime and deferred parent-marker paths
  ([WP58](wp58.md), [WP59](wp59.md)). A lazy callback's borrowed context is a
  pre-dispatch snapshot, not an alias to the mutable body renderer. Lend metadata
  directly where possible. If a lazy or component callback overlaps re-entry, shallow
  copy the frame metadata and share immutable attribute payloads for that callback
  only. No event log or mutable handle leaves the renderer.
- **Request frames and replay.** Pass the same request handle through synchronous
  children, includes, slots, layouts and inline regions. Child evaluation can
  change the next sibling's key. Standalone region entry uses the supplied request
  handle, without inventing hooks for lexical ancestors. Do not share the handle
  concurrently across independent requests or async tasks. For async discovery
  use per-render working handles and the ordered resolution below. The handle can use local reference counting and
  checked interior mutability. Hold no borrow across a host callback or recursive
  render. Neither [WP57's shared render state][state] nor [WP62's shared budget][budget]
  owns frame state.

## Frame deltas in asynchronous discovery and replay

A delta is an immutable ordered tape of the native-equivalent frame operations
that executed: open, start iteration, end iteration, close, and set-key with its
owned evaluated value, including null. It is not a diff of the final top frame
or a key string. It acts on the input frame stack, including its nullable
current frame. Compose deltas by applying them left to right with the same
state machine; they are not commutative. `record` returns the local render tape
on success. `recording_position` marks its next operation and `slice` takes a
validated half-open interval of that tape without copying payloads. Captured
snapshots and tapes contain only immutable owned facts, suitable for transport
across async tasks, unlike the live handle. Replay debits and applies each
operation without evaluating an expression, writing markup, delivering an
observer event or mounting a child.

Use the actual Oxwire collector ([discovery][collector], [B′][replay-order]).
As it renders a parent, record each mount's stable address, explicit-key
argument or compile base, provisional frame snapshot and cut in the parent's
tape. Keep the parent's initial checkpoint and intervention cuts. Child
evaluation produces its own tape and mount entries. Initial discovery can
expand children concurrently using working handles initialized from provisional
snapshots. In this collection mode, provisional frames feed only key collection,
not a choice of view, a prop or a lifecycle decision. Record state operations
even if a provisional input would fail a native frame transition and check such
failures when applying the operation to the resolved input. Ordinary evaluation
failures are not deferred.

Use one resolution function for discovery and B′ replay. Starting at the
parent checkpoint, advance through its tape, splice each preceding child's
resolved subtree tape at its document-order cut, and freeze the corrected
snapshot at the target entry with `state.snapshot(budget)` before composing
its final key. This method returns the same read-only frame facts visible in
live callbacks via `StructuralFrameSnapshot::as_frames`. Charge the visited
frame count and any copied payload bytes/entries before retaining the snapshot.
No observer runs and the live frame state is unchanged. Resolve nested
entries recursively at their cuts under the corrected incoming state. This is
the entry snapshot corrected by preceding child deltas **at their original
positions**, not those deltas appended blindly to the raw entry snapshot.
For example, a parent's intervening loop-tail reset must still clear a preceding
child's key assignment. A recorded subtree is applied once, not both as a
flattened tape and by walking its descendants a second time. Mount entries are
provisional until all preceding rendered effects have been folded. Completion
order of async work never determines a key.

- **Initial render:** use the stable address, not the provisional automatic key,
  for prepared-node lookup and slot grouping. Resolve keys before assembling
  `memo.children`, signing snapshots or publishing the child's root key during
  B′. Discovery-only markup and preliminary memo data are not final. Keep the
  parent ID available during child preparation and finalize the key half of
  `ParentLink` before signing. Current duplicate checks can run on resolved
  keys. Mount preparation and guards do not need the final automatic key.
- **Rendered hook:** the host must defer a component's `rendered` callback
  until its whole subtree has expanded and every descendant key in the
  callback's markup is final. Finalize from the descendants up, then call
  `rendered` exactly once with the corrected markup, before finishing that
  component's dehydration and signing. A callback can read and store a
  descendant's root key. Provisional markup must never reach it, and B′ must
  not call it a second time. This can delay the hook relative to synchronous
  native mounting. It supersedes the discovery-HTML allowance in [decision
  0011][replay-order]. oxblade provides metered snapshots and ordered frame
  operations. The collector owns this lifecycle ordering and publishes the
  corrected markup.
- **Update:** resolve each child before the reuse lookup in the previous signed
  child memo. Wait for preceding siblings that actually render in this request
  to provide their deltas. Only re-rendered or newly mounted preceding siblings
  contribute. **Reused (stub) children contribute no delta on an update, because
  native doesn't run them. Same-request B′ replay re-applies recorded effects,
  and later update requests never do.** At B′, a subtree already evaluated in
  this request can skip evaluation and apply its saved effects at the recorded
  cut. An executed subtree runs its hooks instead of applying them twice.
- **Lazy and deferred children:** a placeholder has no automatic key dependency
  during preparation. Resolve the key when the container is signed at final
  render. Do not invent effects for a body that was never run.

The mount-entry transcript is separate. A skipped same-request subtree contributes
its saved mount entries at the original position, without running callbacks.
Validate prepared invocation and inputs before applying effects ([WP60](wp60.md),
[WP64](wp64.md)). Tapes and snapshots are request-local, not compile-cache entries
or values persisted for the next update.

### Public API fixture for a corrected sibling key

In the two-sibling seed the parent has no frame operations between A and B.
The collector captures its initial checkpoint with `state.snapshot(&budget)`.
It captures B's provisional facts at mount entry via
`context.structural_frames().unwrap().to_owned_snapshot(&budget)?` and the
cut via `state.recording_position()`. To obtain A's effects, use
`StructuralFrameState::from_snapshot` with A's entry snapshot and call
`working.record(&budget, render_a)`. Here `render_a` enters a normal render
with the working handle installed through `StructuralRender::frame_state`
and a template that sets the key to `inside`. To resolve B:

```rust
let resolved = StructuralFrameState::from_snapshot(&budget, &parent_checkpoint)?;
resolved.replay(&budget, &a_effects)?;
let b_frames = resolved.snapshot(&budget)?;
let frames = b_frames.as_frames();
let observed = frames.root_to_current().last().and_then(StructuralFrame::attribute);
assert!(matches!(observed, Some(ObservedAttribute::Text { value: "inside", .. })));
assert_eq!(compose_b_key(&frames), "base-inside");
```

`compose_b_key` is the host's native composer with B's base fixed to `base`.
Assert that the provisional B snapshot did not already contain `inside` and
that replay gets the same corrected result. No private operation enum, state
mutation, synthetic template callback or live borrow is needed to read the
resolved key. With parent operations between A and B, replay their tape slice
after A's effects and before taking B's snapshot.

## Work and failure accounting

Apply the work charges to the **effective active** WP63 budget so local ceilings and the
optional atomic shared allowance apply. Existing base node/expression, iteration,
expansion and output charges remain. Skip marker dispatch work when disabled or lexically excluded. Skip event
dispatch work when the corresponding capability is off. An enabled render may bypass read-only, projected-component and row-output
shortcuts unless the shortcut executes the identical structural plan and debits; never
let an optimized component warmup or cached row bypass an event.

| Operation | Exact charge site |
| --- | --- |
| Open, normal close, taken-exit close | One dispatch unit plus marker UTF-8 byte length for the copy, immediately before calling the existing metered writer at that span. The writer debits normal output bytes before append. No unmetered side channel, advance reservation or second structural dispatch when a capture is forwarded. |
| Each loop event | One unit before changing frame state or delivering the corresponding event, even without a sink. Iteration charge stays before iteration-start. No host call during error cleanup. |
| Effective bag lookup | Before probing, including a miss, debit one unit plus the selector's UTF-8 byte length. Precompute its hash only if compatible with the bag's existing hasher. Use the ordinary lookup, not a bag scan or a new allocation. A miss does not debit event or retained-copy work. |
| Evaluated attribute | One unit at the completed ordinary value or effective bag lookup hit, before replacing the current frame and delivering the event. Borrow the evaluated hook value for delivery. Charge every executed native-equivalent key-hook expression through normal evaluation. Before construction or copy, debit bytes appended to the key recipe accumulator and bytes plus entries/nodes visited for retained facts, using WP63's bounded owned-copy path for nested bag values. Never scan or copy the output buffer or the rest of the tag/bag. Ordinary output byte charging is unchanged. |
| Recorded and replayed effects | Before retaining each executed effect, debit its operation and any payload bytes/entries copied. Bound cumulative recording by WP63. Before replaying each operation debit the normal hook work and retained-copy charges, even without an observer. Retained payloads may be shared immutably. No output charge for replay itself. |
| Mount identity and callback snapshot | Borrow the ordinal/name with no scan or new dispatch. If a callback needs a shallow snapshot, debit the frame count before copying entries, share immutable payloads, and keep it only for that callback. Charge owned collector snapshots and working frame copies by visited frame count and copied payload bytes/entries. Snapshot access and event delivery borrow the already available data. |
| Bag-method registry probe | If a native bag reaches extension lookup and the active registry is nonempty, debit one unit plus the full method name's UTF-8 byte length before probing, on a hit or miss. Use hash lookup, not a linear name scan. An empty registry takes the existing path without an added debit. |
| Registered bag method | In addition to its registry probe, one dispatch unit once a registered method is selected on a native bag, after eager arguments are evaluated and before argument validation/callback entry. Do not double debit expression dispatch. For `render_entry`, debit validation/serialization work by visited entries and bytes before construction/copy, bounded by the current remaining output. Writing the result to a template uses the normal output meter. |

Errors keep the nearest original span (open/close/exit, loop transition, authored
attribute or call expression) and existing view/component chain. Failed debits do not
invoke the callback or write the affected marker. Already completed debits, writes
within their existing capture boundaries, stack pushes and once claims are not rolled
back. A failed marker write or effect debit aborts the affected output path.
Do not publish an unsuccessful capture or replay a failed recording. State
cleanup at request end never invokes callbacks or consumes the remaining work
allowance. An ordinal/counter overflow is a spanned limit error, never a wrap.
Host event sinks are trusted Rust observers and must not panic. WP63 does not meter
arbitrary host CPU, allocations or side effects.

## Native attribute-bag methods

Reserve all native bag method names and universal evaluator operations (including the
reserved `parse` spelling), independent of arity. Reject duplicate or invalid extension
names at builder registration, before mutating the extension table. Share the reserved
name inventory with native methods and checker dispatch. Consult the extension only on
the engine's native bag, never on a map, a matching string type name or a non-bag object.
Preserve existing native dispatch including its error for bad built-in arguments.

Native bags carry **no** method table. At method evaluation, downcast through the
existing native-bag path and consult only the active environment's registry and
effective evaluator allowance. Preserve the existing eager argument evaluation,
then debit the probe before lookup. Native methods do not probe the extension
registry. A failed debit stops before lookup and cannot invoke the handler or
fall through to an unknown-method error. The same applies to filtered, merged
and forwarded bags. If A and B register the same name and a bag from A reaches B, B invokes its
handler, never A's. If B has no registration, report the ordinary unknown-method
error. There is no fallback to a former environment, to a receiver budget or to an
extension dispatched through `Object::method` outside evaluation. Do not re-evaluate arguments, pass executable
closures to the host, or mutate the borrowed bag. Validate runtime argument count and reject
closures, labels and type arguments under the existing value-argument convention. Concrete
argument decoding remains the callback's responsibility, just as for typed helpers.
Propagate callback errors through the normal evaluator span/chain without fallback.

The result is an ordinary `Value`, with exactly its existing trust semantics. A string is
escaped and is rejected by a raw echo, and an object does not become trusted by virtue
of coming from a bag. A host that needs forwarding can explicitly use `render_entry`
to obtain a validated, escaped, bounded single entry through the existing attribute-bag
serializer (no extra runtime HTML parser). The host may return explicitly trusted HTML
or put the already encoded bytes in an object with the existing explicit trust contract,
and keep separate text and typed accessors. It must not pass unencoded input through that
contract. The helper does not expose a native template bag constructor. For inputs, reuse existing component
bag forwarding, including its type and name validation. A custom result object is not
a native spreadable bag. A public native constructor is deferred.

## Native differential acceptance gate

Run the consumer harness against native Livewire 4.4.11 before accepting
either capability. Compare exact marker output bytes and the **ordered sequence
of mount-entry calls**, including duplicate keys. Record at entry, before keyed
stores or the memo can overwrite an occurrence. Compare that sequence separately
for native, discovery and replay, using saved mount entries for a skipped replay
subtree. Then compare memo contents and child reuse/identity across updates as
separate assertions. Use the same source-identity bytes for native base
construction and a fresh compiler sequence for each fixture. Do not rewrite
suffixes or normalize the generated keys. Compare failures as well as successful
results. Keep protocol fixtures in Oxwire.

Retain all key fixtures above and the round 3–7 cases as named seeds. The
short names below identify the input shapes, with native expectations
recorded in the harness, not a separate table of engine exceptions.

| Seed | Required coverage |
| --- | --- |
| Two keyed rows and a child mount | Escaped wrapper key and following row, discovery and replay. |
| Whole script loop, opener-only split, closer-only split, both ends split | Mounts inside and after the loops. Include flag toggles, zero rows, repeated sites and the script-split keyed row reorder. |
| Forelse populated, empty, missing or excluded bare empty | Native arm hooks, later child key, and the excluded-empty insertion update. For a syntax-only native error record it as such rather than inventing a key. |
| Includes of split loops | Two different loops including the same mount partial, and two includes of the same partial containing a split loop. Keep the second seed's native `base-0-0` and `base-0-0-0-0` observations. |
| Exit through unpaired loop, nested continue, two-level switch break | Key-hook skips, depths and subsequent mounts. Compare marker bytes including skipped or repeated closes. |
| Nested child changes sibling key | Use Oxwire's actual B′ collector. A sets the wrapper key to `inside` and B is unkeyed. Collect B before A expands and vary async completion order. Compare B's resolved `base-inside` against native at B's mount entry. Verify both same-request passes, and a variant with a parent tail reset between A and B. |
| Rendered hook reads descendant key | Prepare B concurrently. B's `rendered` saves C's root key from its HTML argument. Resolve all B descendants before delivering the argument. Assert the saved value equals C's final published root key, the hook ran exactly once across discovery and B′, and the saved value survives dehydration. |
| Update reuses A, renders B | First request renders A and B. On update reuse A as a stub and render B. Compare B's resolved key to native at mount entry. No prior-request A delta is applied. Test same-request B′ playback of the effects of children that actually rendered on that update separately. |
| Selected mount's own key, keyed panel slot kept or discarded | Explicit sibling key, pre-slot bag hook, default and named slots. |
| Tag and text quirks | Whitespace in end tag, literal parenthesis, raw/protected text, free-text key spellings, quoted/unquoted values, repeated exact spellings and single-quote capture. |

Generate combinations of loops, forelse/empty, break/continue, conditionals,
script/style ranges splitting boundaries, repeated and nested includes,
components and slots. Reorder and insert keyed rows across updates. Compare
every generated case against native, including keys in discovery and replay.
Keep minimized failing combinations as additional seeds.

**Native marker byte seeds.** Re-ran the same CLI harness on 4.4.11 with one
row, a true stop condition and a trusted echo containing a list-item closer.
O and C stand for the full native opener and closer, and concatenation adds
no whitespace. Pin these bytes, not a browser repair or reserialization.

| Seed | Native bytes inside the root |
| --- | --- |
| `<ul>@foreach($rows as $row)<li>A@break </li>@endforeach</ul>` | `<ul>` O `"<li>A@break </li>"` C `</ul>` |
| Same with `A @break` | `<ul>` O `"<li>A "` C C `</ul>` |
| Trusted echo writes the literal list-item closer before the taken break | `<ul>` O `"<li>A </li>"` C C `</ul>` |
| Round 4 orphan, eligible foreach opener with closer in script | O `<script></script>` |
| Round 5 orphan seed, foreach opens in an authored tag and an eligible conditional breaks | `"<div >"` O C C `<span>A</span></div>` |

The trusted echo changes where DOM parents end up, never the compiled writes.
Reuse these source seeds for sibling-append updates through the native client.
An upstream orphan can hit the client's existing null-end append path. Record
that outcome as an upstream limitation, not a reason to emit different bytes.
[Block discovery][client-discovery] · [Block append][client-append]

## Verification and delivery

1. **Markers and shared walk.** Compare exact bytes for each opted-in structure, zero
   iterations, empty/untaken branches, nested conditions, boolean and numeric exits,
   switch break/fallthrough, native write order across skipped boundaries, and CRLF/whitespace. Check single/double/unquoted
   tags and quoted `>`, conditional attributes, escaped directives and protected
   spans. Run the five lexical tag/protected fixtures above, including the marker
   after the unclosed verbatim payload. A callee containing an unclosed textarea
   does not suppress later lexical markers in its caller. An untaken conditional
   around an echo still emits the pair, independent of the value's trust. Test
   valid complete comments and reject wrong delimiters, internal `--`, premature
   closures, tags, multiple comments and exterior bytes. Plain text never emits
   markers. Pin the parsed conditional `@if(true)X@endif` to exactly `X`.
   Use `@if(true){{ "X" }}@endif` as the raw source fixture so the existing Blade
   word-boundary rule recognizes the closer. Reproduce the capture
   yielded into an attribute without relocating or suppressing its compiled writes.
   Exercise unchanged forwarding, region completion and metered
   writer/work exhaustion at opener, closer and taken-exit writes. Verify baseline conformance bytes
   with no registration and with flags off. This PR adds the planner and marker part of
   the public registration without a placeholder smart-key API that does nothing.
2. **Smart keys on the same walk and registration.** Pass the native differential
   acceptance gate above. Also test cache identity and reuse, site ordinals,
   immutable snapshots, and budget exhaustion before each hook or bag lookup.
   On one worker, run two requests through the actual `RecordedView` discovery
   conversion path. Next to this test require a compile-time
   `assert_send::<RecordedView>()` and keep the existing deferred-conversion
   test using `Arc<Mutex<RecordedView>>`. In request 1, discovery sees the
   extension and B′ replay
   reproduces its keys on a fresh handle. In request 2, assert the initial frames
   contain no request 1 effects. Also verify a same-name unrelated view cannot
   consume the attachment intended for the recorded invocation.
   Check equivalent optimized and reference paths, error recovery, and
   no additional key work when the capability is disabled.
3. **Attribute-bag method registration.** Separate PR, no compile-plan dependency.
   Test duplicate/reserved names (both registration orders), bad arity and closures,
   wrong receiver, absent signature, return method typing, chain preservation through
   filtering/merging and actual component forwarding. Verify escaped string vs explicit
   encoded entry, flag/null/empty and unsafe quotes/names, bounded serialization, method
   errors with spans and suppressed callbacks on exhausted work. Pass a native bag
   from A into B when both register the same name and verify only B's callback runs
   under B's allowance. Repeat with no registration in B and assert unknown-method.
   With one long registered name and a same-length absent name, place the
   allowance just below the pre-probe debit and assert a work limit on both
   calls, before lookup or callback. With enough for the probe, assert ordinary
   unknown-method for the miss and the separately charged dispatch for the hit.
   With no registry, assert unchanged work at the exact baseline threshold for
   native bag operations and an unchanged unknown-method path. Verify cache
   reuse across different runtime method tables and no stock behavior change.

This note and its index are the only changes in the design PR. No implementation or
migration-preset changes ship from it.

[work]: https://github.com/bowerbird-si/oxblade/pull/83
[state]: wp57-shared-render-state.md
[budget]: wp62-shared-budget.md
[selected]: https://github.com/bowerbird-si/oxblade/blob/be09aa9f75e39a97532df0ea6917f52417fed9ec/design/decisions/wp65.md

[morph]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportMorphAwareBladeCompilation/SupportMorphAwareBladeCompilation.php#L70
[morph-ranges]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportMorphAwareBladeCompilation/SupportMorphAwareBladeCompilation.php#L424
[blade-compiler]: https://github.com/laravel/framework/blob/v13.39.0/src/Illuminate/View/Compilers/BladeCompiler.php#L285
[keys]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportCompiledWireKeys/SupportCompiledWireKeys.php#L46
[key-runtime]: https://github.com/livewire/livewire/blob/v4.4.11/src/Features/SupportCompiledWireKeys/SupportCompiledWireKeys.php#L149
[mount-tags]: https://github.com/livewire/livewire/blob/v4.4.11/src/Mechanisms/CompileLivewireTags/LivewireTagPrecompiler.php#L54
[consumer]: https://github.com/bowerbird-si/oxwire/pull/41

[client-discovery]: https://github.com/livewire/livewire/blob/v4.4.11/dist/livewire.esm.js#L10460
[client-append]: https://github.com/livewire/livewire/blob/v4.4.11/dist/livewire.esm.js#L10624

[collector]: https://github.com/bowerbird-si/oxwire/pull/41
[replay-order]: https://github.com/bowerbird-si/oxwire/blob/main/design/decisions/0011-laravel-stack-order.md
