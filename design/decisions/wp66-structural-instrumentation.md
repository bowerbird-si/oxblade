# WP66 — Structural instrumentation and attribute-bag methods

2026-12-05. GIN-3088. The initial design targeted oxblade 0.3.4. PR 1 targets 0.3.5. Start implementation
after 0.3.3 ships. [WP63][work] is a prerequisite for the runtime work below, regardless
of which release first ships it.

Oxblade exposes marker writes, mount-site identities, key-frame facts and
runtime attribute-bag methods. Given equivalent inputs and the **same execution
order**, the marker writes and key facts used by the native composer match
Livewire 4.4.11. Oxblade does not choose the host's execution order or own its
protocol names. Unregistered renders retain stock Blade output and cost.
[Oxwire decision 0011][consumer] describes the consumer; its differential
harness lives in Oxwire.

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
    pub fn observe<F>(self, sink: F) -> Self
    where F: for<'r> Fn(StructuralEvent<'r>) + Send + Sync + 'static;
}

/// Created by the host once per request. Clones share local state.
#[derive(Clone, Default)]
pub struct StructuralFrameState { /* private */ }
impl StructuralFrameState {
    pub fn new() -> Self;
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

### Invocation-bound RecordedView attachment

Add the following to the Laravel adapter:

```rust
impl RecordedView {
    pub fn into_response_with_extension<T: 'static>(
        self, extension: T,
    ) -> laravel::http::Response;
}
```

Supply the typed value at conversion, not on the stored `RecordedView`,
`SharedBudget` or recipe. This preserves `RecordedView`'s 0.3.2 auto-traits,
including `Send`, and leaves ordinary `IntoResponse` unchanged. The first
matching engine invocation in the existing request-validated, exact-live-view
scope consumes it and attaches it to the effective local budget. If that
budget is shared-backed, attach it after creating the local handle, without
resetting or widening its limits. A different view or request cannot claim it.
Drop unclaimed values with the invocation scope. Any subsequent render of a
recorded recipe gets extensions only from the budget supplied to that call.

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
matching differs from HTML interpretation, the pinned precompiler decides
except for the expression masking described under PR 1 implementation boundaries.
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
`-0-row-c`. A separate call to `SupportCompiledWireKeys::compile`
confirmed the quoted, single-quote, unquoted, script-text and free-text
cases described above.

**Cross-renderer section observation.** In the same native CLI harness, the
parent yielded a section with fallback `missing`, synchronously mounted a
child that set the section to `from-child ` and yielded it, then yielded the
section again. With transport attributes stripped, Livewire 4.4.11 produced
`<main><span>missing</span><i> from-child </i><p>from-child </p></main>`.
Native shares the section across these component renders. This is an
observation, not a WP66 API change.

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

Oxblade supplies the frame facts. The host builds the final string, combining
the mount's compile base, loop key and any explicit key according to native
composition and precedence. Native `generateKey` appends the non-null key,
otherwise the set index, then the set count for each frame. Scalar conversion,
delimiters, null/empty handling and explicit mount-key precedence belong to
that composer, not the engine. Oxblade does not introduce an alternate key
namespace or deduplicate native facts. Duplicate-key diagnostics are outside
oxblade's model.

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
  and the existing pre-slot `with_attributes` step. For anonymous component tags,
  use the installed caller bag at the opener, without evaluating callee `@props`
  or a callee view ahead of the slot. Legacy component directives do not probe
  a bag. Callee prop extraction, defaults and later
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
  ([WP58](wp58.md), [WP59](wp59.md)). Inline directive, lazy block and component
  callbacks see a pre-dispatch snapshot, not an alias to the live frames.
  Lend metadata directly where possible. If a callback can re-enter rendering,
  shallow-copy the frame metadata and share immutable attribute payloads for
  that callback only. An inline mount directive can read its snapshot,
  synchronously render a child that changes the shared frames, and read the
  same original snapshot again. Later callbacks see the child's changes.
  No mutable frame reference is exposed. To share live frame state
  across nested synchronous render calls, forward the same request-owned
  handle on the active budget. Do not retain it across requests.
- **Sections and shared state.** `RenderState` shares stacks and once keys
  across render calls. Sections are renderer-local by default.
  `RenderState::with_shared_sections()` opts into sharing section definitions
  and yields between renderers that use that same state. WP66 works with
  both forms without changing their scope.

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
| Mount identity and callback snapshot | Borrow the ordinal/name with no scan or new dispatch. If a callback needs a shallow snapshot, debit the frame count before copying entries, share immutable payloads, and keep it only for that callback. Snapshot access and event delivery borrow the already available data. |
| Bag-method registry probe | If a native bag reaches extension lookup and the active registry is nonempty, debit one unit plus the full method name's UTF-8 byte length before probing, on a hit or miss. Use hash lookup, not a linear name scan. An empty registry takes the existing path without an added debit. |
| Registered bag method | In addition to its registry probe, one dispatch unit once a registered method is selected on a native bag, after eager arguments are evaluated and before argument validation/callback entry. Do not double debit expression dispatch. For `render_entry`, debit validation/serialization work by visited entries and bytes before construction/copy, bounded by the current remaining output. Writing the result to a template uses the normal output meter. |

Errors keep the nearest original span (open/close/exit, loop transition, authored
attribute or call expression) and existing view/component chain. Failed debits do not
invoke the callback or write the affected marker. Already completed debits, writes
within their existing capture boundaries, stack pushes and once claims are not rolled
back. A failed marker write or effect debit aborts the affected output path.
Do not publish an unsuccessful capture or partial response. State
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

## Native byte examples

**Native marker recording.** Re-ran the same CLI harness on 4.4.11 with one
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
An upstream orphan can hit the client's existing null-end append path.
That limitation does not change the marker bytes oxblade writes.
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
2. **Smart keys on the same walk and registration.** Verify native facts with
   the same execution order, cache reuse, source identity and ordinals.
   Test read-only snapshots, disabled hooks, and metering before a hook or bag
   lookup. Forward the same handle through nested synchronous renders and
   assert the caller sees the child's new frame facts. Test that section
   yields see definitions in one renderer but not in a separate renderer
   on the same `RenderState`. Run two requests on one worker through the
   invocation-bound attachment and confirm no extensions or frames cross
   requests. Keep the existing deferred-conversion test and a compile-time
   `Send` assertion for `RecordedView`.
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
[consumer]: https://github.com/bowerbird-si/oxwire/blob/main/design/decisions/0011-laravel-stack-order.md

[client-discovery]: https://github.com/livewire/livewire/blob/v4.4.11/dist/livewire.esm.js#L10460
[client-append]: https://github.com/livewire/livewire/blob/v4.4.11/dist/livewire.esm.js#L10624

## PR 1 implementation boundaries

The shared compile walk consumes the parser's actual matching tokens. The runtime
plan is keyed by occurrence spans in the prepared template, including region
nodes shared with standalone entries. Generated expansions have distinct
prepared coordinates even when they share one diagnostic origin. A renderer
entering a shared body uses the defining program to resolve placements.
Marker settings partition the loader cache. The request flag does not. Static
checking does not compile marker placements.

Placement follows Livewire's paired script/style ranges and its lexical tag
boundary check. For a known opener or closer, Livewire rejects a following
ASCII letter but can match a digit or underscore suffix. Oxblade also records
these sites on literal spellings without executing them. The early-exit
instrumentation is case-sensitive, even though Blade executes the exit itself
case-insensitively. Rust expressions are not searched for additional sites.
Before matching, prepare each authored source chunk independently of the
stock lexer. Blade stores verbatim blocks first and PHP blocks second, writes
the numbered raw placeholders, removes Blade comments, then lowers component
and slot tags. The standalone corpus resolves component tags as anonymous
without booting upstream apps. Oxblade treats its own block-form `@code` as
opaque, like a PHP block. The projection ledger maps surviving bytes back to
authored positions. Injected placeholder or lowering bytes have no executable
identity. An extra `@` escapes a spelling
only when the first `@` can start the match. If Blade compiles an earlier
spelling than the one the precompiler discovers, Oxblade may keep the marker
at the corresponding literal occurrence. It does not print an executable
directive as Blade source, move literal content across execution boundaries,
or apply marker-induced escape changes. Generated chunks keep their
independently lexed directive boundaries.

Livewire balances a lazy match against the subject as rewritten by later
matches. The planner retains the resulting insertions and replacements in
application order, with authored anchors and byte ranges before and after each
splice. A suffix on a literal argument and a suffix on its enclosing statement
can both survive. The native oracle traces the same splice records and
checks the entire ledger against the port, including the closing-tag boundary.
A directive such as `@class` can end in a literal quote rather than a PHP close
tag, so it does not consume the following stock newline.

The token-sequence exclusion is a change in which directive occurrences
Blade compiles. The differential applies the pinned precompiler and follows
Blade's actual replacement cursor in the stock and instrumented forms.
It compares the full ordered directive sequence and maps each occurrence to
the stock prepared source, including escapes and order relative to executable
expressions. Replacing an occurrence with an identical spelling in another
position is still a difference. The detector does not use rendered output.
The separate capture-suppression exclusion covers native marker sites under
a capture boundary and is reported independently per project.

Oxblade keeps its markers-off compile result, execution and callback order.
If the markers-off compile fails, the enabled render reports the same error.
No callback runs and there is no output.

- Skipped branch. For `X@if(false){{ 'Y' }}|@if(false)Z @endif`, native with
  markers off gives `X`, native with markers on gives `X@if(false)Y|«»`, and
  oxblade with markers on gives `X»`. Replacing the literal with
  `{{ $probe() }}` invokes the callback once natively with markers on and zero
  times in oxblade.
- Taken branch. For `X@if($test()){{ $probe() }}|@if($test())Z @endif`, the
  condition always returns true and the probe echoes the call order so far.
  Oxblade's probe sees `TP` (test, then probe), as in native with markers off.
  Livewire with markers on echoes `P`: it runs the probe first and calls the
  test afterward (final order `PT`).
- Relocated closer. For `@if(false)X@endif|{{ $probe() }} @endif Z`, native
  with markers off gives ` Z` and calls the probe zero times. Native with
  markers on gives `«|outside @endif» Z` and calls the probe once, because
  the suffix interrupts the later closer's trailing space and Blade compiles
  the earlier closer. Oxblade with markers on gives `«» Z` and calls the
  probe zero times.

- Escaped closer. For `@if(true){{ $probe() }}@endif@@endif {{--c--}} (x)`,
  marker-free Blade compiles a second real closer and rejects the template.
  With markers on, the suffix breaks the word adjacency and makes the extra
  closer an escaped token. Native renders `«outside»@endif(x)»` and calls the
  probe once. Oxblade reports its markers-off compile error with zero calls.

Here `«` and `»` stand for the full native marker comments. Match native
marker bytes outside the token and capture exclusions when the stock bytes
already match and the native precompiler succeeds. Keep existing Oxblade
stock behavior and report baseline mismatches separately. The stock lexer
correction is tracked in [#119][stock-lexer].

Livewire can also fail to compile the replacement regex for a directive
argument beyond PCRE's pattern-size limits. Oxblade deliberately keeps
rendering and emits the markers without imposing that limit. Rows where
the native precompiler errors are counted separately from token exclusions
and skipped for native byte parity and the native strip cross-check.

With unlimited budgets, stripping generated markers must recover the
original bytes, callback trace and non-budget errors. Restore a newline
only when the marker-injected PHP close newly consumed it as defined by
`T_CLOSE_TAG`. A normal Blade directive close
that already consumed that same newline does not trigger restoration. Apply
the rule after Blade comments disappear, including when a removed comment
joins a CR and LF. Each view applies native `ltrim` to its actual output,
so a leading marker can keep whitespace that would be trimmed with markers
off. The conformance strip uses recorded output positions to apply that
stock trim as well as remove generated comments and restore consumed bytes.
Authored comments never take part in the strip.

PHP-equivalent expression literals remain visible to the tag scan. Outside
strings and comments, the scan masks `<` in `<name` or `<!name` when `name`
starts with an ASCII letter, is not `true`, `false` or `None`, and is not
followed by `(` or `::` after optional whitespace. This covers Rust variables
and member chains whose PHP spelling starts with `$`, such as `a<b`, `a<!b`
and `a<rows.len()`. Calls like `a<Some(x)` are left visible because their
PHP spelling can also look like a tag. Rust code and other protected lexer
tokens are masked, and oxblade retains its own condition and
exit-depth semantics. Neither the destination of a capture nor the bytes
produced by an echo affect this plan.

Component tags follow Blade's slot, self-closing, opening and closing passes on
the projected stream. Attribute echo lowering uses Blade's echo order, Unicode
`Str::trim` rules and PHP string-aware inline quote escaping. For a registered
class, use the registration's parameter names to distinguish constructor data
from extra attributes. The projected class name is a lexical identity, not a
request to run PHP reflection. The anonymous lookup checks package and
registered view namespaces before registered paths, including index and
repeated-leaf views. The lookup reads metadata, not component source or
output. Explicit paths use Blade's XXH128 namespace of the registered prefix
or directory. The resolved view name remains visible to the precompiler, so
a directory such as `widgets@if` can cause a prefix on the calling tag.
The shared compilation key includes the resolved names. Custom loaders can
supply view-existence and path metadata without executing a component.
Corpus views without project bindings use the same anonymous fallback in
both input oracles. A generated `@component` or
`@slot` opener can acquire a marker from directive-like text in its arguments.
Its ledger entry anchors a prefix to the actual component or slot occurrence.
A suffix on the generated opener executes inside the capture and is not
replayed. Generated end directives have no arguments to trigger a write.
The stock parser, component resolver and output are unchanged.

The named input-only deviation `php-halt-compiler-inline-html` covers
`<x-ab title="<?php __halt_compiler();it's data" />`. PHP's tokenizer treats
the remainder as inline HTML and escapes the apostrophe in both attribute
copies (`it\'s data`). Oxblade keeps the inline PHP range opaque and
leaves `it's data` unchanged. The lexical fixture pins both spellings,
excludes only that named row from the input-byte count, and still compares
its complete marker edit ledger. It cannot change the preceding marker
writes and does not execute PHP.

The v0.3.3 differential harness runs the same fixture application against the
published release and this checkout. It compares all conformance cases and the
marker fixture seeds without registration and with registration under default,
explicitly disabled and enabled requests. The enabled comparison strips only
the fixture marker bytes and restores the structurally recorded newlines
newly consumed at marker PHP boundaries. Successful corpus renders also
compare minimum work ceilings with and without registration under the default
request, which leaves markers off. The checker comparison compares error codes
and messages independent of order. Render failures also compare full source
locations with and without registration, including an error in a generated
directive body. Marker registration does not change diagnostic remapping.

### PR 1b — Capture span tables

PR 1 omits markers inside sections, pushes and stacks, component slots,
fragments and render-to-string captures until the next release. Livewire
falls back to its normal morphing behaviour in the absence of these hints.
Value-returning APIs never emit markers, even if a callback builds a fresh
request or forwards its flags to another thread. Includes,
layouts and components written
directly by the outer renderer still participate in its marker plan.
This design for PR 1b supersedes the earlier in-band capture rule. Capture storage and
template-visible values stay clean, while actual output still follows the
compiled placement and the existing marker budget rules.

Marker bytes never enter template-visible values. An instrumented capture owns
the same content and trust as a markers-off capture, with a private ordered side
table of byte offsets, marker identities and source spans. Store the bytes
consumed by a marker-injected PHP `T_CLOSE_TAG` as part of the corresponding site,
so replay can omit them and the comparison can restore them by position. The
token consumes one LF, CRLF or lone CR, and nothing at end of input. The lone CR
was verified in Livewire 4.4.11 on PHP 8.4.27. Never infer a site from comment
spelling or strip authored comments. [PHP 8.4.27 closing-tag scanner][php-close-tag]

- **Capture and composition.** Carry the side table through section bodies and
  their inline-value forms, pushes and prepends (including once variants),
  default and named slots in both component syntaxes, fragment selection, and
  eager and lazy custom blocks and region bodies. Use the same rule for any
  `@capture`-style directive or internal render-to-string path that returns a
  value to the template. Includes, layouts and synchronous component renders
  forward the internal capture. A public response or fragment string is a
  terminal sink and may materialize markers. String-returning paths exposed
  back to template logic return clean content.
- **Storage and forwarding.** Rebase sites by the clean byte length of the
  prefix on append and prepend, preserving write order at equal offsets. Keep
  Blade's section precedence and stack order. Splice a parent's clean content
  and sites at each deferred `@parent` position, including repeated uses.
  Apply existing capture trims to clean content and rebase surviving sites.
  Store only successful captures. Keep section state local by default.
  Where `with_shared_sections` is enabled, carry the same owned metadata across
  renderers without borrowing a producer's program or source map. Shared
  stacks use the same rule. A disabled consumer reads clean content even when
  an enabled producer stored sites. Do not mix plain-text and HTML state.
- **Replay and transformation.** A direct trusted escaped or raw echo of the
  unchanged capture replays its complete sites. Assignment and forwarding
  preserve identity. Direct `@yield`, `@show`, `@stack` and fragment output also
  replay. Concatenation, slicing, casts to strings, helper and method results,
  serialization, attribute encoding and other transformations drop the whole
  affected capture's site table, even when the resulting text happens to be
  identical. This rule never drops just one half because of a slice. Native
  client markers are hints, so missing sites are supported. Existing
  independently eligible openers and closers can still produce incomplete
  pairs. Marker replay cannot make an untrusted value trusted.
- **Reads and checks.** Keep section presence and yield-default rules, slot
  `isEmpty`/`isNotEmpty`/`hasActualContent`, and `@empty` on their markers-off
  inputs. Display, conversion, equality, string length, trim and `Str` helpers
  see only clean content. A helper returning the input or an identical result
  does not recover its sites. Compare callback order and non-budget errors
  with unlimited budgets.
- **Cost and compatibility.** Select stock or instrumented execution at the
  existing render-entry gate. Specialize the hot writer, echo and capture
  paths so the stock instantiation has no extra allocation, side-table field,
  lookup or per-node/per-value branch. Keep auxiliary storage out of ordinary
  values and shared-state fast paths. In the enabled path, charge each planned
  write at its source as today and meter metadata allocation and copies before
  publication. Preserve one-shot capture credit. Replayed copies debit normal
  output bytes but do not redispatch marker work. Final materialization does
  not charge prepaid bytes again. Metadata must own portable coordinates and
  payloads without altering `Send`/`Sync` or admitting render-local references
  into shared state. `Freeze` and other owned-data or serialization boundaries
  retain clean content and existing trust only. Keep the public `Value`
  variants, `Html`, callback signatures and auto-traits compatible with v0.3.3.
  Verify that baseline output, minimum work ceilings and allocation counts
  remain unchanged with the feature off.

The native differential adds a separate structural exclusion for a capture
with marker sites that flows into any consumer other than direct replay.
Track producers and uses through nesting, aliases, sections, slots and shared
stores. Report uncertain flows separately and do not infer exclusions from
rendered differences. The native cross-check must flag every missed strip
difference. For example, a false conditional can leave a section with only
markers, which makes native `@hasSection` true. Report the captured-content
exclusion count and rate per Livewire-using project, separate from the
directive-occurrence exclusions.

**Delivery.** Split this into PR 1b before #92. Estimate 12–18 files and
600–1,000 changed lines including tests and the native detector. The most
fragile areas are shared-state lifetimes, source coordinates, capture credit
and stock-path specialization. #91 may ship with the unsupported capture
shape documented and conservatively suppress its marker sites, preserving
markers-off behavior. A differential exclusion alone is not enough to ship
if template logic can still observe the markers.

### Round 8 feasibility — strip at the capture sink

**Stop for a boundary decision.** A nonce solves provenance only while its
token survives. A callback can call the existing public `render_layers` or
`render_region_with_request` with independent flags and a fresh budget, on
another thread, and forward the returned string. If that entry point is a
terminal sink, it has already converted its own nonce to ordinary comments
before the capture writer sees the result. The enclosing sink knows neither
the child's nonce nor where its sites were. A generated comment and identical
authored HTML are then indistinguishable, including for a disabled or
unregistered enclosing renderer. Sharing a nonce through a budget handles
budget clones but not independent requests. An ambient thread-local handles
neither worker threads nor the distinction between an independent response and
a capture. Scanning for public comment spellings would delete authored content
and violate the strip invariant. Keeping tokens in the existing public
strings instead would change their bytes and expose the nonce to callbacks.
In `render/regions.rs::invoke_region`, the callback's effective request
and the budget behind its output writer are constructed separately. Cloning
`region.budget()` therefore need not carry the capture flags that
`region.request()` supplies today.

**Capture inventory.** In `render.rs`, `capture_node` gives block/inline
sections, fragments, pushes, prepends, once pushes and block translations
their own buffers. `capture` and `recoverable_capture` also serve eager and
lazy block directives. `read_only.rs` has a separate section fast path.
`components/mod.rs` captures the default and named slots in both syntaxes.
`render/regions.rs::region_body` captures into `RenderedBody`. The
`extension_views.rs` render-string, each, and section helpers, and the
Laravel nested/template-context helpers, return data. Sections merge
`@parent` and can be shared, and stacks can be pushed from host code using
their own `DirectiveOutput` in `stacks.rs`. Stop markers before section
presence tests, stack storage, fragment storage and replay, slot trims
and presence tests, and conversion to template-visible strings or `Html`.
The actual writes fan out across `Renderer::write`, echoes and direct
formatted writes, `Buffer::append`/reuse, section/stack replay, and public
`DirectiveOutput::{raw,escaped,write_body}`. A central private output
abstraction must cover direct appends and callback writes too. Ordinary
include/layout/component output stays internal until its enclosing sink.

**Terminal and streaming boundaries.** Core `render`/`render_json` delegate
to `render_layers`, with fast paths and `Buffer::finish` at full view,
multi-fragment and selected-region boundaries. Fragment selection itself
reads capture data. The adapter's Blade engine returns a complete rendered
string, including for a normal Laravel View. `RecordedView` delegates to
that response conversion and records a recipe after validating the result.
Its response handling avoids reading an arbitrary replacement stream. Core
does not stream marker writes to HTTP today, and an HTTP chunk can split a
public comment after materialization without affecting output. If internal
streaming is added, use atomic typed site events or keep a bounded
longest-token-prefix carry across writes, with overlap and UTF-8/chunk
boundary tests, flushing nonmatching bytes and final carry verbatim. Finish
before handing a body to `RecordedView`, so its exact length is correct.
The standalone adapter `render_region_with_request` dispatches through
`render_selected` and returns a public `RenderedView`; it can serve a
response or be called back into an enclosing capture with the same ambiguity
as `render_layers`. Remint and preflight are not output writers.

**Semantics and cost.** Charge the configured comment's logical output
length and dispatch work at each surviving planned site, not the sentinel's
physical length. Bound internal token/metadata storage and meter scan,
allocation, and copy work on the enabled path. Replacements can change
length in either direction for custom markers. Preserve one-shot capture
credit and rebase deferred parents by clean byte offsets. Only a
terminal-enabled sink rewrites surviving sites. A nonce scanner adds an
enabled-only linear pass over output plus incremental state if needed.
Disabled/unregistered or plain-text rendering should select the stock writer
once, with no nonce generation, scan, per-write discrimination or buffer
allocation changes. That stock path cannot clean another independent
render's already-materialized comments. Do not put private tokens into
public `Html`, `Value`, frozen data, shared section/stack strings or adapter
recipes. Any cross-render carrier would have to own its metadata, retain
existing `Send`/`Sync` guarantees, expose clean bytes to template logic and
keep the current public return signatures. An additive typed forwarding API
could help, but changing existing strings or requiring existing host callbacks
to call a new API does not repair the original case transparently.

**Site mapping.** A site needs a distinct internal identity, the marker kind
and exact LF, lone CR or CRLF bytes newly consumed by the injected
`T_CLOSE_TAG`. A CRLF can straddle deleted source comments. Do not infer this
from the following rendered string or restore a newline already consumed by
a stock PHP close. Materialization drops only the recorded new consumption.
Capture stripping or the conformance invariant restores it at its recorded
position, then applies the stock leading trim at each view boundary.
Marker-enabled `ltrim` stops at a leading surviving site, which means a final
global comment scan alone cannot recreate stock per-view trimming. Authored
marker-shaped comments are always ordinary text.

**Estimate and risk.** About 15–22 files and 950–1,450 changed lines including
boundary and metering tests, even after choosing a compatible transport
contract: writer/capture plumbing and reuse 350–500, adapter/region and
cross-render transport 200–320, finalization and strip provenance 160–240,
and tests 240–390. The major risks are lost provenance at public boundaries,
double charging, incorrect deferred-parent offsets or per-view whitespace,
and regressions in the stock writer. Decide whether to add an explicitly
typed forwarding boundary or narrow which callback outputs the guarantee
covers before implementation. This note does not supersede PR 1b.

### Round 9 — single-template response boundary

PR 1 ships design A. Only `RecordedView` converted into a response and
`render_region_response_with_request` are adapter marker boundaries. Plain
Laravel View conversions and all value APIs remain clean. Ordinary views
cannot use request flags as an emission switch. Hand-assembled fragments,
separately rendered child components, and captured island bodies have no
marker sites in this release. Do not enable markers for nested-component apps
until PR 1a ships.

Host Rust code is trusted. The invariant protects template execution, not
arbitrary Rust that deliberately calls the adapter hooks and reinserts response
bytes. The core exposes hidden adapter preparation and finalization hooks.
Finalization consumes a `PreparedResponse` and returns an opaque
`FinalizedResponse`. Its only extraction method consumes it into HTTP body
bytes, not a template value. Send those bytes as the response body and never
write them into a template.

Internal
response buffers record typed, ordered comment sites at byte offsets.
Compilation identifies the exact newly consumed `T_CLOSE_TAG` bytes before
finalization. The finalizer writes only recorded sites, without rescanning
authored text or charging comment bytes again. Captures write no sites.
The adapter reaches that path only from its existing view-identity-bound
`RecordedView` scope or the explicit selected-region HTTP conversion.
`render_region_with_request` is a marker-free value API.

#### Public render inventory

This inventory is checked by the WP66 source guard. Laravel's external
`View::render` and plain `View::into_response` are clean. The adapter's
`RecordedView::into_response` is the explicit mount conversion. The HTTP
fixture covers the framework and adapter conversions.

| Source and public function | Boundary |
| --- | --- |
| `crates/oxblade-laravel/src/engine.rs <Engine for BladeEngine>::render` | Framework engine, clean except for the exact claimed recorded response |
| `crates/oxblade-laravel/src/engine.rs <PaginationRuntime for RenderContext>::render_links` | Clean value |
| `crates/oxblade-laravel/src/engine.rs <PaginationRuntime for RenderContext>::render_links_value` | Marked HTML value when outer render is marked, clean value otherwise |
| `crates/oxblade-laravel/src/engine.rs markdown_mail` | Setup or non-template output |
| `crates/oxblade-laravel/src/nested.rs <Engine for RegisteredBlade>::render` | Delegates to the framework engine |
| `crates/oxblade-laravel/src/nested.rs render_region_marked_with_request` | Typed selected-region emitter |
| `crates/oxblade-laravel/src/nested.rs render_region_marked_with_request_and_values` | Typed selected-region emitter |
| `crates/oxblade-laravel/src/nested.rs render_region_response_with_request` | Explicit response boundary |
| `crates/oxblade-laravel/src/nested.rs render_region_response_with_request_and_values` | Explicit response boundary |
| `crates/oxblade-laravel/src/nested.rs render_region_with_request` | Clean value |
| `crates/oxblade-laravel/src/nested.rs render_region_with_request_and_values` | Clean value |
| `crates/oxblade-laravel/src/nested.rs render_view_marked_with_request` | Typed view emitter |
| `crates/oxblade-laravel/src/nested.rs render_view_marked_with_request_and_values` | Typed view emitter |
| `crates/oxblade-laravel/src/nested.rs render_view_with_request` | Clean value |
| `crates/oxblade-laravel/src/nested.rs render_view_with_request_and_values` | Clean value |
| `crates/oxblade-laravel/src/pagination/integration.rs PaginationRuntime::render_links` | Clean value |
| `crates/oxblade-laravel/src/pagination/integration.rs PaginationRuntime::render_links_value` | Marked HTML value when outer render is marked, clean value otherwise |
| `crates/oxblade-laravel/src/recipe.rs into_response_with_extension` | Explicit response with an invocation-local attachment |
| `crates/oxblade-laravel/src/recipe.rs <IntoResponse for RecordedView>::into_response` | Explicit response boundary |
| `crates/oxblade-laravel/src/recipe.rs render` | Clean value |
| `crates/oxblade-laravel/src/views.rs fragments_if` | Clean value |
| `crates/oxblade-laravel/src/views.rs fragments` | Clean value |
| `crates/oxblade-laravel/src/views.rs nest` | Clean value |
| `crates/oxblade-laravel/src/views.rs render_each` | Clean value |
| `crates/oxblade-laravel/src/views.rs render_sections` | Clean value |
| `crates/oxblade-laravel/src/views.rs render_unless` | Clean value |
| `crates/oxblade-laravel/src/views.rs render_when` | Clean value |
| `crates/oxblade-mail/src/lib.rs render_html_bounded` | Clean value |
| `crates/oxblade-mail/src/lib.rs render_html_with_theme` | Clean value |
| `crates/oxblade-mail/src/lib.rs render_html` | Clean value |
| `crates/oxblade-mail/src/text.rs render_text` | Clean value |
| `crates/oxblade/src/check/diagnostics.rs render` | Setup or non-template output |
| `crates/oxblade/src/engine.rs __adapter_prepare_response` | Adapter emitter (prepares a view response) |
| `crates/oxblade/src/engine.rs __adapter_render_layers_with_top_level` | Clean value |
| `crates/oxblade/src/engine.rs __adapter_render_marked_layers_with_top_level` | Typed view emitter |
| `crates/oxblade/src/engine.rs render_budget` | Setup or non-template output |
| `crates/oxblade/src/engine.rs render_data` | Clean value |
| `crates/oxblade/src/engine.rs render_fragment_layers` | Clean value |
| `crates/oxblade/src/engine.rs render_fragments_if` | Clean value |
| `crates/oxblade/src/engine.rs render_fragments` | Clean value |
| `crates/oxblade/src/engine.rs render_json` | Clean value |
| `crates/oxblade/src/engine.rs render_layers_without_bound_region_selections` | Clean value |
| `crates/oxblade/src/engine.rs render_marked_layers_without_bound_region_selections` | Typed nested view emitter (markers only, no smart-key frames or bound region selections) |
| `crates/oxblade/src/engine.rs render_layers` | Clean value |
| `crates/oxblade/src/engine.rs render_marked_layers` | Typed view emitter |
| `crates/oxblade/src/engine.rs render_state` | Setup or non-template output |
| `crates/oxblade/src/engine.rs render` | Clean value |
| `crates/oxblade/src/extend.rs render` | Clean value |
| `crates/oxblade/src/extend.rs render_marked` | Typed lazy block body capture (deferred sites in marked response renders, clean otherwise) |
| `crates/oxblade/src/extend.rs write_marked` | Typed splice into a response writer, clean write inside a capture |
| `crates/oxblade/src/extend/bag_methods.rs render_entry` | Clean value |
| `crates/oxblade/src/extend/views.rs nest` | Clean value |
| `crates/oxblade/src/extend/views.rs render_component` | Clean value |
| `crates/oxblade/src/extend/views.rs render_each_layers` | Clean value |
| `crates/oxblade/src/extend/views.rs render_each` | Clean value |
| `crates/oxblade/src/extend/views.rs render_model` | Clean value |
| `crates/oxblade/src/extend/views.rs render_section_layers` | Clean value |
| `crates/oxblade/src/extend/views.rs render_sections` | Clean value |
| `crates/oxblade/src/extend/views.rs render_str` | Clean value |
| `crates/oxblade/src/extend/views.rs render_unless` | Clean value |
| `crates/oxblade/src/extend/views.rs render_when` | Clean value |
| `crates/oxblade/src/region.rs __adapter_prepare_response` | Adapter emitter (prepares a region response) |
| `crates/oxblade/src/region.rs __adapter_prepare_response_with_top_level` | Adapter emitter (prepares a region response) |
| `crates/oxblade/src/region.rs __adapter_render_marked_with_top_level` | Typed precharged region emitter |
| `crates/oxblade/src/region.rs __adapter_render_with_top_level` | Clean value |
| `crates/oxblade/src/region.rs render_body_marked` | Typed island-body emitter |
| `crates/oxblade/src/region.rs render_body_plain` | Clean value |
| `crates/oxblade/src/region.rs render_body` | Clean value |
| `crates/oxblade/src/region.rs render_marked` | Typed precharged region emitter |
| `crates/oxblade/src/region.rs render_region_marked` | Typed selected-region emitter |
| `crates/oxblade/src/region.rs render_region` | Clean value |
| `crates/oxblade/src/region.rs render` | Clean value |
| `crates/oxblade/src/render/components/registration.rs <ComponentInstance for Instance>::render` | Delegates to the clean callback |
| `crates/oxblade/src/render/components/registration.rs ClassComponent::render` | Clean callback output |
| `crates/oxblade/src/render/components/registration.rs ComponentInstance::render` | Clean callback output |
| `crates/oxblade/src/render/components/registration.rs render_output` | Setup or non-template output |
| `crates/oxblade/src/render/components/registration.rs write_marked` | Typed splice in a direct component writer, clean write inside a capture |
| `crates/oxblade/src/render/marked.rs __adapter_finalize_response` | Adapter emitter (finalizes an HTTP body) |
| `crates/oxblade/src/render/marked.rs forward_copy` | Typed forwarding (charges a copy of the clean HTML and its private sites before producing an independent carrier) |
| `crates/oxblade/src/render/marked.rs into_marked_html` | Typed assembled HTML for further splicing |
| `crates/oxblade/src/render/marked.rs into_response_bytes` | Consumes the opaque HTTP body |
| `crates/oxblade/src/render/marked.rs into_response` | Explicit assembled response boundary |
| `crates/oxblade/src/render/marked.rs write_marked` | Typed splice into an explicit response assembler |
| `crates/oxblade/src/aot/rt.rs CompiledTemplate::render` | Clean value (ahead-of-time compiled template; never emits structural markers) |
| `crates/oxblade/src/aot/rt.rs CompiledTemplate::render_into` | Clean value (ahead-of-time compiled template writer; never emits structural markers) |
| `crates/oxblade/src/aot/rt.rs CompiledTemplate::render_with_limits` | Clean value (ahead-of-time compiled template with explicit limits; never emits structural markers) |
| `crates/oxblade/src/restricted/mod.rs render_str` | Clean value (restricted untrusted-template executor; never emits structural markers) |

#### PR 1a — typed marker sites

- Add `MarkedHtml` with private trusted HTML and private owned site storage.
  Expose the clean `&Html`, never the site sequence or arbitrary site
  constructors. No implicit `Into<String>` materializes markers.
- The marked view APIs are `Environment::render_marked_layers(...)` and
  `oxblade_laravel::render_view_marked_with_request(&View, &RequestContext)
  -> Result<MarkedHtml>`. The selected-region APIs are
  `Environment::render_region_marked` and
  `oxblade_laravel::render_region_marked_with_request`. In a region callback,
  `Region::render_body_marked` records sites for its body without exposing them
  to template logic. All ordinary value APIs remain unchanged.
  `DirectiveOutput::write_marked` and the direct component writer's
  `Output::write_marked` preserve sites only in a marked response writer and
  never inside a regular capture. `MarkedResponse` lets a host wrap
  typed values or emit an assembled HTTP body.
- The storage and splice coordinate is a byte offset into clean trusted
  text. On each direct append, rebase by the clean byte length of the
  prefix and preserve insertion order at equal offsets. Do the same at each
  intentional split and wrapper splice. Drop all sites when transforming the
  content instead of forwarding its exact typed value. The edit ledger uses
  stock text coordinates. It drops only the planned newlines and keeps only
  the whitespace a leading native site would shield from the view trim.
  An injected PHP close at source EOF can consume one immediately following
  literal line ending across an explicit splice. A dynamic render result is
  not a continuation of that source.
- The carrier owns its bytes and offsets, with no request budget, program,
  or renderer borrows. Keep `Send` and `Sync`. Freeze, serialization and
  conversion to ordinary values retain only clean text and existing trust.
- Select the stock writer before rendering. With markers off, allocate no
  site storage and do not scan or rewrite output. Meter site allocation,
  bytes and rebases only on the enabled path. Direct repeat forwarding
  charges ordinary output copies, not a second dispatch at the original
  marker source.
- Oxwire's inline child mount/update should request a marked child value
  and splice it through typed append when installing transport wrappers.
  Its selected region path should forward the original typed island body,
  rather than call `raw(body.html().as_str())`. Emit only when the assembled
  mount/update response is converted to HTTP. Inspecting the clean HTML
  does not opt a value into replay.
- PR 1b replays captures using this same site table, including stacks,
  sections, slots, fragments and render-to-string consumers. The earlier
  nonce token proposal remains background only.

[php-close-tag]: https://github.com/php/php-src/blob/php-8.4.27/Zend/zend_language_scanner.l#L2323-L2332

[stock-lexer]: https://github.com/bowerbird-si/oxblade/issues/119
## PR 2 implementation boundaries

Smart keys share the marker plan and parser's matching tokens. Runtime flags,
frame handles and observers do not partition the cache. Prefix resolution uses
the finalized registry names, with exact component and alias registrations
winning before the longest prefix. The plan records mount sites after slot
bodies and does not change the existing site key. Prepared-source spans identify
occurrences within the active program, including generated chunks that share a
diagnostic origin. The differential pins byte and minimum-work parity with
v0.3.3 on key seeds when unregistered or disabled. With frames enabled, recipes do not rewrite ordinary HTML. The relocated
loop fixtures separately pin the native execution change above and its work.

Loop hooks use the same Blade preparation, reverse statement walk and edit
ledger as morph markers. With frames on, a native hook can keep Blade's
replacement cursor from taking an earlier identical loop spelling. Where
that changes the loop boundary, use a second cached AST for that response
only. Markers alone never select it. Captures retain stock execution.

The lexical hook sees the prepared subject after the loop edits. It uses
the ledger to map native selector matches and echo diagnostics back to
authored text. Its selector discovery masks self-closing host tags, while
exact-spelling replacement sees the unmasked subject. It uses oxblade's
expression language and escaping. An LF or CRLF immediately after a compiled echo
is doubled in the key value. Blade emits two copies because PHP normally
consumes one after the close tag, and Livewire rewrites that tag into string
concatenation before evaluation. Authored HTML bytes are unaffected. Component
tag tokens are already lowered into attributes and slots, so their authored
spelling isn't an ordinary lexical assignment. Non-mount component tags observe
their effective caller bag, including an authored null entry. Legacy
`@component` and `@componentFirst` never probe the bag, because Blade
compiles them without `withAttributes`. Selected prefix handlers receive the key through
their normal arguments or attributes. Oxblade doesn't rename those arguments
or compose the consumer's final key. The key recipe follows Blade's comment
stripping before echo discovery.
A verbatim block inside a matched value contributes literal bytes rather than
an echo. Text parts follow the native generated single-quoted string
semantics, so two authored backslashes stay two in HTML and become one in
the key. Key echoes use PHP's scalar string conversion at the default
`precision=14`, including `true` as `"1"` and false or null as `""`. This
does not change Oxblade's ordinary echo formatting. No PHP source is
executed, and rendered HTML is never reparsed. As with markers, hooks in
protected or non-executable Rust syntax do not become template operations.

Frames and mount facts are available only in the explicit response paths,
not in value renders. Captured sections, stacks, slots, fragments and
custom block bodies have no key side effects. Invocation attachments are local to the conversion and the originating
request. The existing active-budget callback path forwards the same frame
handle on synchronous entry. Snapshots shallow-copy the frame metadata before
dispatch, and an observer temporarily borrows the live post-hook facts without
allowing a nested render to mutate them. Sections remain owned by each
renderer, independently of the shared request handle.
