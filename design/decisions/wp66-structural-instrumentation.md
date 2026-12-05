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

pub struct StructuralFrames<'r> { /* private */ }
impl<'r> StructuralFrames<'r> {
    pub fn root_to_current(&self) -> &'r [StructuralFrame];
}
pub struct StructuralFrame { /* private */ }
impl StructuralFrame {
    pub fn nested_loop_ordinal(&self) -> Option<usize>;
    pub fn iteration_index(&self) -> Option<usize>;
    pub fn attribute(&self) -> Option<ObservedAttribute<'_>>;
}

#[non_exhaustive]
pub enum ObservedAttribute<'r> {
    Bare,
    /// Exact rendered bytes of a proven, delimited ordinary attribute value.
    Text(&'r str),
    Bag(&'r AttributeValue),
}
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
per-compilation callback. Empty marker strings are allowed and still count as writes.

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

**HTML boundaries.** The lexer already masks Blade comments and raw/code/verbatim blocks,
shapes component tags with the existing quote, echo, tag-end and attribute rules, and splits
ordinary echoes/directives from surrounding text. The compiler consumes those tokens but
does not classify ordinary HTML tag/value interiors or raw-text elements. A component tag
test alone would miss `title=">"`, directives between ordinary attributes and script/style
bodies. The smallest extension is private context metadata in the lexer/compiler pipeline:

- Reuse protected ranges and token/quote/echo/tag-end machinery. Extend that same tag
  boundary recognizer to ordinary authored start/end tags for instrumentation only, even
  with component tags off. Emit a single stream of boundary facts from that recognizer,
  not a parallel HTML tokenizer. Consume the facts alongside the existing Blade tokens. Keep data, tag
  interior (name, between attributes, quoted or unquoted value), HTML comment/declaration,
  raw/RCDATA (script, style, textarea and title), protected and unknown contexts. Raw
  element names/end boundaries follow HTML ASCII case and name-boundary rules. Protected
  tokens and Blade expressions are opaque to HTML parsing. No phase re-lexes their internals.
- Use these transitions in the existing control structure. Join only agreeing
  reachable contexts, including the untaken path, switch fallthrough and taken
  transfers. A loop back edge must agree with the loop-entry context. Do not
  reinterpret ambiguous/malformed markup as a new template error. The planner
  emits a pair only when, given proven data at the opener, every normal path to
  the matching closer proves data there too. At execution the opener and closer
  still require the appropriate proof. A taken exit needs proven data at its own
  span. Source-spanning constructs are not pairs.
- The same ordinary-tag metadata identifies statically authored occurrences of the chosen
  name (ASCII case-insensitive for ordinary HTML, exact lookup in component bags). Keep
  name/value boundaries and existing literal/echo pieces, with the original scopes.
  A selected attribute in an executed conditional attribute list counts if its delimiters
  are known. An attribute manufactured by a raw echo, helper, include or directive is
  not authored at the injection site. An include can still observe its own authored
  attributes when called in HTML data context. Skip ambiguous/dynamically assembled names or
  delimiters and raw/RCDATA/protected contents. This is classification of template
  source, not a claim about the DOM after arbitrary trusted HTML output.

**Outgoing proof.** Every output operation has a context transfer. No output is
identity. Classified authored text uses the recognizer's transition. Ordinary
escaped string output preserves data or a proven quoted value. Opaque output,
including an emitted verbatim payload and unknown trusted HTML, has unknown
outgoing context unless its emitted form has an existing compile-time proof.
This includes output from directives, components, layouts, deferred insertions
and capture forwards. Do not tokenize their output or infer harmlessness from
its length. A separate capture can establish its own context but publishing the
capture into the caller requires a proof for its final bytes, not just for its
body before substitution.

Each compiled callee may certify a context-neutral data-to-data path. For v1
certify this only if every reachable output path, including any layout, emitted
capture, replacement or early return, is proven to end in data. An unresolved
nested output operation prevents certification. A synchronous include in proven
data preserves data when the actual callee's compiled program carries that
certificate and executes in the certified mode. Otherwise an executed include
makes the caller unknown. Apply the same rule to other compiled callees and
treat host-produced output as unknown. Use only a summary from the existing
load/execute path, with no speculative load or second evaluation. A structure
containing an unproven output operation on a normal path to its closer does
not get a pair. A subsequent structure can have a conditional entry proof,
so a balanced include followed by an otherwise eligible conditional can keep
its pair. An include that leaves a raw-text element open cannot do so.

Unknown is absorbing on the same output stream in v1. Neither a literal
`>`, a closing tag, a return from an include, nor the end of a capture restores
it. At a control-flow join proof resumes only if all reachable predecessors
agree on a known context, for example when the unknown path transferred away
without reaching the join. Otherwise the next proven point is entry to an
independent HTML output domain proven to start in data, such as a new root
render or standalone HTML region. A fresh capture can classify its own bytes
from its own entry but cannot override an enclosing exclusion gate or make the
caller known. Unknown suppresses marker writes and attribute events at that
destination. Loop execution and mount metadata do not depend on this proof.

**Attribute values.** `ObservedAttribute::Text` promises the exact rendered bytes
of one proven, delimited attribute value. Lower boundaries against normal output
after existing whitespace decisions:

- A static quoted or static unquoted value can be observed if the recognizer
  proves its boundaries. A dynamic unquoted value is never observed, even if a
  particular evaluation happens to contain no whitespace.
- For a quoted value, carry one validity bit for the active authored occurrence.
  Use the existing echo/writer path's format and trust decisions as each piece
  is written. Ordinary string output through the escaping path is eligible.
  Raw or trusted echo output that can emit the active quote invalidates the
  occurrence. In v1 treat those write paths as unproven unless their existing
  emission metadata already proves the delimiter cannot occur. Do not search
  the piece, format it again or call an object hook again to decide.
- Values containing a deferred insertion, including `@parent`, are excluded
  even if a particular substitution turns out to be safe. Never publish a
  pre-substitution value and do not replay events at substitution. This is
  per occurrence, not a ban on otherwise proven adjacent attributes.
- Once an eligible value completes, borrow its slice from the normal output
  buffer using recorded offsets and publish before the next executable
  operation. Publish a proven bare attribute after its name. No duplicate
  expression evaluation, extra escape, entity decoding or rendered-byte scan.
  Empty text and bare are distinct. A partially evaluated or unproven value
  publishes nothing and does not raise an instrumentation error.

Keep ordinary duplicates in execution order. Component bags use their existing
merge order and publish at most one effective entry per invocation. Use the bag's
stored value, not a second conversion or serialization.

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

## Runtime order and isolation

- **Marker writes.** Write open before evaluating the structure, and close at its normal
  join, including a locally consumed break. This wraps if, unless, error, isset,
  conditional empty, auth, guest, registered conditions, switch, foreach, forelse, for
  and while. Branch/case tokens and bare forelse `@empty` generate no writes.
  Zero entries and no selected branch still produce the pair. In the actual
  `Break | Continue` handler, after evaluating its condition and validating its positive
  depth, write **one** close before returning the non-normal `Flow`. A false condition
  writes none. A switch may consume the transfer and then write its normal close.
  A transfer propagating through enclosing bodies skips their normal joins. Do not
  balance marker pairs on exits, errors, early completion or teardown.
- **Loop frames.** Frames start with one empty root. Enter before iterable/first-test
  evaluation and increment the parent's nested-loop ordinal (unset becomes zero), then
  push an empty child. On a successful iteration, after the iteration limit and
  loop binding succeed, advance the child index and publish before the body runs.
  After `Flow::Normal` only, clear the child attribute and nested-loop ordinal,
  retain its index and publish normal-tail. Same-loop continue skips normal-tail and
  retains the frame. Break, continue to an outer loop, ordinary exhaustion and successful
  early region completion pop each exited loop once, innermost first. For a forelse
  with a bare `@empty`, ordinary exhaustion emits `ForelseTransition` at that token
  before running the empty arm if selected. Without that token emit `Exhausted` at
  `@endforelse`, even with zero entries. Other normal exhaustions use their matching
  closer. Enter, iteration-start and normal-tail use the loop opener span. On break,
  outward continue or early completion, each exited loop's leave uses **that loop's
  own opener span**, not the transfer directive span or the target loop's span. The
  taken-exit marker still uses the original break/continue span. Leave reports the
  restored parent snapshot. Use the actual post-transition state, never infer an
  index from collection keys. Switch is a transfer boundary, not a loop frame.
- **Attributes and mounts.** An executed attribute replaces the current frame's attribute
  fact without introducing element scope. Unknown context at the observation destination
  suppresses the event. A missing entry leaves the frame alone. A
  present null publishes a null bag value so the host can choose its fallback. For class
  and prefix components use the effective caller bag after prop extraction, forwarding
  and class `with_attributes`, at installation before slot capture. For anonymous/legacy
  components use the installed bag, after the normal leading `@props` binding when
  present, before the view body. A later manual bag assignment is not an authored
  component event. Observe on the active frame, and supply caller-side source/span even
  when observation runs at callee entry. Match the component bag's final lookup, not its
  pre-prop inputs. The caller-side slots of an anonymous component execute before that
  installed-bag event, as they do before its `@props`. A mount callback sees the
  snapshot immediately before dispatch, after its arguments and any emitted slot events.
  Class or nonselected directive callbacks can read frames too, but have no mount ordinal.
- **Views and captures.** A synchronous include (including isolated data) inherits active
  structural frames and gating, and borrows its own source identity. The same holds for
  synchronous component bodies and layouts on the renderer. Caller-side slots inherit
  the caller's live frames and program, even when never echoed. Carry static output
  context eligibility across call sites, so a callee in a tag, attribute, raw, or
  unknown context cannot inject HTML markers or observe ordinary HTML attributes there.
  The gate concerns HTML operations, not mount ordinals or actual loop execution.
  Apply the outgoing-proof rules at each append or substitution. Fresh HTML buffers
  start their own classification domain but cannot bypass an enclosing exclusion gate. Eager/lazy
  blocks, sections, fragments, pushes and slots execute instrumentation when their
  bodies run, not when captured bytes are forwarded, duplicated, yielded or discarded.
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
  completion unwinds active loop frames without writing fictional closes or normal tails.
  A replay that actually executes a template recomputes facts and events; forwarding
  prepared bytes does not. Use [WP60](wp60.md) and WP64's invocation-bound replay, not
  a trace cache. The consumer must reuse equivalent flags/input and reject a prepared
  mount identity mismatch; oxblade never mounts a child to repair it.

## Work and failure accounting

Apply the work charges to the **effective active** WP63 budget so local ceilings and the
optional atomic shared allowance apply. Existing base node/expression, iteration,
expansion and output charges remain. Skip marker and event dispatch work when disabled
or excluded. An enabled render may bypass read-only, projected-component and row-output
shortcuts unless the shortcut executes the identical structural plan and debits; never
let an optimized component warmup or cached row bypass an event.

| Operation | Exact charge site |
| --- | --- |
| Open, normal close, taken-exit close | One dispatch unit plus marker UTF-8 byte length for the copy, immediately before calling the existing metered writer at that span. The writer debits normal output bytes before append. No unmetered side channel, advance reservation or second structural dispatch when a capture is forwarded. |
| Each loop event | One unit before changing frame state or delivering the corresponding event, even without a sink. Iteration charge stays before iteration-start. No host call during error cleanup. |
| Effective bag lookup | Before probing, including a miss, debit one unit plus the selector's UTF-8 byte length. Precompute its hash only if compatible with the bag's existing hasher. Use the ordinary lookup, not a bag scan or a new allocation. A miss does not debit event or retained-copy work. |
| Evaluated attribute | One unit at the completed ordinary value or effective bag lookup hit, before replacing the current frame and delivering the event. Borrow the original for delivery. Meter any retained copy before allocation by bytes plus visited entries/nodes using WP63's bounded owned-copy path, including nested attribute values. Existing output charging remains on each value piece. No copy of the rest of the tag/bag. |
| Mount identity and callback snapshot | Borrow the ordinal/name with no scan or new dispatch. If a callback needs a shallow snapshot, debit the frame count before copying entries, share immutable payloads, and keep it only for that callback. Snapshot access and event delivery borrow the already available data. |
| Registered bag method | One dispatch unit once a registered method is selected on a native bag, after eager arguments are evaluated and before argument validation/callback entry. Do not double debit expression dispatch. For `render_entry`, debit validation/serialization work by visited entries and bytes before construction/copy, bounded by the current remaining output. Writing the result to a template uses the normal output meter. |

Errors keep the nearest original span (open/close/exit, loop transition, authored
attribute or call expression) and existing view/component chain. Failed debits do not
invoke the callback or write the affected marker. Already completed debits, writes
within their existing capture boundaries, stack pushes and once claims are not rolled
back. On an error restore the frame stack to the invocation checkpoint, discarding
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
effective evaluator allowance. The same applies to filtered, merged and forwarded
bags. If A and B register the same name and a bag from A reaches B, B invokes its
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
| Nested foreach, inner body `@break(2)` | O at F, Enter(F), IterationStart(F), O at G, Enter(G), IterationStart(G), C at AtBreak, Leave(Break, G), Leave(Break, F), C at EndF | `<!--open--><!--open--><!--close--><!--close-->` |
| Foreach contains switch, matching case runs `@break(2)` | O at F, Enter(F), IterationStart(F), O at switch, C at AtBreak, Leave(Break, F), C at EndF | `<!--open--><!--open--><!--close--><!--close-->` |

The inner foreach or switch has no normal close on the propagated break. The
outer foreach consumes it and closes normally. No exited iteration has a normal
tail. Assert snapshots as well as positions. In the nested foreach fixture the
first leave sees the outer iteration (index zero, nested-loop ordinal zero).
The second leave sees the root (no index, nested-loop ordinal zero).

## Verification and delivery

1. **Markers and shared walk.** Compare exact bytes for each opted-in structure, zero
   iterations, empty/untaken branches, nested conditions, boolean and numeric exits,
   switch break/fallthrough, skipped closers and CRLF/whitespace. Check single/double/unquoted
   tags and quoted `>`, conditional attributes, comments, escaped directives, protected
   spans, raw/RCDATA, malformed/ambiguous joins, includes called in excluded contexts and
   plain text. After `@verbatim<script>@endverbatim`, a following conditional gets no
   marker. After an include that leaves `<textarea>` open, a following conditional gets
   no marker. Run the same caller with a certified balanced include and assert its
   following conditional emits the exact marker pair. Exercise captures, unchanged forwarding, region completion and metered
   writer/work exhaustion on all three kinds of marker. Verify baseline conformance bytes
   with no registration and with flags off. This PR adds the planner and marker part of
   the public registration without a placeholder smart-key API that does nothing.
2. **Smart keys on the same walk and registration.** Test cold/warm/shared cache parity,
   namespace/longest-prefix resolution and alias/class shadowing, paired slot postorder,
   explicit-key ordinals, expansions, included-source identity, independent flags and
   empty/unvisited branches. Probe event and mount order for all loops, zero entries,
   forelse transition, skipped normal tails, multi-level exits, switch transfer and error
   recovery, including the exact traces above. Assert that quoted ordinary-string
   input `a&b` emits `Text("a&amp;b")`; a static unquoted value publishes; unquoted
   `data-k={{ v }}` with `a b` does not; a raw echo and a trusted echo able to emit
   the active quote each suppress the event. In a section put a deferred `@parent`
   interpolation in a selected attribute immediately after a proven occurrence of the
   same name. Only the proven neighbor publishes, before substitution, and no event
   appears on substitution. Check duplicates, dynamic-name exclusions and one
   evaluation with a counting helper. Assert shared and local budget exhaustion before
   an effective bag miss probes and no event/copy charge on a successful miss. Cover typed/null effective bags, prop filtering, forwarding,
   anonymous/class timing, slots twice echoed, lazy failure, independent region entry,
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
   Verify cache reuse
   across different runtime method tables and no stock behavior change.

This note and its index are the only changes in the design PR. No implementation or
migration-preset changes ship from it.

[work]: https://github.com/bowerbird-si/oxblade/pull/83
[state]: wp57-shared-render-state.md
[budget]: wp62-shared-budget.md
[selected]: https://github.com/bowerbird-si/oxblade/blob/be09aa9f75e39a97532df0ea6917f52417fed9ec/design/decisions/wp65.md
