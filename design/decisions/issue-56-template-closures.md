# Issue 56: Template closures

2026-12-05. Design only, for review before any code. Answers the eight questions put to the
capture package session. A template closure is a body sub-program of the owning `Program`,
as [WP43 phase 1](wp43-phase1.md) compiles for a region, that a package binds in the view
under a name. Calling the value enters the body with arguments and returns trusted HTML.
The first user is a port of a Blade package whose `@capture` / `@endcapture` pair stores a
block in a variable ([#56]). Laravel 13.45 and that package at 1.1.1 are the oracle: 68
cases in the package's `conformance/cases`, each with the PHP template, the Rust Blade
template and PHP's bytes or error class.

`design/decisions/wp56.md` is taken (migration boundaries), so this note keeps its own name.

## 1. The value

No new `Value` variant. An engine-private `TemplateClosure<'a>` implements `Object`:
`type_name()` is `closure`, `is_callable()` is true, and `display()` is the error in
section 3. `Object` gains one default method that returns the engine's closure handle,
`Option<&TemplateClosure<'a>>`. Only the engine can build the handle, so a package cannot
return one from its own objects. The type has no constructor outside the engine, no
`Serialize`, `Deserialize` or `Shape`, and it is not in `data_json`. It cannot come from
data.

`Object::call` has no renderer. The evaluator therefore checks the callee for an engine
closure before the generic call, and enters the body through a host the renderer lends it:

- **One loan per evaluation.** The renderer's helper `value(eval, expr)` puts `&mut self`
  into `Loan(Cell<Option<&mut Renderer>>)` and runs `eval.with_body_host(&loan, ..)`. The
  cell is the sound form of a mutable slot behind a shared reference: a caller `take()`s the
  renderer and puts it back, so at most one `&mut Renderer` exists. No unsafe code.
- **Same renderer.** On a call the host takes the renderer out, enters the body with it,
  and returns it. Sections, `@parent` offsets, stacks, once keys, fragments, frames and
  program caches are those of the enclosing render, as for an inline region body.
- **Bounded by borrow checking.** While the loan is out, the method that made it cannot
  touch `self`. About 96 evaluator call sites under `render/` move to the helper.
- **Carried, not stored.** The host reference lives for one evaluation, which is shorter
  than `'a`. The evaluator takes it as a parameter on its internal `evaluate`, `call` and
  statement paths. The `Callback` the evaluator hands collection methods carries the same
  reference, so `items.filter(|c| row(c))` reaches a template closure. An expression
  closure stored as a value keeps no host.

The value never outlives its render. It holds `'a` data and no reference to the renderer.
Outside an evaluation with a host (another render, a helper, code that kept the value),
`Object::call` returns a render error: `captured block `hello` is called outside its
render`. It never panics and never touches state that is gone.

Rejected: a fresh `Renderer` per call, on the request's budget and render-state handle as
a standalone region entry. It needs no loan, but a `@section` in the body would not reach
the enclosing view, and each call starts with empty render-local caches.

## 2. The scope snapshot

The copy is taken when the block runs, from the caller evaluator. It is shared and
copy-on-write: the snapshot holds the caller's layer maps and block-binding maps behind
`Rc`, and the evaluator writes through a shared map only after copying it. Cloning the
snapshot copies the small vectors of handles, never the maps. The `loop` variable is
materialised into the snapshot as it was. Request facts stay in the request and are read
at call time, as for any body.

Each definition charges one expansion unit plus one per block binding it retains. A layer
map is charged for its entries once, when it is first shared. A capture inside a loop
then costs per iteration, not per view-data entry. PHP copies a symbol table of N slots
per definition, so this is the same order of work.

The body evaluator is built as `region_body` builds one, over the snapshot instead of a
`ValueMap`. Parameters are bound after it, so they shadow captured names. An assignment in
the body lands in that call's evaluator and is gone when the call returns.

## 3. Calls

- **Depth and work.** Each call enters view depth at the call expression and charges one
  expansion unit for the body, as `region_body` does. A capture that calls itself stops at
  the depth limit. PHP exhausts the stack.
- **Arity.** A missing argument without a default is a render error at the call expression
  that names the closure: `too few arguments to `hello`: 2 required, 1 given`. Extra
  arguments are ignored.
- **Defaults.** Evaluated on each call, for missing arguments only, in declaration order,
  in the snapshot scope. They do not see other parameters. The package hands the default as
  expression text. The engine compiles it against the opener's span, so a syntax error
  points into the template.
- **Result.** Trusted `Html`: the body's bytes with the package's lead and trail text. An
  escaped echo inside the body still escapes. A plain-text render cannot enter a body and
  reports the region error.
- **Charging.** The body's writes charge when they are produced. Every echo of the result
  charges again, as the echo of any HTML value does.
- **Printing.** `{{ hello }}` or `{!! hello !!}` is a render error, mirroring PHP's
  `TypeError`: `captured block `hello` is not printed; call it: `hello()``.
- **Errors.** An error in the body carries the body's frames and the call expression's
  span. Completed effects stay, as in [WP57](wp57-shared-render-state.md).

## 4. Side effects

Nothing runs when the block stands, apart from what the package writes there. On a call
the body's effects happen in body order, between the caller's effects before and after the
call expression:

- `@push` and `@prepend` append on every call.
- `@once` claims its key on the first call. The key follows the implicit-key rule in WP57.
- `@section` registers at call time, so a later `@yield` in the same view shows it, and its
  `@parent` offsets refer to the body's own capture.
- Assignments stay in the call's evaluator.

After an error, completed pushes, once claims and charges stay. An unfinished capture is
not inserted.

## 5. Lifetime

The binding is a view binding: it starts where the block stands and ends with the
enclosing view's nodes. It outlives the `@if`, `@foreach`, `@once`, `@section` or `@push`
body the block stood in, which is PHP's function scope. A block inside a body binds until
that body execution returns. A later block with the same target replaces the binding.

- **`@include`** keeps the caller's evaluator, so the value is visible there unchanged.
  `@includeIsolated` sees it only as given data. The snapshot stays the one taken at the
  definition.
- **A layout** extends the same scope, and Laravel passes a child's variables to its
  layout, so the value is visible there too.
- **Components** receive the value as a prop or attribute and call it in their template.
  A block in slot content binds in the caller, where the slot renders.
- **Containers.** The value can sit in a list or a map and be called through an index.

## 6. Syntax

The native form is `@capture(hello, name, greeting = 'Hello')`. The engine hands the
opener to the package unevaluated and never evaluates the first argument itself. The
package parses the text:

- the first top-level comma splits the target from the parameters;
- the target is a name;
- parameters are comma-separated at top level, respecting quotes, brackets, braces and
  parentheses, and each is `name` or `name = default`;
- a trailing comma is allowed.

The migrator drops `$` from the target and the parameter names, keeps `=`, and converts
the default by the ordinary expression rules (`['k' => 'v']` becomes `{'k': 'v'}`, `null`
becomes `None`). It leaves a TODO for a type declaration, `&`, `...`, a named call
argument, and a target that is not a plain variable. Calls follow the echo rules.

## 7. Whitespace

Opener and closer keep the newline that follows them. Region pairs consume it, so a
closure registration carries its own newline rule, like an inline directive's. The body is
the nodes between the two directives, byte for byte, CRLF included.

The surrounding whitespace belongs to the package, not to the engine. The PHP directive's
compiled code writes eight spaces after its opener, a newline and twelve spaces before its
closer, and eight spaces after the closer. The package passes the first two as the
closure's lead and trail text and writes the last where the block stands. The engine's part
is to keep the body verbatim.

## 8. Checker

- The body is checked once, in the caller's scope with the parameters bound. A parameter
  is typed from its default when that type is known (`'Hello'`, `5`, `true`, a list or map
  literal), and unknown otherwise. The registration can declare fixed types instead.
- After the block the target has the closure's type for the rest of the view, as at
  runtime. Before it the target is unbound, so a call there is the ordinary undefined-name
  error.
- A call is checked for arity: too few arguments is an error, extra arguments are allowed,
  and argument types are not checked, because template values are dynamic.
- Printing the value without calling it is an error.
- The rest of the opener is the package's text and stays unchecked.

## Registration sketch

Signatures only, in the style of [WP43](wp43.md). The registration joins `CompileConfig`
and the program cache key as region registrations do.

```rust,ignore
// EnvironmentBuilder, also used by the Laravel adapter and the package snapshot
fn closure_directive(self, open: &str, close: &str, reg: Registration,
    define: impl Fn(&mut ClosureSite<'_, '_>) -> Result<Option<ViewBinding<'_>>>
        + Send + Sync + 'static) -> Result<Self>;

// ClosureSite: one occurrence of the block while its view renders
fn opener(&self) -> (&str, Span);                  // as written, trimmed
fn span(&self) -> Span;
fn request(&self) -> &RequestContext<'_>;
fn caller(&self, name: &str) -> Option<Value<'_>>;  // a visible binding
fn closure(&self, spec: ClosureSpec<'_>) -> Result<Value<'_>>;
fn out(&mut self) -> &mut DirectiveOutput<'_>;

// ClosureSpec and ClosureParameter
struct ClosureSpec<'s> { name: &'s str, parameters: &'s [ClosureParameter<'s>],
    lead: &'s str, trail: &'s str }
struct ClosureParameter<'s> { name: &'s str, default: Option<&'s str> }

// ViewBinding: bound until the end of the enclosing view
struct ViewBinding<'a> { name: String, value: Value<'a> }
```

## Test plan

- The 68 Laravel-checked cases, byte for byte or by error class: whitespace and CRLF,
  nesting, loop snapshots, blocks inside `@if`, `@foreach`, `@once` and `@section`, a push,
  a once and a section in a body, an include, defaults, arity, printing without a call.
- Engine limits: recursion stops at the depth limit, a loop of definitions charges per
  iteration, each echo charges, a body error keeps its frames and the call span.
- Boundaries: a value called after its render errors, a call from an expression closure
  inside a collection callback works, a plain-text render refuses the body.
- `scripts/kit ci` and `conformance/generate.sh --check` give byte-identical output without
  the registration, and the compile cache key changes with the registration's id or version.

## Open questions

1. Is the per-evaluation loan acceptable, or should sections and fragments move onto the
   render-state handle so a call can use a fresh renderer?
2. Does an echo of a result charge a second time, or should the first unchanged echo be
   free, as `DirectiveOutput::write_body` is?
3. Should the migrator rule for this pair ship with the engine work or with the package?

[#56]: https://github.com/bowerbird-si/oxblade/issues/56
