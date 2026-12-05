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
None of these features changes stock Blade output when unregistered.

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
    pub fn observe<F>(self, sink: F) -> Self
    where F: for<'r> Fn(StructuralEvent<'r>) + Send + Sync + 'static;
}

pub struct MountSite<'r> { /* private */ }
impl<'r> MountSite<'r> {
    pub fn ordinal(&self) -> u32;
    pub fn source_identity(&self) -> &'r str;
}

pub struct LoopSite<'r> { /* private */ }
impl<'r> LoopSite<'r> {
    pub fn ordinal(&self) -> u32;
    pub fn source_identity(&self) -> &'r str;
}

pub struct StructuralFrames<'r> { /* private */ }
impl<'r> StructuralFrames<'r> {
    pub fn root_to_current(&self) -> &'r [StructuralFrame];
}
pub struct StructuralFrame { /* private */ }
impl StructuralFrame {
    pub fn nested_loop_ordinal(&self) -> Option<usize>;
    pub fn iteration_index(&self) -> Option<usize>;
    pub fn isolated_loop_site(&self) -> Option<LoopSite<'_>>;
    pub fn attribute(&self) -> Option<ObservedAttribute<'_>>;
}

#[non_exhaustive]
pub enum ObservedAttribute<'r> {
    /// Evaluated authored text, with the original quote form.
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
pub enum LoopLeave { Exhausted, ForelseTransition, Break, ContinueToOuter, RegionComplete }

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
available at selected sites even with frames off. Frame interpretation is enabled only in
HTML mode, where the smart capability and the runtime frame flag are both set. The optional
sink gets no mutable context, budget, writer, or return channel. It may inspect data or record
its own trace. It cannot alter the engine's frame state, inject writes or redirect a branch.
Only existing directive and component callbacks turn these facts into rendered output.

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

**Lexical placement.** Use source spans, not what the destination buffer happens to
contain. A structure gets a marker plan only if **both** its opener and matching
closer are lexically outside authored tag interiors, paired script/style ranges,
and protected source. A protected or escaped directive has no executable token.
If either boundary is excluded, emit neither marker. An eligible pair is planned
even for an untaken branch. The plan controls **where a marker pair starts**.
Once opened, it must be closed in the successful output, even if a taken
transfer skips its lexical closer. A transfer never opens a pair or emits a
close for a structure that did not open. No runtime HTML state, branch-context joins, output proofs, or
callee summaries. Trusted or raw output, prior mounts, and previous rows
do not affect compiled sites. Plain-text mode still disables HTML instrumentation.

Reuse the lexer's existing protected ranges, component tag recognition and
quote/echo/tag-end helpers. At present they do not classify ordinary HTML
tag interiors or remember paired script/style ranges. Extend the existing tag
recognizer to emit private source-boundary facts for ordinary tag-shaped input
(including Blade component tags already represented by tokens), even with
component tags disabled. The same recognizer skips over quoted `>`, Blade
echo delimiters and directive arguments, and records the existing parser token
spans against those facts. Only recognized Blade argument/echo syntax can
shield a boundary via expression nesting. A literal `(` in a tag attribute
is just attribute text. The paired ranges used by markers
use ASCII-insensitive script/style names and accept HTML whitespace before
the closing tag's `>`. Do not treat iframe or textarea bodies as excluded HTML
states. Protected payloads do not end, start, or extend an exclusion range in
surrounding source. No additional HTML tokenizer or rendered-byte scan.

**Authored attribute facts.** Reuse the same tag-boundary facts to recognize the
host's exact, case-sensitive name on ordinary lexical tag shapes. Observe only
single- or double-quoted assignments with statically authored names and delimiters,
whose recipes consist of literals and existing Blade echo expressions. No bare
or unquoted ordinary assignments, names manufactured by output, or deferred
insertion recipes. Do not apply the marker-only script/style ranges to this plan.
An authored tag-shaped assignment in such a range can qualify. A lookalike
assignment in free text or protected source does not. Component bags instead
use their normal evaluated effective entry, including forwarded values and
non-string types. A selected prefix mount's own key stays a mount argument. Its bag is not
an attribute event source and cannot set the caller's frame.

For a static ordinary value, borrow the authored text between quotes. For an
interpolated value, use the same parsed expressions, evaluation and echo formatting
as normal rendering, including entity escaping for ordinary escaped echoes and
unchanged text for raw echoes. In the existing echo path, evaluate and format once.
Pass the formatted contributions to both the ordinary writer and a bounded
attribute value accumulator, not to an HTML parser. Finish the value and publish
at the end of that authored occurrence before the next executable operation.
Borrow from the accumulator or static text, never from rendered output. No extra
entity decoding, conversion, trust gate, duplicate formatting, or second
evaluation. Trust affects normal echo formatting, never site eligibility.
`Text` describes the evaluated authored recipe, not an assertion about
where a browser would place a delimiter after raw output. Preserve empty text,
source order of distinct occurrences, and the original quote form as a source
fact, not as a key policy. Ordinary rendering continues to
use its existing writer and error paths. A failed evaluation publishes nothing.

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
the authored value contains an echo. The generic API reports only authored
assignments, once per executing occurrence, and preserves quote form and the
evaluated recipe. We use the evaluated value for both quote forms. Neither
oxblade nor its consumer needs to reproduce an accidental empty key. The engine
does not copy regex false positives or evaluate a Rust expression twice to
imitate PHP injecting a separate assignment.
Unquoted assignments are not selected by either compiler. [Key precompiler][keys]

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
original AST once, including all authored echo and bound expressions in their existing
scopes. Instrumentation has no new symbols, expression types or application callback work.
Register bag signatures on the checker's native attributes receiver via
`Environment::configure_checker` (including Laravel's `blade:check`). Check arity,
ordered eager argument types and return type via the existing `Signature` machinery;
no type arguments or closures. A returned object describes its own type and method
signatures through existing checker registrations. Built-in chain methods still
produce the attributes receiver type. An absent extension follows the normal
unknown-method diagnostic, and a checked runtime bag method never executes during checking.

## Loop frames and automatic keys

Frame tracking is independent of the marker flag and follows the original lexical
boundary classification, not the output writer. It begins with an empty root.
The loop opener's actual execution increments the enclosing ordinal only in the
first of these two modes:

- **Upstream mode, both boundaries eligible.** Use the Livewire loop hooks in
  the same execution order. On enter, increment the current frame's nested-loop
  ordinal (unset becomes zero), push it and start an empty child. Start an
  iteration after the iteration limit and loop binding succeed. Increment the
  index from unset to zero, then by one. On an executed normal tail clear the child's
  attribute and nested-loop ordinal but keep its index. Continue skips that tail.
  Pop only when the upstream close hook would execute. For foreach, for and while
  this is the matching closer, including a locally consumed break. A transfer
  that jumps over an inner close hook does not synthesize a key-frame pop there.
  Closing a hook pops the top frame, even if an earlier transfer left a frame
  on it. For forelse with a bare `@empty`, the executed empty arm pops before
  its body and a populated execution does not pop there. Preserve that
  observable suffix, even though marker unwinding is balanced separately.
  Rust-only forms with no corresponding PHP program, such as a forelse without
  the empty token, use balanced frames and their actual closer. Do not promise
  that a later child's key stays fixed when toggling an upstream-mode loop.
  Entering an empty upstream-mode loop still advances the enclosing ordinal.
- **Isolated mode, either boundary excluded.** Enter a local frame for actual
  execution without touching the parent, including when there are zero rows.
  Advance the local iteration index normally. Track authored attributes and
  nested-loop facts locally, then restore the unchanged parent on all exits.
  Discard any upstream-mode frames retained inside that isolation scope. An
  isolated forelse keeps its local scope through an executed empty arm, with
  no iteration index in that arm, and restores the parent afterward. The outside
  frame is identical whether the isolated loop ran or not.

The compiler assigns each loop opener a zero-based ordinal in deterministic
opener order, separate from mount ordinals, within its defining program. Use
the same logical source identity and prepared-source revision rules as for
mounts. Reuse its identity in standalone regions. The ordinal is not affected
by branch choice, cache hits or environment flags. An isolated frame exposes
this borrowed identity through `isolated_loop_site()`; an ordinary frame
returns `None`. Includes and caller-side slots inherit the live frame path,
including enclosing isolated sites from another source. No source path copy or
key creation is needed for events.

Loop events report the associated state after the hook. Enter, iteration-start
and normal-tail report the loop opener. Ordinary leave reports the closing
hook's span (the closer or the bare empty token). An isolated scope left by a
non-local transfer reports its own loop opener and restores its saved parent.
For isolated forelse, report the empty transition before its empty body with
the local identity still active, then leave at the closer when the scope pops.
If that arm is skipped, leave once at the closer. Early region completion,
errors and discarded captures restore any enclosing isolation checkpoint without
publishing phantom upstream hook events. Pending compatibility frames are
render-local and cannot outlive a render. This is separate from the obligations
to close output markers and unwind ordinary engine control flow.

### Consumer key encoding

A host without isolated frames uses its existing upstream-shaped automatic key,
including the existing precedence of authored attribute over iteration index
and the enclosing ordinal. An explicit mount key keeps its normal precedence.
For this consumer, when any active frame is isolated, generate the following
automatic key instead. This is a **host format**, not engine markup or an
oxblade naming policy.

```text
iso-v1:<hex(mount-base)>:<frame>/<frame>/...
ordinary frame  = u:<key>:<index>:<count>
isolated frame  = i:<hex(source-identity)>:<loop-ordinal>:<key>:<index>:<count>
key             = n | k<hex(evaluated-key-text)>
index, count    = n | <unsigned decimal with no leading zeroes>
```

List frames root first through the current frame. The loop ordinal is unsigned
decimal with no leading zeroes. Hex is lowercase over UTF-8 bytes with no
prefix. Apply the consumer's existing attribute-to-key conversion and preserve
the difference between a missing key (`n`) and an authored empty key (`k`).
Encode the iteration index even when a key field is present in isolated mode.
All delimiters are outside the field alphabets, so two different isolated
sites or different indices encode differently, including an included mount
with the same mount base. The `iso-v1:` namespace is disjoint from the
consumer's upstream-shaped generated keys. Explicit duplicate keys remain a
host/author concern. Encode the final key for HTML in the existing writer,
separately from composing the key for the memo. Recompute the same frame path
on replay, and validate identity before reusing a child.

## Runtime order and isolation

- **Marker writes.** For a planned pair, write open before evaluating the structure
  and close at its normal join. This wraps if, unless, error, isset, conditional
  empty, auth, guest, registered conditions, switch, foreach, forelse, for and
  while. Branch/case tokens and bare forelse `@empty` generate no writes.
  Zero entries and no selected branch still produce the pair. Every opener the
  engine writes has exactly one close in the successful output, in the same
  buffer and in reverse nesting order. Keep the pending close in the wrapper
  that wrote the opener rather than inserting a fixed close at the directive
  that initiates a transfer.
- **Marker unwinding.** Evaluate and validate the exit first. A false conditional
  exit does not unwind. As a taken transfer propagates, each instrumented wrapper
  it abandons writes its pending close to its own buffer before passing control
  outward. Close every skipped wrapper up to the actual transfer boundary, even
  if that loop or switch has no pair or the exit token could not introduce a
  marker on its own. A break target finishes and closes its pair once, consuming
  the transfer as usual. A same-loop continue keeps the target loop's pair open
  and closes only the exited wrappers inside it. A continue to an outer loop
  closes the intervening wrappers and leaves the target open until its normal
  end. Respect the engine's existing switch/loop depth rules. No duplicate
  close at the join and no speculative extra close for an unpaired loop.
  Successful early region completion also closes abandoned wrappers before
  publishing their output. When an error prevents completion, do not publish
  a partially closed capture as successful output. This balance guarantee is
  for engine-written structural pairs, not comments emitted by host code or
  recovery from a failed writer.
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
- **Regions and replay.** Inline region execution shares enclosing live frames. A
  selected standalone region, separate nested render or recipe replay starts a fresh
  root with that render's explicit options. Neither [WP57's shared render state][state]
  nor [WP62's shared budget][budget] owns or transports live frames. Separate async
  children never mutate caller state. The host can copy identity facts it needs within
  the callback and supply its own ambient key prefix. Reopen using existing region
  origin/source/config checks ([WP43](wp43.md), [WP65][selected]). Never run the caller
  or synthesize entry events for lexical ancestors skipped by a selected region. Region
  completion restores any exited isolation scope without normal tails and closes only
  marker pairs that actually opened.
  A replay that actually executes a template recomputes facts and events; forwarding
  prepared bytes does not. Use [WP60](wp60.md) and WP64's invocation-bound replay, not
  a trace cache. The consumer must reuse equivalent flags/input and reject a prepared
  mount identity mismatch; oxblade never mounts a child to repair it.

## Work and failure accounting

Apply the work charges to the **effective active** WP63 budget so local ceilings and the
optional atomic shared allowance apply. Existing base node/expression, iteration,
expansion and output charges remain. Skip marker dispatch work when disabled or lexically excluded. Skip event
dispatch work when the corresponding capability is off. An enabled render may bypass read-only, projected-component and row-output
shortcuts unless the shortcut executes the identical structural plan and debits; never
let an optimized component warmup or cached row bypass an event.

| Operation | Exact charge site |
| --- | --- |
| Open, normal close, unwound close | One dispatch unit plus marker UTF-8 byte length for the copy, immediately before calling the existing metered writer at that span. The writer debits normal output bytes before append. Charge every unwound close separately if a transfer leaves several wrappers. No unmetered side channel, advance reservation or second structural dispatch when a capture is forwarded. |
| Each loop event | One unit before changing frame state or delivering the corresponding event, even without a sink. Iteration charge stays before iteration-start. No host call during error cleanup. |
| Effective bag lookup | Before probing, including a miss, debit one unit plus the selector's UTF-8 byte length. Precompute its hash only if compatible with the bag's existing hasher. Use the ordinary lookup, not a bag scan or a new allocation. A miss does not debit event or retained-copy work. |
| Evaluated attribute | One unit at the completed ordinary value or effective bag lookup hit, before replacing the current frame and delivering the event. Borrow the evaluated attribute for delivery. Before construction or copy, debit bytes appended to the ordinary key accumulator and bytes plus entries/nodes visited for retained facts, using WP63's bounded owned-copy path for nested bag values. Never scan or copy the output buffer or the rest of the tag/bag. Ordinary output byte charging is unchanged. |
| Mount identity and callback snapshot | Borrow the ordinal/name with no scan or new dispatch. If a callback needs a shallow snapshot, debit the frame count before copying entries, share immutable payloads, and keep it only for that callback. Snapshot access and event delivery borrow the already available data. |
| Bag-method registry probe | If a native bag reaches extension lookup and the active registry is nonempty, debit one unit plus the full method name's UTF-8 byte length before probing, on a hit or miss. Use hash lookup, not a linear name scan. An empty registry takes the existing path without an added debit. |
| Registered bag method | In addition to its registry probe, one dispatch unit once a registered method is selected on a native bag, after eager arguments are evaluated and before argument validation/callback entry. Do not double debit expression dispatch. For `render_entry`, debit validation/serialization work by visited entries and bytes before construction/copy, bounded by the current remaining output. Writing the result to a template uses the normal output meter. |

Errors keep the nearest original span (open/close/exit, loop transition, authored
attribute or call expression) and existing view/component chain. Failed debits do not
invoke the callback or write the affected marker. Already completed debits, writes
within their existing capture boundaries, stack pushes and once claims are not rolled
back. A failed close aborts that output path and no enclosing callback receives
an incomplete marked capture as a successful body. On an error restore the frame stack to the invocation checkpoint, discarding
unfinished attribute and capture state without emitting cleanup events. For recoverable
nested body errors restore the pre-entry active frame facts before returning to the
handler. Take the recoverable checkpoint before entry, charging one unit per copied
frame and sharing immutable payloads. Do not retain checkpoints for finished bodies. A successful body preserves its completed frame updates. Cleanup itself
cannot fail or consume the remaining work allowance. An internal ordinal/counter
overflow is a spanned limit error, never wrapping or silently reusing an identity.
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

## Exact trace fixtures

Use host marker strings `O = "<!--open-->"` and `C = "<!--close-->"`. The sequences
below concatenate the literal marker bytes without the spaces used for notation.
Use one row in each populated loop, a matching switch case, and no literal
whitespace between directives. `F` and `G` label the outer and inner loop opener
spans, `EndF` the outer closer, and `AtBreak` the transfer directive. The trace
lists the order of writes and events, followed by the exact output.

| Template shape | Ordered writes and loop events | Output |
| --- | --- | --- |
| `@forelse` with no `@empty`, zero rows | O, Enter(F), Leave(Exhausted, EndF), C at EndF | `<!--open--><!--close-->` |
| Same, one row and body `<i></i>` | O, Enter(F), IterationStart(F), write `<i></i>`, NormalTail(F), Leave(Exhausted, EndF), C at EndF | `<!--open--><i></i><!--close-->` |
| Nested foreach, inner body `@break(2)` | O at F, Enter(F), IterationStart(F), O at G, Enter(G), IterationStart(G), C at AtBreak, Leave(Break, F), C at EndF | `<!--open--><!--open--><!--close--><!--close-->` |
| Foreach contains switch, matching case runs `@break(2)` | O at F, Enter(F), IterationStart(F), O at switch, C at AtBreak, Leave(Break, F), C at EndF | `<!--open--><!--open--><!--close--><!--close-->` |

The inner foreach or switch closes its own pair during propagation. The outer
foreach consumes the transfer and closes its pair once. This deliberately does
not reproduce an extra upstream exit close when no paired structure would be
left open. For example, an unconditionally taken switch break emits just O,
the body text, then C, not a second C. No exited iteration has a normal
tail. Assert snapshots as well as positions. In the nested foreach fixture
the inner key-frame closer is skipped. The outer closing hook pops the current
inner frame and reports the restored outer iteration (index zero, nested-loop
ordinal zero), just as the upstream key hooks do. Output closes are still
balanced independently.

## Compatibility decisions and fixtures

Mirror intentional author-visible behavior, not regex or lowering accidents.
These fixtures pin oxblade's outcome. In this table, `base` is the applicable
mount site's own deterministic base, `O`/`C` are the configured comments, and
`data-k` is a host-supplied selector. The consumer comparator maps opaque child
keys rather than requiring identical spelling. In cases where spelling differs,
check uniqueness and stable mount/update identity rather than reproducing a
stale frame or a non-attribute match. Marker differences below correct lexical
boundaries rather than depending on rendered output.

| Fixture | Required oxblade outcome |
| --- | --- |
| A foreach wholly inside `<script>`, then a mount outside | No markers. Frame events still follow execution. The outside mount uses `base`, matching Livewire. The loop cannot advance the root's ordinal. |
| `<script>@foreach(rows as row)</script>@endforeach` followed by a mount, one row | Excluded opener, eligible closer. No markers. Enter, IterationStart, NormalTail and Leave(Exhausted). The outside mount uses `base`. |
| `@foreach(rows as row)<script>@endforeach</script>` followed by a mount, one row | Eligible opener, excluded closer. No markers. Enter, IterationStart, NormalTail and Leave(Exhausted). The outside mount uses `base`. |
| `<script>@foreach(rows as row)</script>`, a selected child mount, then `<script>@endforeach</script>`, two rows | Neither loop boundary emits markers. Both mounts execute the same compiled site. The trace has Enter, then IterationStart(0), Mount with isolated index 0, NormalTail, IterationStart(1), Mount with isolated index 1, NormalTail, then Leave(Exhausted). For source `view`, loop ordinal 0 and base `base`, the exact keys are `iso-v1:62617365:u:n:n:n/i:76696577:0:n:0:n` and `iso-v1:62617365:u:n:n:n/i:76696577:0:n:1:n`. Assert the same keys in replay. |
| `<script>@if(flag) @foreach(rows as row) @endforeach @endif</script>` followed by a selected mount | Mount with `flag=false`, then update to `true` with zero rows and again with populated rows. Outside key remains `base` and the same child ID and state survive. Also check that an already-set outer ordinal or attribute survives an isolated loop unchanged. |
| An eligible conditional breaks inside a foreach whose opener lies in an authored tag | Only the conditional writes a pair. With `stop=true`, its open and unwind close both precede the following sibling. No close is generated for the unpaired loop. |
| Two nested eligible conditionals take a same-loop continue | Close both conditionals inside-out exactly once at the transfer. Keep the loop open until its normal join. With one row and no body text, the marker sequence is O O O C C C. |
| A mixed-boundary loop inside `@if(flag)`, then a child outside that conditional | Toggle from absent to executed with zero rows and then with rows. The child's key stays `base` and its ID and state survive. The loop is isolated in all executions. |
| Two different isolated loops in source `view`, each including the same partial with a selected mount, one row each | The mount in the partial has the same base `base` both times. The expected keys are `iso-v1:62617365:u:n:n:n/i:76696577:0:n:0:n` and `iso-v1:62617365:u:n:n:n/i:76696577:1:n:0:n`. Require distinct child IDs and the same two IDs on replay. A mount outside both loops keeps its own bare base. |
| Eligible foreach under a conditional, then a child outside, with zero rows | With the flag off, the outside child uses `base`. With it on, the open and close hooks execute and the outside key is `base-0`, matching the PHP probe. |
| Eligible forelse with a bare `@empty`, two populated rows and then a mount outside | Two iterations and normal tails but no empty-arm close. Pin the native suffix `-0-1` on the outside key. |
| Same eligible forelse, zero rows, with mounts in the empty arm and after the loop | Enter, then Leave(ForelseTransition) before the empty arm. Both mounts use their own `base-0`. No iteration-start or normal-tail. |
| Selected mount A with explicit key `fixed`, then an unkeyed selected mount B | A uses `fixed`. Its bag contributes no caller event. B uses its own `base`, not `base-fixed`. |
| Non-mount panel with `data-k="panel"` around a selected mount in the slot | Panel's bag event precedes the slot child and the child uses `base-panel`. Assert the same event and key when the panel renders the slot and when it discards it. Run for an anonymous panel as well as a class panel. |
| `<script>@if(true)X @endif</script >@if(true)Y @endif` | `<script>X </script >` followed by O, `"Y "`, C. A whitespace-bearing close ends the paired range. The upstream range regex requires the exact closer and may instrument inside the script. |
| `<i data-x=( @if(true)hidden @endif>Y</i>@if(true)Z @endif` | `<i data-x=( hidden >Y</i>` followed by O, `"Z "`, C. The literal parenthesis neither ends the tag exclusion early nor extends it past `>`. The upstream delimiter heuristic can treat it as expression nesting. |
| Free text containing ` data-k="ghost" ` followed by a selected mount | Leave the text alone, publish no attribute event and use the mount's `base`. It is not an attribute, even if the upstream search matches the spelling. |
| A single-quoted authored `data-k='row-{{ value }}'` with `value` equal to `a&b` | Emit `Text` with `Single` quote form and `row-a&amp;b`, and use the evaluated suffix for the following mount, not the empty string caused by the upstream capture-group mismatch. |
| Two authored double-quoted assignments with identical spelling and a counted echo | Each occurrence emits one fact and evaluates its echo once. Do not reproduce global source replacement or redundant runtime evaluation. |

**Native list-break recording.** In the same CLI harness, with one row, the
exact authored list shape `<ul>@foreach($rows as $row)<li>A@break </li>@endforeach</ul>`
rendered `<ul>` O `"<li>A@break </li>"` C `</ul>`. Here O and C are the full
upstream comments defined for the PHP recordings above, with no added whitespace.
`A@break` is literal in this shape, not an executed break. Pin those exact
bytes using the authored word-boundary case and the registered O/C strings.
The close is an actual sibling of the opener, after the list item. Do not
reinterpret a word-adjacent literal as a transfer to reproduce the review's
hypothetical output.

As a control, adding a space before `@break` really took the break. Native
bytes were `<ul>` O `"<li>A "` C C `</ul>`. A true transfer over a literal
HTML end tag can therefore leave the markers under different DOM parents in
upstream too. WP66 balances the engine's own marker pairs, not authored tags
skipped by control flow. Do not infer closing tags or move marker bytes across
DOM parents. The separate append fixture exercises an abandoned **marker**
wrapper without requiring recovery of skipped authored HTML.

**Client append regression.** Livewire 4.4.11's morph client scans siblings for
a closing comment when it sees an opening one and constructs a `Block`.
`Block.appendChild` calls `this.endComment.before(child)` without a null check.
An orphan opener is not a tolerable opaque-key difference. In the consumer's
client fixture use two variants in a stable root. In the first, render the
eligible-opener/excluded-closer loop above, then append a sibling after the loop's
emitted markup. In the second, render
`<div @foreach(rows as row)>@if(stop)@break @endif @endforeach<span>A</span></div>`
with one row and `stop=true`, then append another span after the existing one
inside the same root. In both renders of the first variant there is no pair
for the loop. In both renders of the second, the conditional's O and unwind C
are both present before the first span, with no markers for the loop. In both
variants morph completes without an exception, the existing sibling keeps its
identity, and the new sibling appears exactly once. Keep the fixture
at the consumer's client boundary, not as browser behavior inferred from an
oxblade byte test. [Block discovery][client-discovery] · [Block append][client-append]

## Verification and delivery

1. **Markers and shared walk.** Compare exact bytes for each opted-in structure, zero
   iterations, empty/untaken branches, nested conditions, boolean and numeric exits,
   switch break/fallthrough, close order across skipped boundaries, and CRLF/whitespace. Check single/double/unquoted
   tags and quoted `>`, conditional attributes, escaped directives and protected
   spans. Run the five lexical tag/protected fixtures above, including the marker
   after the unclosed verbatim payload. A callee containing an unclosed textarea
   does not suppress later lexical markers in its caller. An untaken conditional
   around an echo still emits the pair, independent of the value's trust. Test
   valid complete comments and reject wrong delimiters, internal `--`, premature
   closures, tags, multiple comments and exterior bytes. Reproduce the capture
   yielded into an attribute without relocating or suppressing its compiled writes.
   Exercise unchanged forwarding, region completion and metered
   writer/work exhaustion on every marker path, including failure partway through unwinding several pairs. Verify baseline conformance bytes
   with no registration and with flags off. This PR adds the planner and marker part of
   the public registration without a placeholder smart-key API that does nothing.
2. **Smart keys on the same walk and registration.** Test cold/warm/shared cache parity,
   namespace/longest-prefix resolution and alias/class shadowing, paired slot postorder,
   explicit-key ordinals, expansions, included-source identity, independent flags and
   empty/unvisited branches. Probe event and mount order for all loops, zero entries,
   forelse transition, skipped normal tails, multi-level exits, switch transfer and error
   recovery, including the exact traces above. Require a two-row keyed wrapper
   with a host-produced mounted child on each row, in both discovery and replay.
   Assert matching mount identities in both passes, with the first escaped
   suffix `-0-row-a&amp;b` and second authored suffix `-0-row-c`, not an index
   fallback. Assert that quoted ordinary-string input `a&b` yields evaluated text
   `a&amp;b`; test static and dynamic quoted values, preserved quote form,
   quoted raw/trusted values and suppression of unquoted or free-text lookalikes.
   Test that script/style ranges gate markers but not executed loops or authored attribute recipes. In a
   section put a deferred `@parent` in a selected attribute immediately after a
   recognized occurrence of the same name. Only the neighbor publishes and no
   event appears at substitution. Check duplicates, dynamic-name exclusions
   and one evaluation with a counting helper. Assert shared and local budget
   exhaustion before an effective bag miss probes and no event/copy charge on a
   successful miss. Cover typed/null effective bags, prop filtering, forwarding,
   caller-side anonymous/class timing, discarded slots and slots twice echoed, lazy failure, independent region entry,
   nested render and discovery/replay. Assert budget failure before observer delivery and
   compare optimized paths to the instrumented evaluator. Keep any consuming protocol's
   differential fixtures in its own package, not in this API or tests.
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
