# Restricted policy for untrusted templates

2026-12-06. Design revision 2. This note specifies policy v1 for oxblade 0.4.
It does not describe a mode available in 0.3.x.

Engine references use the published oxblade 0.3.2 source. References marked
`v0.3.3` are to that repository tag.

## Problem

A package that renders templates stored in strings may get its source from a
database field or an untrusted author. It needs escaped interpolation, conditions
and repetition over supplied data. The ordinary environment has a different
contract. The [threat model](../threat-model.md) treats templates as code you wrote.

A second parse does not check the program that will run. A loader hook does not
see every render. [#78](https://github.com/bowerbird-si/oxblade/issues/78) reports
both a warm string render and a template-directive expansion that skipped the
hook on 0.3.1. In 0.3.2 expansion goes through `compile_with_config`, but a
loader can return an existing program and an engine cache hit skips the loader
altogether (`src/extend/source.rs:62–70,153–178`, `src/loader.rs:203–235`,
`src/engine/programs.rs:49–75`). The check belongs to the engine that runs the
program. Do not expose an AST inspection callback or stabilize the hidden AST
([Architecture, Public API](../ARCHITECTURE.md)).

## Decisions

### Promise

**In restricted mode a template is evaluated by a small, fixed expression language
over the JSON data it was given, and nothing else.**

It cannot call application code or read host state. The only other values it can
use are its own literals and loop items drawn from the supplied data. Text from
data is HTML-escaped, including existing entities. No input carries markup trust.
Preparation, compilation and evaluation have finite per-call work and
allocation budgets. No output is returned on failure. The ordinary environment keeps its existing
contract. There is no global switch between the two.

The template's own literal markup is still markup, including text from
`@verbatim`. The author chooses the HTML, attribute, URL, CSS and script contexts
around each echo. HTML escaping does not make an unquoted attribute, script,
style or URL safe. Restricted mode protects the server and the data the template
was not given. It is not a sanitizer for hostile markup. Sanitize the output or
serve it in isolation if hostile authors can write content that other users see.

### The restricted language

Nothing is allowed until it is listed here. The check is on the compiled
operations, not on a list of words found in the source. Literal text, including
an escaped directive spelling, is never interpreted again. A spelling the lexer
treats as text stays text. It cannot resolve a registration at render time.
Keep the normal Blade recognition of built-in directives and component tags so
that recognized but forbidden operations are rejected. The compiler still owns
delimiter matching, expression syntax and whitespace. In restricted compilation
reject operands on branch separators and closers that take none, rather than
discarding them during lowering. Do not scan or reinterpret literal text.

The node shapes are in `src/ast.rs:7–30,83–110,173–242,517–524,544–795`.
In 0.3.2 comments become `Comment`, and verbatim and escaped directive text
become `Text` (`src/parser.rs:214–252`).

This is also the implementation brief. Only the six inline directives in the
table are allowed. `@class` and `@style` are rejected even with literal operands.
Literal HTML `class` and `style` attributes are not directives and stay text.

| Source | Accepted node or field |
| --- | --- |
| Literal text, `@@` escapes, `@verbatim … @endverbatim` | `NodeKind::Text`. Charge bytes as they are written. |
| Blade comments | `NodeKind::Comment`. No output. |
| `{{ expr }}`, `{{{ expr }}}` | `Echo(Escaped, expr)` or `Echo(Legacy, expr)`. Accept only a scalar or null at runtime. Both forms double-encode. |
| `@if … @endif`, `@unless … @endunless`, with `@elseif` and final `@else` | `Conditional`. First branch has exactly one boolean expression in `ConditionKind::If` or `Unless`. Any succeeding tested branch is `If` with exactly one boolean expression. Only a final else can lack a test. Check every body. The lowering of these branches is in `src/parser.rs:454–515`. |
| `@foreach (item in items) … @endforeach` | `Loop(Foreach)` with one `PatternKind::Binding`, a checked iterable, a checked body and no empty branch. At runtime the iterable must be a JSON array. Bind a borrowed item for the body, then restore the enclosing scope. |
| `@forelse (item in items) … @empty … @endforelse` | `Loop(Forelse)` with the same binding, iterable and body rules and a required empty branch. Check that branch in the enclosing scope, without the new item. `@empty` is a separator here, not a condition. The loop fields are lowered at `src/parser.rs:518–551`. |
| `@checked`, `@selected`, `@disabled`, `@readonly`, `@required`, `@bool` | `Inline` with the corresponding six `InlineKind` variants and exactly one checked boolean operand. The source span in `raw_args` is for diagnostics, never evaluation. The 0.3.2 parser and renderer already use parsed operands (`src/parser.rs:315–327,865–870`, `src/render.rs:453–463`). Preserve the fixed tokens and the empty false case for flags. `@bool` prints `true` or `false` (`src/render/directives.rs:444–465`). |

Every expression slot uses this same list. Parentheses are grouping, not a tuple
allowance. Admission checks structure and arity. Dispatch checks types against
the supplied values, without truthiness or string-to-number conversion. AST shapes are from `src/ast.rs:183–242,264–417`.

| Accepted expression | Restrictions |
| --- | --- |
| `Literal` | `Null`, `Bool`, `Int`, finite `Float`, `String`. Strings are plain text. |
| `Path` | Exactly one identifier. Resolve only supplied JSON keys and in-scope loop bindings. No imports, constants, ambient fallback or unqualified helper resolution. |
| `Field`, `Index` | Recursively check the receiver and, for an index, the key expression. Field receivers must be JSON objects. Index receivers must be JSON arrays with a nonnegative integer index or objects with a string key. Both optional flags are allowed. Optional access and the left operand of `??` propagate absence as null. Wrong types are errors, not null. A nonoptional missing lookup is an error unless in that absence-tolerant context. No formatting properties, object dispatch, implicit key conversion or enumeration of available keys in errors. |
| `Unary` | `Not` on a boolean. Check the operand. |
| `Binary` | `Coalesce`, `And`, `Or`, `Eq`, `Ne`. Check both operands even for short-circuiting operators. Logic requires booleans. Equality and inequality require scalars in the same category: null, boolean, string or number. Integers and floats share the numeric category. Charge before comparing strings. No collection equality. |

Lookup admits no synthetic `loop` fields, including `loop.parent`. A JSON key
named `loop`, `user` or `errors` is still ordinary supplied data. In 0.3.2,
`render_str` uses the default request, which has an environment and an empty
errors map. The evaluator configures an errors service even then. Lookup can
materialize loop state or synthesize the default `errors` object
(`src/extend/views.rs:223–228`, `src/engine.rs:398–411,607–631`,
`src/eval.rs:248–278,631–649`). Do not use either ambient lookup path in
restricted evaluation. Use JSON field access directly, not the general
`read_field` or `lookup_index` dispatch
(`src/eval.rs:551–585,1166–1183`). Loop scope contains only borrowed items and
must not invoke the ordinary metadata binding in `src/render.rs:585–600`.

### Denied operations

All unlisted variants and fields are denied. Use exhaustive matches inside the
crate to make additions a review point. Reject unexpected optional fields,
arities and enum payloads as well as entirely new kinds. An existing variant
changing meaning is also a policy change. The language is not defined by the
limits of a downstream AST walker.

| Denied | Reason |
| --- | --- |
| Raw echo, `EchoKind::Raw` | No raw interpolation, even for null or a literal. |
| `@let`, `@code`, any `NodeKind::Code`, statements, mutation and `@unset` | No local assignment or owned binding growth. Both let and code lower to `Code`, even for one immutable statement (`src/parser.rs:240–244,371–378`). |
| `@php` and raw PHP tags | No PHP execution. Keep the compiler's existing parse rejection (`src/parser.rs:245–247,269–273,403–405`). |
| List, tuple and map literals, including both `MapKey` forms | Do not construct owned collections or evaluate computed keys. Borrow JSON instead. |
| Loop wildcard, literal, path, tuple, list and alternative patterns, including keyed pairs | Only one borrowed item binding per iteration. No destructuring, key binding or pattern match. |
| `@for` and range expressions, open or closed | A range creates an engine object and can synthesize work independent of input size (`src/eval.rs:742–755`). |
| `@while`, `@switch`, `@case`, `@default`, `@break`, `@continue` | No data-independent repetition, fall-through dispatch or loop jumps in v1. Use bounded array loops and boolean branches. |
| `@isset`, conditional `@empty` | Keep one missing-value operator and one branch evaluator. The forelse separator is not a test. |
| Auth, guest, ability, environment, production, session, context and error conditions | No implicit request or host facts. |
| Stack and section conditions | No access to capture state. |
| All calls, including bare and qualified helpers, value calls, typed calls and named operands | A bare name can resolve a binding before a built-in, or call an object (`src/eval.rs:874–907`). A name is not a capability. |
| All methods, including optional and native-looking calls | Methods can mutate, call a registered adapter or dispatch to `Object::method` before native methods (`src/eval.rs:676–702`, `src/library.rs:293–306`). |
| Qualified paths and `@use` | No host namespaces, imports or aliases. |
| Closures, blocks, expression `if`, `match`, `Try`, casts and CSS conditional entries | No captured evaluator, statements, pattern evaluation, extra control and conversion paths, or CSS value synthesis. |
| Numeric negation, ordering, XOR, addition, subtraction, multiplication, division and remainder | Leave arithmetic and order comparisons out of v1. In particular, addition also concatenates strings in the full evaluator (`src/eval/operators.rs:8–72`). |
| `@class`, `@style` | No attribute synthesis, even with literals. The ordinary directives evaluate their operand and run CSS value conversion before escaping the quoted result (`src/parser.rs:863–870`, `src/render/directives.rs:440–443,837–855`). |
| Includes, including aliases and all conditional, isolated and first variants, layouts and `@each` | No view resolution or inherited scope. `@each` also has a literal raw fallback (`src/render/directives.rs:193–235,389–407,687–723`). |
| Components, dynamic tags, component blocks, slots, props and aware | No target lookup, app constructors, inherited props or trusted captures. Reject the whole node, including attributes, spreads and interpolations. |
| Sections, yield, parent, fragments, stacks, once, pushes and prepends, including conditional and keyed forms | No retained or shared capture state, dynamic names or other render entry points. |
| `@inject` | No service factories. |
| CSRF, method fields, JSON and JS directives, translations, Vite, refresh and font tags | No request, translator or asset access, or special context-specific markup emitters. |
| Dump and debug abort | No debug output or host-directed abort. |
| All custom conditions, inline, template, eager and lazy block directives, and regions | No callbacks or separately enterable bodies. |
| Any remaining or future node, enum value, operand form or executable side table | Deny until the operation and its cost are reviewed. |

Two combined risks matter. An owned binding lookup clones its value. Owned
lists and maps derive clone through their children. Repeated bindings with
two-element list literals can therefore grow a value exponentially without a
large immediate collection width (`src/eval.rs:248–252,605–620`,
`src/value.rs:85–105`). A loop that writes nothing can still compare large values
once per iteration. The ordinary comparator scans strings and recurses into
collections (`src/render.rs:585–605`, `src/eval/operators.rs:75–130`). Denying
owned construction and deep equality removes those paths. Metering string
comparison is still required.

### Registrations

There are no configurable allow-lists in v1. The lists for helpers, methods,
custom directives, components and views are all empty. Using an ordinary builder
with no registrations does not establish this policy. For example, `e(name)`
and `nl2br` return trusted HTML. `json` and `js` also return trusted values for
their encoding contexts. An ordinary escaped echo can pass trusted values
through (`src/library.rs:244–270,513–517`, `src/eval.rs:916–920`,
`src/render.rs:872–895`).

A later allowance must satisfy these rules before it gets a public API.

| Capability | Required contract |
| --- | --- |
| Helper or method | An engine-owned operation with a fixed dispatch target, exact arity, argument and receiver types, no binding shadow or object fallback, no host effects, an ordinary data return value, and a bound on work and allocation charged before it runs. A name allow-list alone is insufficient. |
| Directive | Its expansion passes the same check, including all generated bodies and operands. No callback that can emit raw data, access ambient state, or call unrestricted helpers. The ordinary function directive context can dispatch helpers (`src/render/directives.rs:207–229`). |
| View or component | Fixed resolved identities and immutable approved source revisions. Check the transitive closure, including conditional and first candidates, fallback, layouts, components, slots and regions. Pass only explicit data. Recheck on source or policy change and use the same cumulative budget. Do not grant app constructors or arbitrary loader I/O by approving a name. |

## Enforcement

### Build the tree under limits

Use the Blade lexer and parser with a private restricted compile entry. Built-in
directive and component recognition stays on. No application registrations,
source transforms, external program or loader can enter this path. The private
deny loader can run only the restricted compiler closure. Request facts do not
enter the compiler or executor.

Enforce three separate depth limits during construction. Reserve parser frames
before descending into a body or syntax production. Track structural height
bottom up on each partial node, expression and pattern. Check the enclosing
template depth and the new subtree height before boxing, linking or pushing a
child. Leaves have height one. A parent has one plus its tallest child. Count
the branch, pattern and other recursive wrappers too. A field chain such as
`a.b.c.d` adds a tree level per postfix even when it adds no parser frame.
Grouping consumes syntax depth even if it adds no AST node. Apply these rules
to syntax that admission will reject and to incomplete trees. No error may
leave a too-deep partial tree for recursive drop. Bound compiler and admission
walk stacks separately. A depth check after parsing is not this guard.

The 0.3.2 template parser has a stop-stack limit, and the expression parser has
a recursion limit. The Pratt loop can repeatedly wrap the receiver in a field
without entering another recursive parse (`src/parser.rs:100–110,149–160`,
`src/syntax.rs:330–349,394–400,423–477,638–685`). Ordinary compilation operates
on the resulting tree and then builds side tables (`src/compile.rs:58–90`).

Count Blade tokens and inner syntax tokens separately across the entire compile.
Debit each Blade token before insertion, including text gaps and tokens later
masked or replaced. Debit each inner token before insertion, including tokens
for arguments, patterns, statements and invalid input, and end markers. Do not
reset the syntax token counter at each echo or directive. Also count constructed
AST nodes, including discarded nodes. Charge scan steps for bytes that produce
no token and for revisits. The ordinary lexer builds tokens in stages and fills
text gaps at the end. The inner tokenizer has its own vector and end marker
(`src/lexer.rs:288–318,336–362,668–680`, `src/syntax.rs:220–289`). Checking the
two final vector lengths would miss earlier work and allocations.

### Admit and execute the same program

Admit the final compiled `Program`, not a separate parse or a scan of the
source. Walk its entire executable tree in source order. Check every branch,
body and operand before the first instruction runs. Check arity and enum
payloads as well as node kinds. Reject executable side tables for regions,
captured bodies, layout projections and unchecked optimized instructions.
Do not generate or consume those tables in restricted compilation.

Only admission can construct a private, immutable `CheckedProgram`. It keeps
the exact `Arc<Program>` that passed admission and the matching source and span
map. The restricted executor accepts only that checked handle. It cannot
execute a bare program or enter a selected subtree. It uses only the allowed
dispatch arms and checks runtime types there. It may share primitives such as
HTML escaping and scalar formatting, but not ambient lookup or full evaluator
dispatch. An unrecognized operation, a type mismatch or a cache miss does not
fall back to ordinary rendering.

| Path | 0.3.2 evidence | Restricted rule |
| --- | --- | --- |
| Plain compile | Ordinary inline enters a fresh renderer and obtains the program through the source render path (`src/extend/views.rs:223–228`, `src/render/extension_views.rs:30–38`, `src/render.rs:308–332,363–392`). The direct cache miss path calls `compile_program` (`src/engine/programs.rs:49–56`, `src/extend/source.rs:96–108`). | On a miss, compile the exact bytes with sealed settings, then admit the returned program. The check-only API stops at admission. Rendering preflights its JSON and runs the same checked handle. |
| Prepared or expanded source | Both the plain and expanded source paths call `compile_prepared`, which calls `Loader::compile_with_config` (`src/extend/source.rs:23–32,62–93,153–178`). | No transforms or template registrations in v1. Keep admission after the compile result, not inside the compile closure. Any future admitted expansion must be checked after expansion, with generated spans mapped to the authored call site. |
| Loader cache | The loader can return its own `Arc<Program>` from `compile_with_config` (`src/extend/source.rs:153–178`, `src/loader.rs:203–235`). | The private loader only runs the compiler closure. Never ask an application loader for a program, and never convert an external cache hit into a checked handle. |
| Engine and renderer caches | The environment map is per name, with exact text and file checks. For inline source this is one slot for `<inline>`, not a global one-entry map. The renderer also has a local map. Transformed cache hits may bring their own prepared diagnostic file (`src/engine/programs.rs:15–22,31–92`, `src/render.rs:157–160,363–392`). | Use a separate single slot for admitted inline programs only. The restricted renderer uses no other program map. The hit must match the immutable environment and policy revision, full compile configuration, actual name, file ID and exact prepared bytes. In v1 the name and file are fixed and prepared bytes are the input bytes. Keep the source and span map with the artifact. A digest can accelerate a comparison, not stand in for exact equality. |
| Literal-only, read-only and row paths | Named render can return text or take the read-only path after its own cache lookup. Read-only lookup also supplies `errors`. A loop can run a compiled row program (`src/render.rs:200–245,548–584`, `src/render/read_only.rs:12–75`, `src/compile.rs:58–90`). | None is reachable from the restricted executor. Do not optimize away admission, data-only lookup, budget charges or the output cap. |
| Regions | A selected region resolves a source, gets its program and enters a separate body table. A region can invoke a prologue (`src/render/regions.rs:39–95,207–236`). | Deny the region node and any region table entries. Expose no region selector or direct body entry. Reject before lookup, callbacks or prologues. |
| Lazy and eager block directives | Both are custom blocks in the AST. An eager body captures before its callback. A lazy callback can invoke the body capture later or never invoke it (`src/parser.rs:330–346`, `src/render/directives.rs:239–299,300–383`). | Deny the whole block before callback or capture. A skipped lazy body is not permission to hide a forbidden operation. No body can be handed to the restricted executor outside its owning checked program. |

### Cache

Keep one environment-local slot for admitted inline programs. Check the
immutable environment and policy revision, full compile configuration, actual
name, file ID and exact prepared bytes. The name is `<inline>`, the file ID is
fixed and the prepared bytes are the input bytes. A digest can accelerate a
comparison but cannot substitute for byte equality. Do not use any ordinary
program cache. Do not store request data or request validation results.

Take a strong reference to the matching checked handle during lookup. Publish
that same handle on a successful cold render admission, before evaluation.
Replacement cannot change the program or span map held by a caller. A miss or
eviction repeats compilation and admission. A denied program never runs and
never replaces the previous entry. A render error does not invalidate a
data-independent check. A checked program above the retained byte cap may run
uncached within the call limits. A warm `check_str` can reuse a matching handle.
A cold `check_str` checks without populating the slot.

Keep the mutex only for lookup and publication. Release replaced handles
outside the mutex. A nonblocking permit limits cold compilation. After
acquiring it, recheck the slot and charge that lookup too. If the permit is
unavailable, return a compile-admission `Limit`. Do not wait on another compile.
No loader callback, thread-local invocation record, expiry, diagnostic label
or external cache entry serves as policy evidence. An ordinary environment
has no path to mint a checked handle.

## Work and resource bounds

0.3.2's `Limits` covers depth, output, iterations and expansion. A default
request has no shared budget. The evaluator can treat expansion as a
per-collection limit and cap owned string length without bounding every
borrowed string (`src/engine.rs:30–51,398–411,625–630`,
`src/eval.rs:431–469,1240–1264`). Those are not complete resource bounds.

Build this for 0.4 after WP63 ([#83](https://github.com/bowerbird-si/oxblade/issues/83))
is on main, with the planned `#[non_exhaustive]` changes to `Limits` and
`RequestContext`. WP63 is opt-in in 0.3.x. It adds
`EnvironmentBuilder::work_limit`, `SharedBudget::with_work_limit`,
`RenderBudget::with_work_limit` and `engine::RECOMMENDED_WORK_LIMIT`.
It leaves `Limits` unchanged. The ordinary 0.4 default is planned to be finite.
See `v0.3.3:crates/oxblade/src/engine.rs:30–61,103–122,474–494,1070–1080`
and `v0.3.3:design/decisions/wp63.md:3–27,56–57`. WP63 covers evaluation,
not compilation or request preparation. It is not the restricted policy.

Start four separate work counters at call entry. **P** pays preparation,
**C** pays compilation and admission, **E** pays evaluation through WP63,
and **D** is reserved for a single diagnostic. A render first checks source
size and probes the slot, then preflights JSON, then compiles and admits on a
miss. Check-only has no JSON or evaluation phase. A hit is an exact match
with an admitted artifact, not proof about this call's data. Do not borrow
work from a later phase or credit back a completed charge on failure.

| Entry and slot outcome | Cache lookup | JSON preflight | Numeric validation | Compile, admit, publish | Dispatch | Diagnostic | Boundary tests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `check_str`, cold | P: source length, probe, any byte comparison and permit recheck | None | None for JSON. C: template numeric literals | C: compile and admit. No publication | None | D: first error, resolve location and build message even without an artifact | Empty slot and equal-length mismatch. Last affordable probe, next probe, token and depth boundaries, cold syntax and policy locations |
| `check_str`, warm | P: source length, exact compare and retain handle | None | None. The artifact already passed C | None | None | D: source or lookup failure. No compile errors from an admitted hit | Last affordable exact compare and first over. No JSON, compiler or evaluator activity |
| `render_str`, cold | P: same probe and recheck as cold check | P: visit every object entry and value before compile or dispatch | P: inspect each JSON number. C: template numeric literals | C: compile, admit and publish if it fits | E: one cumulative meter | D: first source, prep, compile, admission or render failure | Exact fit and first over for preflight, numbers, compile and dispatch. Invalid JSON leaves slot unchanged. Cold multiline policy location |
| `render_str`, warm | P: source length, exact compare and retain handle | P: same full walk, even with empty body | P: same validation, even for unused numbers | None | E: same meter, after preflight | D: first source, prep or render failure using the matching location | Warm empty source with large JSON at and over preflight cap. Unused invalid number. Warm runtime and lookup failures. No compiler activity |
| `render_str`, cold, hit on the permit recheck | P: first probe misses, then the recheck after the permit finds another call's publication; P pays both probes | P: one full walk, done before the recheck | P: same validation as cold | None. C stays idle and the found handle is retained | E: same meter, using the retained handle | D: as for a warm render | Miss, preflight, then a concurrent publication of the same source before the permit: both probes and one preflight charged, no compile, dispatch through the retained handle |

Cold and warm describe the slot state before a call. A limit can stop the call
before it proves a hit. For each applicable boundary test, run at the last
accepted charge and one unit or byte over, with an empty slot and a primed slot.
Use test-only ceilings and counters to isolate each boundary. Compile-only
limits do not run on a matching hit. To test them against a populated slot,
use a distinct source and assert the previous handle survives. Verify that
neither successful nor failed preflight consumes evaluation work.

Charge before scanning, copying or allocating. Use checked addition and
multiplication. Charge the worst compared bytes before cache equality. P pays
the cursor, object and array entries, key and string lengths, and number
inspection even when evaluation will not touch the values. C pays lexer
scans and recovery, parsing, compiler and admission walks, source maps,
copies and cache publication. Prepay teardown as each owner is constructed,
under its phase counter. Include partial trees, buffers and evicted artifacts.
The last reference can drop an artifact on a later call. Its teardown credit
travels with it, so cleanup needs no remaining work on that call.

E pays dispatch, expressions, loop setup and iterations, scope, short circuit
steps, lookups, comparisons, scalar formatting and escaping. Charge for the
entries traversed and key and string bytes examined, including failed lookups
and comparisons. Use an explicitly charged object scan or a proven upper
bound for the concrete lookup implementation. Do not assume constant work
from a map lookup. Reserve bytes for growth, copies and temporaries before
allocating. Borrow array elements instead of making an entries vector. Do not
reset E in nested loops, on an empty branch or on error. Keep output,
expansion, frame limits and cumulative allocation separate from work. Buffer
output privately and return it only on success.

The ceilings below are provisional. Measure worst accepted and first rejected
inputs for each row. Record work by counter, peak live bytes and cumulative
allocated bytes separately. Include old artifacts still held by concurrent
calls in peak live bytes and distinguish engine-owned bytes from host input.
Counters bound charged operations and allocations, not allocator overhead,
elapsed time or service capacity.

| Stage | Provisional ceilings | Measurements to set the ceilings |
| --- | --- | --- |
| Inline source | 64 KiB before copying, hashing or lexing. Prepared bytes have the same cap. No expansion. CLI input is capped while reading. | Exact-fit and one-byte-over sources, long equal cache keys, multi-byte and newline-heavy sources |
| Preparation (P) | 1 million work units and 256 KiB cumulative charged allocation. JSON container depth 32 including the root object, 16,384 total values including the root object, 4,096 entries per container, 256 KiB combined UTF-8 bytes of keys and strings, 32 KiB per key or string, and 128 bytes per text-backed number | Cold and warm cache probes. Warm empty-body preflight with wide, deep and string-heavy JSON and numeric length/range boundaries |
| Cold compile and admission (C) | 8 million work units and 16 MiB cumulative charged allocation. At most 8,192 Blade tokens, 8,192 inner syntax tokens and 8,192 AST nodes. Template construction, syntax call depth, constructed tree depth and compiler/admission walk depth each cap at 32 | Cold compile of nested blocks, postfix chains and mixed deep trees, with good and malformed tails. Many small operand regions and one dense region. Lexer recovery near the cap. Include the scan index if used. The ordinary recovery index can allocate 18 `u32`s per suffix position plus a sentinel (`src/lexer/ends.rs:27–57,60–95`). Prefer a bounded fail-fast path on lexical failure |
| Evaluation (E) | One view, depth 32 for evaluator and scope, 10,000 total loop iterations, 16,384 cumulative traversed or expanded entries, 256 KiB output, 1 million work units and 2 MiB cumulative charged allocation | Silent nested loops, repeated long comparisons and key misses, exact-fit escaped output, growth copies and first failing debit |
| Diagnostic (D) | Reserve 128 Ki work units and 1 KiB cumulative charged allocation on entry. Return one message of at most 256 UTF-8 bytes, including location | Cold and warm failures with an exhausted phase, late multibyte column, malformed verbose operands and diagnostic cleanup of rejected partial trees |
| Cache and concurrency | One admitted slot retaining at most 2 MiB of name, source, map and program. One cold compile in flight per environment | Maximum candidate, first uncached size, replacement with live readers and busy permit. A host needs process-wide admission across environments and in-flight calls |

## Data preflight

Accept only a borrowed `serde_json::Map<String, serde_json::Value>` root.
Traverse it with a bounded depth-first cursor before creating an evaluator
or copying data. Check depth before descent and width before traversal. Count
every value, including containers and nulls, and charge keys separately.
Do not serialize the tree to measure it. Do not use the ordinary model
serializer, which calls the model's `Serialize` and can record trusted HTML
provenance (`src/data_json.rs:31–45,81–105`). No supplied key or string has
markup trust.

Classify numbers as signed `i64` integers or finite `f64` floats. Reject every
integer representation outside `i64`, including unused `u64::MAX`. Do not
fall back to float for a failed integer conversion. Ordinary JSON echo does
fall back from `as_i64` to `as_f64` (`src/render.rs:872–889`). Restricted
echo prints signed integers exactly, formats finite floats as scalars, and
prints null as empty text.

Make number inspection bounded under dependency feature unification. The
published crate enables `preserve_order` (`Cargo.toml:278–280`). A downstream
crate can also enable `serde_json/arbitrary_precision`. Use a private
number-only Serde receiver that accepts the primitive integer and float
callbacks or the one borrowed string field of the arbitrary-precision
number. The latter is the number form already recognized in
`src/data_json.rs:285–302`. Pin the supported serializer shapes in tests.
The receiver must not copy, format, or parse a text-backed number before
checking its byte length and charging it to P. Validate JSON number grammar
within that cap. An integer spelling must parse as `i64`. A spelling with a
decimal point or exponent must parse as finite `f64`. Reject unexpected
serializer forms. Do not call conversion or formatting methods that might
scan an unchecked number string. Later use of a validated number can repeat
the bounded decode, charged to E, without copying the tree or retaining
validation in the program cache.

The engine sees the supplied `Number`, not the original JSON bytes. A host
parser that has already rounded an out-of-range integer to a float has lost
its integer spelling. To enforce the integer rule on raw JSON, the host must
preserve integer representations or reject overflow during parsing. Cap the
body and parser depth before calling the engine.

Compare integers exactly and finite floats by their represented values.
For a mixed pair the float must be integral and in `[-2^63, 2^63)`. Convert
that float to `i64` and compare integers. Do not round the integer to `f64`.
Thus `1 == 1.0` is true and `9007199254740993 == 9007199254740992.0` is false.
Use the same comparison for `!=` and negate its result. Other mismatched
scalar categories and collection comparisons are render errors.

## Diagnostics

Both methods return one bounded diagnostic with source name, one-based line
and one-based Unicode scalar column, including on cold rejection. The
published `Error` carries a message and optional byte span, not a resolved
location. `SourceMap::location` supplies the name, line and column
(`src/error.rs:39–63,79–83`, `src/span.rs:9–18,45–54,80–101,123–143`).
Keep the public error shape. Put the resolved location and stable reason in
the bounded message, and keep the span when there is a specific extent.

Retain only a small failure record until returning the error. Stop on the
first failure. Do not allocate lists of recovery diagnostics or produce a
large ordinary error and truncate it later. The ordinary lexer and parser
collect and sort errors before the compiler takes one
(`src/lexer.rs:364–366,692–696`, `src/parser.rs:28–53`,
`src/compile.rs:65–68`). Restricted compilation uses fail-fast diagnostics.
Charge any delimiter probing before doing it. Use fixed reason codes and
bounded formatting. Never include a data value, token spelling, whole line,
enumerated keys, or a render chain.

Reserve D before P, C or E can fail. On a hit use the checked artifact's
map. On a cold failure retain the authored source borrow and the failing
offset until the message is resolved. If no map was built, use D for one
bounded scan of the admitted source prefix, counting CRLF as one newline.
For a bad operand use its start. For a forbidden directive use its opener.
For source size, cache or preflight errors with no source site report
`<inline>` at line 1, column 1 without scanning the input. Clamp an internal
offset to a valid source boundary. No failure requires saving a rejected
artifact in the cache.

Use `Check` for forbidden operations, with a reason such as
`restricted.raw-echo`. Keep `Lex`, `Parse`, `Syntax` and `Compile` for
those failures. Use `Render` for invalid data or runtime types and `Limit`
for exhausted ceilings, each with a stable resource or reason code.

## Public API

Proposed signatures. The associated constructor lives on `EnvironmentBuilder`
but is not a conversion from a configured builder. A restricted environment
cannot be obtained by toggling a flag on a shared application engine.

```rust
/// A built-in policy for untrusted Blade source.
pub struct RestrictedPolicy { /* private */ }

impl RestrictedPolicy {
    /// Selects the fixed v1 language, data rules and resource ceilings.
    pub fn v1() -> Self;
}

/// Builds a string-only environment with no application registrations.
pub struct RestrictedEnvironmentBuilder { /* private */ }

impl EnvironmentBuilder<MemoryLoader> {
    /// Starts a restricted builder with no loader access or inherited registrations.
    pub fn restricted(policy: RestrictedPolicy) -> RestrictedEnvironmentBuilder;
}

impl RestrictedEnvironmentBuilder {
    /// Builds an environment whose policy cannot change.
    pub fn build(self) -> RestrictedEnvironment;
}

/// Evaluates untrusted Blade source over explicit JSON data.
pub struct RestrictedEnvironment { /* private */ }

impl RestrictedEnvironment {
    /// Checks inline source without evaluating it or returning a program.
    /// On failure returns the first bounded diagnostic with source location.
    pub fn check_str(&self, template: &str) -> Result<()>;

    /// Renders inline source over a borrowed JSON object with no request context.
    ///
    /// Interpolation is HTML-escaped. The template's literal markup is not sanitized.
    /// Checks all data on every call, including on a cache hit.
    /// On failure returns a bounded diagnostic with source location and no output.
    pub fn render_str(
        &self,
        template: &str,
        data: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<String>;
}
```

These types live in `engine`. No `Deref` to an ordinary environment, no
`ValueMap` input, no typed serializers, no registration methods and no raw
program API. An ordinary environment continues to support its existing
builders and render calls.

Add `blade:check --restricted <file>…`. The host command reads explicit inputs
with the same source cap, then calls `check_str` under the v1 policy for each file.
It prefixes the returned location with a bounded file label. It reports the
first rejection per input and exits nonzero if any input fails. It does not
inherit the application's render engine, finder, callbacks or registered names.
In the checkout, ordinary `BladeCheck::run` configures an environment and calls
`parse_source` over the discovered inputs
(`v0.3.3:crates/oxblade-laravel/src/commands.rs:74–125`). Restricted checking instead
uses the same compile and admission routine as rendering. Passing it proves
admission, not that any particular input data has the right types or fits a
runtime budget. Leave ordinary `blade:check` unchanged.

## Threat model for restricted environments

- **Assets.** Host code and services, files and configuration, request and
  session data, other tenants' views and input, and bounded per-call compute and
  memory. The app decides which JSON fields the template may see.
- **Attacker.** An untrusted author who chooses source, and possibly a data
  supplier who chooses JSON. Assume repeated inputs, concurrent submissions and
  attempts to exercise cold compilation, branches that look dead, and large
  values in otherwise silent renders.
- **Boundary.** The sealed builder, compile admission, private checked handle,
  restricted operations, data preflight and work accounting are one boundary.
  The process and host selecting the mode are trusted. A caller must not hand
  tenant source to the ordinary environment or send it secrets as JSON.
- **Out of scope.** Browser safety of the author's markup, secrecy of supplied
  fields, timing or other side channels, process isolation, and service-wide
  quotas. Upstream input buffering, JSON parsing, output sanitization and
  scheduling belong to the host. The engine's limits are not timeouts.

## Findings and regressions

Use exact outputs and rejection locations. For policy failures also assert zero
output, no callbacks or loader activity, and no new cache entry. For limits,
assert the resource identifier and the charge at which the call stopped. The
table specifies acceptance targets, not results from an implementation.

| Template or fixture | Data or setup | Required result |
| --- | --- | --- |
| `Hello {{ name }} / {{{ name }}}` | `name = "<&amp;>\"'"` | `Hello &lt;&amp;amp;&gt;&quot;&#039; / &lt;&amp;amp;&gt;&quot;&#039;` |
| `<p title="{{ name }}">{{ name }}</p>` | `name = "<&amp;>\"'"` | `<p title="&lt;&amp;amp;&gt;&quot;&#039;">&lt;&amp;amp;&gt;&quot;&#039;</p>` |
| `A{{-- hidden --}}@verbatim{{ name }}@endverbatim` | Any object | `A{{ name }}`. A supplied value containing `{{ name }}` also prints as text. |
| `<a href="{{ url }}">link</a>` | `url = "/p?a=1&b=2"` | `<a href="/p?a=1&amp;b=2">link</a>`. No scheme or context validation. |
| `@if(false)[a]@elseif(!off && ready)[b]@else[c]@endif` | `off = false`, `ready = true` | `[b]`. With `ready = false`, `[c]`. |
| `@unless(off)[a]@endunless` | `off = false` | `[a]` |
| `{{ rows[0].name }} / {{ missing?.name ?? 'fallback' }} / {{ empty?.[0] ?? 'none' }}` | `rows = [{"name":"A"}]`, `empty = []` | `A / fallback / none` |
| `{{ fields[key] }} / {{ 1 != 2 }} / {{ false \|\| true }} / {{ None }}` | `fields = {"a":"A"}`, `key = "a"` | `A / true / true / ` |
| `@foreach(x in rows)[{{ x }}]@endforeach` | `rows = ["A","<B>"]` | `[A][&lt;B&gt;]` |
| `@forelse(x in rows)[{{ x }}]@empty[{{ x }}]@endforelse[{{ x }}]` | `x = "outer"`, run with `rows = []` and `["inner"]` | `[outer][outer]` and `[inner][outer]`, respectively. |
| `@checked(ok) @selected(ok) @disabled(ok) @readonly(ok) @required(ok) @bool(no)` | `ok = true`, `no = false` | `checked selected disabled readonly required false`. Also test each flag false and `@bool(true)` alone. |
| `{{ errors ?? 'absent' }}/{{ user ?? 'absent' }}@foreach(x in rows)/{{ loop ?? 'absent' }}@endforeach` | `rows = [1]` only | `absent/absent/absent`. Repeat with supplied keys and expect their escaped scalar text. |
| `@class('x')`, `@style('display:none')`, `@class(classes)`, `@style(styles)` | No data required | `Check` at each opener. The same source inside `@verbatim` prints literally and a Blade comment emits nothing. |
| `<p class="x" style="display:none">ok</p>` | Empty object | `<p class="x" style="display:none">ok</p>` |
| `{{ profile.name }}`, `{{ rows }}`, `@foreach(x in rows)[x]@endforeach` | `profile = 0`, `rows = {"a":1}` | Each returns `Render`. No object or collection displays. |
| `{!! None !!}`, `@let(x = 1)`, `@code let x = 1; @endcode`, `@php echo 1; @endphp` | No data | Reject each. PHP is a parse failure. The first three are policy failures on raw echo or code. |
| `{{ [a,a] }}`, `{{ (a,a) }}`, `{{ ({[k]:a}) }}`, `{{ 0..=2 }}`, `@foreach((k,v) in rows)[v]@endforeach` | No data | `Check` for collection, range or pattern, before any lookup. |
| `{{ round(n) }}`, `{{ e(name) }}`, `{{ nl2br(name) }}`, `{{ json(name) }}`, `{{ js(name) }}`, `{{ name.to_uppercase() }}` | No data, then same-named host or data binding canaries in internal tests | `Check` on the call or method. No same-named fallback. |
| `@if(true)[a]@else(true)[b]@endif`, `@if(true)[a]@endif(1)`, `@forelse(x in rows)[a]@empty(true)[b]@endforelse` | Empty object | Reject the operand on each separator or closer. Do not silently drop it during lowering. |
| `@if(false){!! name !!}@endif`, `@forelse(x in rows)[x]@empty{{ e(x) }}@endforelse`, `{{ true \|\| e(x) }}`, `@checked(e(x))` | Nonempty rows where applicable | `Check` on the nested operation, independent of reachability. |
| `@include('row')`, `@includeFirst(['row'])`, `@extends('page')`, `@each('row', rows, 'item', 'raw\|empty')`, `<x-card />`, `@inject(service: Service)`, `@auth[x]@endauth` | No data | `Check` at each opener. No lookup or runtime service call. |
| Internal fixtures `@badge(name)`, `@part(name)[body]@endpart`, `@lazy(name)[body]@endlazy` | Use a test-only compiler driver to exercise admission after expansion. Let badge expand to a raw echo. Populate the region table and register a lazy callback that would skip capture. | Expanded raw echo rejected at the authored call site. Region and lazy block rejected before callbacks. Test direct region selection, eager capture and a loader returning an unchecked cached program. None can start restricted evaluation. Public v1 has no such registrations. |
| `{{ name }}` → `{!! name !!}` → `{{ name }}` | Same inline name, matching-length variants also tested, with concurrent slot replacement and cache eviction | Escaped, rejected, escaped. Failed admission never replaces a good slot. Test exact-byte, file, compile-configuration and policy mismatches with internal cache fixtures. A trusted cache hit cannot satisfy a restricted lookup. |
| `@foreach(x in rows)@if(left == right)@endif⏎@endforeach` (⏎ is a line break, so `@endforeach` stays a directive) | Equal long strings and a small work ceiling with iterations, expansion and output still available | First assert `check_str` accepts the template, then `Limit` for work with zero output. Also test unequal equal-length strings and nested empty-output loops. |
| `{{ n }} / {{ n == 1.0 }} / {{ n != 1.0 }}` | `n = 1` | `1 / true / false`. Also swap comparison operands and run with a float from JSON. |
| `{{ n }} / {{ n == rounded }}` | `n = 9007199254740993`, `rounded = 9007199254740992.0` | `9007199254740993 / false`. Also echo the signed endpoints exactly and test that the positive float `2^63` does not equal `i64::MAX`. |
| Empty source | Prime slot with empty source, then supply a wide object with unused keys and strings. In another run exceed total values with several arrays below the width cap | Isolate each cap. At the cap return empty output. First over is `Limit` in P with no dispatch. C stays idle on the hit. Repeat cold. |
| Empty source | Unused JSON integer `9223372036854775808` or `18446744073709551615`. With arbitrary precision also test `-9223372036854775809`, a plain integer wider than `u64`, and exponent `1e999` with its short spelling | `Render` with a numeric reason and `<inline>` at 1,1 on both cold and warm calls. No float fallback and no dispatch. |
| Empty source | With arbitrary precision, construct `0.` followed by enough digits for 128 bytes and then 129 bytes. Also test a very long representation and malformed internal number text if constructible | Accept the finite 128-byte value. `Limit` before reading the long representation, and reject malformed bounded text. Tests run with ordinary and unified dependency features. |
| `{{ a.b.c… }}` and the same chain with a malformed tail or in a forbidden call | Generate using repeated `.b` segments, with a reduced depth cap and then at full cap. Include nested bodies plus a postfix chain | Accept the last legal construction with matching JSON. The first excessive wrap returns `Limit` before linking it. Partial or denied trees never exceed the bound, including on drop. |
| Repeated `{{--x--}}` with text gaps, one dense echo, and many `{{ a }}` echoes | Isolate Blade token and syntax token caps using internal ceilings. Repeat with an invalid inner token and a near-cap malformed echo that triggers delimiter probing | Debit at creation, including text gaps, invalid tokens and inner end markers. Reject first over the relevant cap or first lexical error. Never accumulate recovery diagnostics. |
| `é⏎β {!! n !!}` and `é⏎β {{ n.field }}` (write CRLF for ⏎) | First source cold in both APIs. For second, run with `n = 0` cold and warm. Exhaust the relevant ordinary counter in separate runs | Cold raw echo reports `<inline>` at 2,3. Wrong receiver reports the start of `n.field` at 2,6 with `Render`. Exhaustion still returns one located `Limit`, within D, with no source or value copied into the message. |
| `{{ name }}` and a long malformed echo source | Separately exceed source, data depth, total nodes, width, scalar bytes, compile work, compile allocation, output and runtime allocation. Use exact-at-limit and first-over cases | The corresponding `Limit` before the next charge or allocation. Fail without committing output. |

Generate the cross-product of node witnesses and these containers. Replace
`BODY` with each allowed node and each denied node or directive. First run
`BODY = {{ '<' }}` and expect `&lt;` plus any literal wrapper bytes in the
table. Then assert the exact output
of each allowed witness or the reason and site of each denied witness. Run
each rejection in a body that would be skipped as well.

| Body position | Template | Data for the selected body |
| --- | --- | --- |
| Root | `BODY` | Empty object |
| If | `@if(on)BODY@endif` | `on = true` |
| Unless | `@unless(off)BODY@endunless` | `off = false` |
| Elseif | `@if(false)@elseif(on)BODY@endif` | `on = true` |
| Else | `@if(false)@else BODY@endif` | Empty object. This row has a leading literal space before the witness |
| Foreach | `@foreach(outer in items)BODY@endforeach` | `items = [1]` |
| Forelse body | `@forelse(outer in items)BODY@empty⏎@endforelse` | `items = [1]` |
| Forelse empty | `@forelse(outer in items)@empty BODY@endforelse` | `items = []`. This row has a leading literal space before the witness |

Use witness data in addition to the data in the table. Insert a line break where needed to keep directive name boundaries.
Include any resulting literal bytes in the expected output. For loops as witnesses,
use a distinct binder and assert restoration of the enclosing binding.
Run both CSS directive witnesses with literal and data operands in every body.
The same spelling wrapped in verbatim or a Blade comment is inert. For constructs with structural placement rules, use a
valid surrounding form, or inject the variant at the internal admission
boundary if the parser cannot put it there. Test every denied condition and
inline or block kind by enum variant, not by one representative name.

For **each** allowed and denied expression, substitute into both echoes, the
if, unless and elseif tests, both loop iterables, and each of the six flag
operands. Also substitute into each operand of every allowed expression:
field receiver, index receiver and key, unary operand, and both sides of each
binary operator. Use type-correct witnesses for output tests and assert `Render` where a permitted expression cannot meet the surrounding type requirement. Include both
optional flags and both short-circuit sides. Exercise every denied operator
and literal or pattern alternative, the zero/two-argument shapes for the flags
and tests, malformed branch order, and both mismatches of loop kind and empty
body. Construct impossible shapes directly in unit tests. Denied parents
never admit a child as a separate unit. Test computed-key, component attribute,
spread, slot and lazy body examples even though their parents are denied.
Assert the compiler and `blade:check --restricted` report the same policy
reason and span for the same valid-syntax source.

Fuzz the restricted source compiler and admission pass with arbitrary UTF-8 and
adversarial syntax near the source limit. Fuzz restricted render over generated
and arbitrary source plus bounded and over-limit JSON trees. Include escaping
differential checks against the reference encoder, data-only lookup canaries,
budget accounting and warm/cold equivalence. Fuzz numeric inspection with and
without arbitrary precision, the bounded first-error path, partial-tree
cleanup and source location resolution. Fuzz cache-key and replacement
sequences with source, configuration and policy mismatches. Treat syntax,
policy, render and limit errors as valid outcomes. Assert no panic, unchecked
entry, cap overrun, raw interpolation or partial output. Use timeouts and a
bounded harness allocation budget. Keep exact byte tests in addition to
canaries.

## Open questions

1. **Is array-only repetition enough?** Keep one borrowed item binding per
   iteration. No map iteration, loop metadata or helper opt-ins. Try the
   representative stored templates against this grammar. Record any template
   that cannot be expressed without a host rewrite and review that use case
   before adding an operation.
2. **Where should the ceilings land?** Measure worst accepted and first
   rejected inputs for cold compile, lexer recovery, warm preflight, silent
   loops and diagnostic cleanup. Record peak live bytes, cumulative allocated
   bytes and work separately. Replace the provisional values from those
   results. Do not add unbounded overrides.
3. **Can the implementation clear release review?** At a pinned revision,
   independently trace both public methods through admission, slot lookup and
   replacement, diagnostics and restricted dispatch. Verify that no ordinary
   or optimized entry can reach restricted execution. An unaccounted path
   stays out or blocks release.

The cache stays one slot per environment. CLI checking stays explicit and per
file. Neither is an open policy choice.

## How a package would use it

Build one restricted environment. Read the stored source and select the JSON
fields to expose. The package does not compile, inspect or cache programs.

```rust
let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();

// Per render, after reading the template and its explicit JSON object.
let html = env.render_str(source, &data)?;
```

If the package validates source on save, call `env.check_str(source)`. Rendering
still enforces the policy. Keep any application-authored template service
separate. No configuration string changes the trust of a stored template.

## Doc changes and release gate

Index this decision in `design/DECISIONS.md`. Add the restricted contract to
the spec and threat model alongside the ordinary trusted-template contract.
Describe the sealed builder, checked program ownership and phase counters in
Architecture. Document the escaping and HTML-context distinction in the API
guide and CLI help. Keep restricted fixtures separate from Blade parity
claims. The brief, spec and fixtures must all reject `@class` and `@style`.

Before release, pin the implementation revision, including the dependency
configurations under review. Require the exact-output, resource-bound and
admission tests and an independent implementation review at that revision.
Trace both public methods through source and data admission, the exact
checked handle and cache replacement, diagnostics on cold and warm failure,
and restricted dispatch or the check-only stop. Check that teardown and
diagnostic work are covered even when another budget is exhausted. A review
of this design, a prototype or tests that only walk hidden AST types do not
clear the release gate.
