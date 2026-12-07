//! Source-spanned template and expression syntax.

use crate::span::Span;

/// A parsed source.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// Range of the entire template.
    pub span: Span,
    /// Top-level nodes in source order.
    pub nodes: Vec<Node>,
}

/// A template node and its full source range.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Source extent, including closing marker for a block.
    pub span: Span,
    /// Template operation.
    pub kind: NodeKind,
}

/// An expression and its source range.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    /// Source extent.
    pub span: Span,
    /// Expression operation.
    pub kind: ExprKind,
}

/// A binding or match pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    /// Source extent.
    pub span: Span,
    /// Pattern operation.
    pub kind: PatternKind,
}

/// A statement and its source range.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// Source extent.
    pub span: Span,
    /// Statement operation.
    pub kind: StmtKind,
}

/// A Rust-style block with an optional tail expression.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Statements in execution order.
    pub statements: Vec<Stmt>,
    /// Value of the block, if present.
    pub tail: Option<Box<Expr>>,
}

/// A match arm evaluated in source order.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    /// Pattern to test.
    pub pattern: Pattern,
    /// Optional boolean guard.
    pub guard: Option<Expr>,
    /// Result expression.
    pub value: Expr,
}

/// A prop, aware or injected binding declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDecl {
    /// Binding name.
    pub name: String,
    /// Type spelling, when supplied.
    pub ty: Option<String>,
    /// Default value, when supplied.
    pub default: Option<Expr>,
    /// Source extent.
    pub span: Span,
}

/// A conditional branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    /// Test, or no test for the final else.
    pub test: Option<Condition>,
    /// Branch content.
    pub body: Vec<Node>,
    /// Branch opening marker.
    pub span: Span,
}

/// A typed condition and its operands.
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    /// Conditional operation.
    pub kind: ConditionKind,
    /// Operands in source order.
    pub args: Vec<Expr>,
}

/// A switch label and its fall-through body.
#[derive(Clone, Debug, PartialEq)]
pub struct SwitchArm {
    /// Case expression, or no expression for default.
    pub test: Option<Expr>,
    /// Case content.
    pub body: Vec<Node>,
    /// Label source extent.
    pub span: Span,
}

/// One branch in a conditional push.
#[derive(Clone, Debug, PartialEq)]
pub struct PushBranch {
    /// Test, or no test for the final else.
    pub condition: Option<Expr>,
    /// Stack name expression.
    pub stack: Expr,
    /// Content to push.
    pub body: Vec<Node>,
    /// Branch opening marker.
    pub span: Span,
}

/// An invocation written as an x-tag.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// Component name, including any namespace.
    pub name: String,
    /// Attributes in source order.
    pub attributes: Vec<ComponentAttr>,
    /// Default and named slot content.
    pub body: Vec<Node>,
    /// Whether the call used a self-closing tag.
    pub self_closing: bool,
}

/// A named slot written as an x-slot tag.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// Name encoded in the tag name, if present.
    pub name: Option<String>,
    /// Attributes including any explicit name binding.
    pub attributes: Vec<ComponentAttr>,
    /// Slot content.
    pub body: Vec<Node>,
    /// Whether the tag was self-closing.
    pub self_closing: bool,
}

/// An attribute on a component or slot tag.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentAttr {
    /// Source extent.
    pub span: Span,
    /// Attribute operation.
    pub kind: ComponentAttrKind,
}

/// Operands of a helper or method call.
#[derive(Clone, Debug, PartialEq)]
pub struct CallArgs {
    /// Explicit turbofish type spellings.
    pub types: Vec<String>,
    /// Positional and named operands.
    pub values: Vec<Expr>,
}

/// The spelling and trust mode of an echo.
#[derive(Clone, Debug, PartialEq, Copy, Eq)]
#[non_exhaustive]
pub enum EchoKind {
    /// Double-brace escaped echo.
    Escaped,
    /// Trusted raw echo.
    Raw,
    /// Triple-brace escaped echo.
    Legacy,
}

/// A constant in a template expression.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Literal {
    /// The None literal.
    Null,
    /// Boolean.
    Bool(bool),
    /// Signed integer.
    Int(i64),
    /// Floating-point number.
    Float(f64),
    /// Decoded string.
    String(String),
}

/// Prefix operation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum UnaryOp {
    /// Boolean negation.
    Not,
    /// Numeric negation.
    Negate,
}

/// Infix operation in precedence-independent form.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BinaryOp {
    /// Missing-value fallback.
    Coalesce,
    /// Logical or.
    Or,
    /// Logical and.
    And,
    /// Strict equality.
    Eq,
    /// Strict inequality.
    Ne,
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
    /// Exclusive or.
    Xor,
    /// Addition or string concatenation.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Division.
    Div,
    /// Remainder.
    Rem,
}

/// Assignment operation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AssignOp {
    /// Simple assignment.
    Set,
    /// Add and assign.
    Add,
    /// Subtract and assign.
    Sub,
    /// Multiply and assign.
    Mul,
    /// Divide and assign.
    Div,
    /// Take remainder and assign.
    Rem,
    /// Exclusive or and assign.
    Xor,
}

/// A map key expression or an already-known key.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MapKey {
    /// Literal key, including identifiers and keywords.
    Static(String),
    /// Key evaluated at runtime.
    Computed(Expr),
}

/// Forms of binding and match patterns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PatternKind {
    /// Named binding.
    Binding(String),
    /// Ignore the value.
    Wildcard,
    /// Match a literal.
    Literal(Literal),
    /// Match a qualified constant or enum case.
    Path(Vec<String>),
    /// Tuple destructuring.
    Tuple(Vec<Pattern>),
    /// List destructuring.
    List(Vec<Pattern>),
    /// Match any alternative.
    Or(Vec<Pattern>),
}

/// Expressions evaluated by the engine.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ExprKind {
    /// A constant.
    Literal(Literal),
    /// Variable, qualified constant, or callable path.
    Path(Vec<String>),
    /// List items.
    List(Vec<Expr>),
    /// Tuple items.
    Tuple(Vec<Expr>),
    /// Ordered map entries.
    Map(Vec<(MapKey, Expr)>),
    /// PHP-style conditional class or style entry.
    ConditionalEntry {
        /// Candidate class or style.
        value: Box<Expr>,
        /// Boolean predicate.
        condition: Box<Expr>,
    },
    /// A named call operand.
    NamedArgument {
        /// Parameter name.
        name: String,
        /// Supplied value.
        value: Box<Expr>,
    },
    /// Field access.
    Field {
        /// Value being accessed.
        receiver: Box<Expr>,
        /// Field name.
        name: String,
        /// Whether missing receivers short-circuit.
        optional: bool,
    },
    /// Indexed access.
    Index {
        /// Value being indexed.
        receiver: Box<Expr>,
        /// Key or numeric index.
        index: Box<Expr>,
        /// Whether missing receivers short-circuit.
        optional: bool,
    },
    /// Function or closure invocation.
    Call {
        /// Callable expression.
        callee: Box<Expr>,
        /// Arguments and type arguments.
        args: CallArgs,
    },
    /// Method call.
    Method {
        /// Method receiver.
        receiver: Box<Expr>,
        /// Method name.
        name: String,
        /// Whether missing receivers short-circuit.
        optional: bool,
        /// Arguments and type arguments.
        args: CallArgs,
    },
    /// Postfix failure propagation.
    Try(Box<Expr>),
    /// Explicit numeric cast.
    Cast {
        /// Value to convert.
        value: Box<Expr>,
        /// Target type spelling.
        ty: String,
    },
    /// Prefix operation.
    Unary {
        /// Operator.
        op: UnaryOp,
        /// Operand.
        value: Box<Expr>,
    },
    /// Infix operation.
    Binary {
        /// Operator.
        op: BinaryOp,
        /// Left operand.
        left: Box<Expr>,
        /// Right operand.
        right: Box<Expr>,
    },
    /// An exclusive or inclusive range.
    Range {
        /// Optional lower endpoint.
        start: Option<Box<Expr>>,
        /// Optional upper endpoint.
        end: Option<Box<Expr>>,
        /// Whether the upper endpoint is included.
        inclusive: bool,
    },
    /// Conditional expression with block bodies.
    If {
        /// Boolean condition.
        test: Box<Expr>,
        /// True branch.
        then: Block,
        /// Else block or nested if.
        otherwise: Option<Box<Expr>>,
    },
    /// A block expression.
    Block(Block),
    /// Pattern match expression.
    Match {
        /// Scrutinee.
        value: Box<Expr>,
        /// Arms in source order.
        arms: Vec<MatchArm>,
    },
    /// A closure with expression or block body.
    Closure {
        /// Parameters.
        params: Vec<Pattern>,
        /// Body expression.
        body: Box<Expr>,
    },
}

/// Operations allowed inside a code block.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StmtKind {
    /// Declares a binding.
    Let {
        /// Binding pattern.
        pattern: Pattern,
        /// Whether the binding can be reassigned.
        mutable: bool,
        /// Optional Rust type spelling.
        ty: Option<String>,
        /// Initializer.
        value: Expr,
    },
    /// Updates a binding or indexed location.
    Assign {
        /// Assignment target.
        target: Expr,
        /// Assignment operator.
        op: AssignOp,
        /// New value or operand.
        value: Expr,
    },
    /// Expression evaluated for side effects.
    Expr(Expr),
    /// Iterates inside a code block.
    For {
        /// Item binding.
        pattern: Pattern,
        /// Items to iterate.
        iterable: Expr,
        /// Loop body.
        body: Block,
    },
    /// Loops inside a code block.
    While {
        /// Boolean condition.
        test: Expr,
        /// Loop body.
        body: Block,
    },
    /// Leaves the nearest code loop.
    Break,
    /// Continues the nearest code loop.
    Continue,
}

/// Component attribute forms.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ComponentAttrKind {
    /// Quoted or unquoted attribute, optionally containing echoes.
    Literal {
        /// Literal attribute name.
        name: String,
        /// Interpolated value.
        parts: Vec<AttributePart>,
    },
    /// An expression-valued attribute.
    Bound {
        /// Attribute name without its colon.
        name: String,
        /// Bound expression.
        value: Expr,
    },
    /// A binding written as :$name.
    Shorthand(String),
    /// An Alpine-style escaped colon attribute.
    Escaped {
        /// Name with the first colon removed.
        name: String,
        /// Optional interpolated value.
        parts: Option<Vec<AttributePart>>,
    },
    /// An attribute without a value.
    Bare(String),
    /// An echoed attribute bag.
    Spread(Expr),
    /// An on-tag class directive.
    Class(Expr),
    /// An on-tag style directive.
    Style(Expr),
}

/// One part of a literal component attribute.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AttributePart {
    /// Literal substring.
    Text(String),
    /// Interpolated expression.
    Echo(EchoKind, Expr),
}

/// The spelling of a template iteration.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LoopKind {
    /// Range-style iteration.
    For,
    /// Collection iteration.
    Foreach,
    /// Collection iteration with an empty branch.
    Forelse,
}

/// How a captured section is stored and emitted.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SectionEnd {
    /// Normal section end.
    Stop,
    /// End and render the section.
    Show,
    /// Append to the section.
    Append,
    /// Replace the section.
    Overwrite,
}

/// Template conditional operations.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ConditionKind {
    /// The @if condition.
    If,
    /// The @unless condition.
    Unless,
    /// The @isset condition.
    Isset,
    /// The @empty condition.
    Empty,
    /// The @auth condition.
    Auth,
    /// The @guest condition.
    Guest,
    /// The @can condition.
    Can,
    /// The @cannot condition.
    Cannot,
    /// The @canany condition.
    CanAny,
    /// The @env condition.
    Env,
    /// The @production condition.
    Production,
    /// The @session condition.
    Session,
    /// The @context condition.
    Context,
    /// The @hassection condition.
    HasSection,
    /// The @sectionmissing condition.
    SectionMissing,
    /// The @hasstack condition.
    HasStack,
    /// The @error condition.
    Error,
    /// A registered condition.
    Custom {
        /// Canonical registered name.
        name: String,
        /// Whether this invocation used unless.
        negated: bool,
    },
}

/// Capture and grouping modes for Blade block directives.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BlockKind {
    /// The @once block.
    Once,
    /// The @push block.
    Push,
    /// The @pushonce block.
    PushOnce,
    /// The @prepend block.
    Prepend,
    /// The @prependonce block.
    PrependOnce,
    /// The @fragment block.
    Fragment,
    /// The @component block.
    Component,
    /// The @componentfirst block.
    ComponentFirst,
    /// The @slot block.
    Slot,
    /// The @lang block.
    Lang,
    /// An application-registered function that receives the rendered block.
    Custom(String),
}

/// Single Blade directive operations.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum InlineKind {
    /// The @extends directive.
    Extends,
    /// The @extendsfirst directive.
    ExtendsFirst,
    /// The @yield directive.
    Yield,
    /// The @parent directive.
    Parent,
    /// The @include directive.
    Include,
    /// The @includeif directive.
    IncludeIf,
    /// The @includewhen directive.
    IncludeWhen,
    /// The @includeunless directive.
    IncludeUnless,
    /// The @includefirst directive.
    IncludeFirst,
    /// The @includeisolated directive.
    IncludeIsolated,
    /// The @each directive.
    Each,
    /// The @stack directive.
    Stack,
    /// The @class directive.
    Class,
    /// The @style directive.
    Style,
    /// The @checked directive.
    Checked,
    /// The @selected directive.
    Selected,
    /// The @disabled directive.
    Disabled,
    /// The @readonly directive.
    Readonly,
    /// The @required directive.
    Required,
    /// The @bool directive.
    Bool,
    /// The @csrf directive.
    Csrf,
    /// The @method directive.
    Method,
    /// The @json directive.
    Json,
    /// The @js directive.
    Js,
    /// The @lang directive.
    Lang,
    /// The @choice directive.
    Choice,
    /// The @vite directive.
    Vite,
    /// The @vitereactrefresh directive.
    ViteReactRefresh,
    /// Vite font asset tags.
    Fonts,
    /// The @dump directive.
    Dump,
    /// The @dd directive.
    Dd,
    /// The @unset directive.
    Unset,
    /// The @break directive.
    Break,
    /// The @continue directive.
    Continue,
    /// The @slot directive.
    Slot,
    /// A registered inline directive.
    Custom(String),
}

/// A registered region's syntax, shared with the owning program's body table.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionNode {
    /// Opening directive spelling without the @.
    pub kind: String,
    /// Opening directive and argument span.
    pub opener: Span,
    /// Closing directive span.
    pub closer: Span,
    /// Opening operands in source order.
    pub args: std::sync::Arc<[Expr]>,
    /// Region body, evaluated independently of the caller.
    pub body: std::sync::Arc<[Node]>,
}

/// Template operations.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NodeKind {
    /// Literal output, including the body of verbatim.
    Text(String),
    /// Render an expression.
    Echo(EchoKind, Expr),
    /// A removed Blade comment.
    Comment,
    /// A typed single directive.
    Inline {
        /// Directive operation.
        kind: InlineKind,
        /// Operands.
        args: Vec<Expr>,
        /// Opaque source range for directive expansion.
        raw_args: Option<Span>,
    },
    /// An ordered conditional chain.
    Conditional(Vec<Branch>),
    /// A Blade for, foreach or forelse block.
    Loop {
        /// Loop spelling.
        kind: LoopKind,
        /// Item binding.
        pattern: Pattern,
        /// Items to iterate.
        iterable: Expr,
        /// Loop content.
        body: Vec<Node>,
        /// Optional empty fallback.
        empty: Option<Vec<Node>>,
    },
    /// A Blade while block.
    While {
        /// Boolean test.
        test: Expr,
        /// Loop content.
        body: Vec<Node>,
    },
    /// A fall-through switch.
    Switch {
        /// Value to compare.
        value: Expr,
        /// Cases in order.
        arms: Vec<SwitchArm>,
    },
    /// A code or let directive.
    Code(Vec<Stmt>),
    /// A capture or grouping directive.
    Block {
        /// Directive operation.
        kind: BlockKind,
        /// Opening operands.
        args: Vec<Expr>,
        /// Nested content.
        body: Vec<Node>,
    },
    /// An independently enterable region invocation.
    Region(RegionNode),
    /// A layout section.
    Section {
        /// Section name.
        name: Expr,
        /// Inline content, if supplied.
        content: Option<Expr>,
        /// Captured content for block form.
        body: Vec<Node>,
        /// How the section terminates.
        end: SectionEnd,
    },
    /// Conditional stack captures in branch order.
    PushIf(Vec<PushBranch>),
    /// Component prop declarations.
    Props(Vec<FieldDecl>),
    /// Inherited prop declarations.
    Aware(Vec<FieldDecl>),
    /// Injected service binding.
    Inject(FieldDecl),
    /// A validated Rust-style import tree, kept in source spelling.
    Use(String),
    /// A component tag call.
    Component(Component),
    /// A named slot tag.
    Slot(Slot),
}

/// Canonical names understood by the Blade lexer and template parser.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DirectiveName {
    /// The `@if` directive.
    If,
    /// The `@elseif` directive.
    Elseif,
    /// The `@else` directive.
    Else,
    /// The `@endif` directive.
    Endif,
    /// The `@unless` directive.
    Unless,
    /// The `@endunless` directive.
    Endunless,
    /// The `@isset` directive.
    Isset,
    /// The `@endisset` directive.
    Endisset,
    /// The `@empty` directive.
    Empty,
    /// The `@endempty` directive.
    Endempty,
    /// The `@switch` directive.
    Switch,
    /// The `@case` directive.
    Case,
    /// The `@default` directive.
    Default,
    /// The `@endswitch` directive.
    Endswitch,
    /// The `@auth` directive.
    Auth,
    /// The `@elseauth` directive.
    Elseauth,
    /// The `@endauth` directive.
    Endauth,
    /// The `@guest` directive.
    Guest,
    /// The `@elseguest` directive.
    Elseguest,
    /// The `@endguest` directive.
    Endguest,
    /// The `@can` directive.
    Can,
    /// The `@elsecan` directive.
    Elsecan,
    /// The `@endcan` directive.
    Endcan,
    /// The `@cannot` directive.
    Cannot,
    /// The `@elsecannot` directive.
    Elsecannot,
    /// The `@endcannot` directive.
    Endcannot,
    /// The `@canany` directive.
    CanAny,
    /// The `@elsecanany` directive.
    Elsecanany,
    /// The `@endcanany` directive.
    Endcanany,
    /// The `@env` directive.
    Env,
    /// The `@endenv` directive.
    Endenv,
    /// The `@production` directive.
    Production,
    /// The `@endproduction` directive.
    Endproduction,
    /// The `@session` directive.
    Session,
    /// The `@endsession` directive.
    Endsession,
    /// The `@context` directive.
    Context,
    /// The `@endcontext` directive.
    Endcontext,
    /// The `@hassection` directive.
    HasSection,
    /// The `@sectionmissing` directive.
    SectionMissing,
    /// The `@hasstack` directive.
    HasStack,
    /// The `@foreach` directive.
    Foreach,
    /// The `@endforeach` directive.
    Endforeach,
    /// The `@forelse` directive.
    Forelse,
    /// The `@endforelse` directive.
    Endforelse,
    /// The `@for` directive.
    For,
    /// The `@endfor` directive.
    Endfor,
    /// The `@while` directive.
    While,
    /// The `@endwhile` directive.
    Endwhile,
    /// The `@break` directive.
    Break,
    /// The `@continue` directive.
    Continue,
    /// The `@let` directive.
    Let,
    /// The `@code` directive.
    Code,
    /// The `@endcode` directive.
    Endcode,
    /// The `@php` directive.
    Php,
    /// The `@endphp` directive.
    Endphp,
    /// The `@verbatim` directive.
    Verbatim,
    /// The `@endverbatim` directive.
    Endverbatim,
    /// The `@unset` directive.
    Unset,
    /// The `@use` directive.
    Use,
    /// The `@inject` directive.
    Inject,
    /// The `@class` directive.
    Class,
    /// The `@style` directive.
    Style,
    /// The `@checked` directive.
    Checked,
    /// The `@selected` directive.
    Selected,
    /// The `@disabled` directive.
    Disabled,
    /// The `@readonly` directive.
    Readonly,
    /// The `@required` directive.
    Required,
    /// The `@bool` directive.
    Bool,
    /// The `@csrf` directive.
    Csrf,
    /// The `@method` directive.
    Method,
    /// The `@error` directive.
    Error,
    /// The `@enderror` directive.
    Enderror,
    /// The `@json` directive.
    Json,
    /// The `@js` directive.
    Js,
    /// The `@include` directive.
    Include,
    /// The `@includeif` directive.
    IncludeIf,
    /// The `@includewhen` directive.
    IncludeWhen,
    /// The `@includeunless` directive.
    IncludeUnless,
    /// The `@includefirst` directive.
    IncludeFirst,
    /// The `@includeisolated` directive.
    IncludeIsolated,
    /// The `@each` directive.
    Each,
    /// The `@extends` directive.
    Extends,
    /// The `@extendsfirst` directive.
    ExtendsFirst,
    /// The `@section` directive.
    Section,
    /// The `@endsection` directive.
    Endsection,
    /// The `@stop` directive.
    Stop,
    /// The `@show` directive.
    Show,
    /// The `@append` directive.
    Append,
    /// The `@overwrite` directive.
    Overwrite,
    /// The `@yield` directive.
    Yield,
    /// The `@parent` directive.
    Parent,
    /// The `@push` directive.
    Push,
    /// The `@endpush` directive.
    Endpush,
    /// The `@prepend` directive.
    Prepend,
    /// The `@endprepend` directive.
    Endprepend,
    /// The `@pushonce` directive.
    PushOnce,
    /// The `@endpushonce` directive.
    Endpushonce,
    /// The `@prependonce` directive.
    PrependOnce,
    /// The `@endprependonce` directive.
    Endprependonce,
    /// The `@pushif` directive.
    PushIf,
    /// The `@elsepushif` directive.
    ElsePushIf,
    /// The `@elsepush` directive.
    ElsePush,
    /// The `@endpushif` directive.
    Endpushif,
    /// The `@stack` directive.
    Stack,
    /// The `@once` directive.
    Once,
    /// The `@endonce` directive.
    Endonce,
    /// The `@fragment` directive.
    Fragment,
    /// The `@endfragment` directive.
    Endfragment,
    /// The `@props` directive.
    Props,
    /// The `@aware` directive.
    Aware,
    /// The `@component` directive.
    Component,
    /// The `@endcomponent` directive.
    Endcomponent,
    /// The `@componentfirst` directive.
    ComponentFirst,
    /// The `@endcomponentfirst` directive.
    Endcomponentfirst,
    /// The `@slot` directive.
    Slot,
    /// The `@endslot` directive.
    Endslot,
    /// The `@lang` directive.
    Lang,
    /// The `@endlang` directive.
    Endlang,
    /// The `@choice` directive.
    Choice,
    /// The `@vite` directive.
    Vite,
    /// The `@vitereactrefresh` directive.
    ViteReactRefresh,
    /// Vite font asset tags.
    Fonts,
    /// The `@dump` directive.
    Dump,
    /// The `@dd` directive.
    Dd,
    /// An application-registered region opener (opening and closing spellings).
    RegionOpen(String, String),
    /// An application-registered region closer.
    RegionClose(String),
    /// An application-registered closure opener (opening and closing spellings).
    ClosureOpen(String, String),
    /// An application-registered closure closer.
    ClosureClose(String),
    /// An application-registered single directive.
    Custom(String),
    /// An application-registered block opener and its matching closing name.
    CustomBlock(String, String),
    /// A closing name used by one or more application-registered blocks.
    EndCustomBlock(String),
    /// An application-registered conditional opener.
    Condition(String),
    /// An application-registered conditional's negated opener.
    UnlessCondition(String),
    /// An application-registered conditional's alternate branch.
    ElseCondition(String),
    /// An application-registered conditional's closing directive.
    EndCondition(String),
}

impl DirectiveName {
    pub(crate) fn builtin(name: &str) -> Option<Self> {
        Some(match name {
            "if" => Self::If,
            "elseif" => Self::Elseif,
            "else" => Self::Else,
            "endif" => Self::Endif,
            "unless" => Self::Unless,
            "endunless" => Self::Endunless,
            "isset" => Self::Isset,
            "endisset" => Self::Endisset,
            "empty" => Self::Empty,
            "endempty" => Self::Endempty,
            "switch" => Self::Switch,
            "case" => Self::Case,
            "default" => Self::Default,
            "endswitch" => Self::Endswitch,
            "auth" => Self::Auth,
            "elseauth" => Self::Elseauth,
            "endauth" => Self::Endauth,
            "guest" => Self::Guest,
            "elseguest" => Self::Elseguest,
            "endguest" => Self::Endguest,
            "can" => Self::Can,
            "elsecan" => Self::Elsecan,
            "endcan" => Self::Endcan,
            "cannot" => Self::Cannot,
            "elsecannot" => Self::Elsecannot,
            "endcannot" => Self::Endcannot,
            "canany" => Self::CanAny,
            "elsecanany" => Self::Elsecanany,
            "endcanany" => Self::Endcanany,
            "env" => Self::Env,
            "endenv" => Self::Endenv,
            "production" => Self::Production,
            "endproduction" => Self::Endproduction,
            "session" => Self::Session,
            "endsession" => Self::Endsession,
            "context" => Self::Context,
            "endcontext" => Self::Endcontext,
            "hassection" => Self::HasSection,
            "sectionmissing" => Self::SectionMissing,
            "hasstack" => Self::HasStack,
            "foreach" => Self::Foreach,
            "endforeach" => Self::Endforeach,
            "forelse" => Self::Forelse,
            "endforelse" => Self::Endforelse,
            "for" => Self::For,
            "endfor" => Self::Endfor,
            "while" => Self::While,
            "endwhile" => Self::Endwhile,
            "break" => Self::Break,
            "continue" => Self::Continue,
            "let" => Self::Let,
            "code" => Self::Code,
            "endcode" => Self::Endcode,
            "php" => Self::Php,
            "endphp" => Self::Endphp,
            "verbatim" => Self::Verbatim,
            "endverbatim" => Self::Endverbatim,
            "unset" => Self::Unset,
            "use" => Self::Use,
            "inject" => Self::Inject,
            "class" => Self::Class,
            "style" => Self::Style,
            "checked" => Self::Checked,
            "selected" => Self::Selected,
            "disabled" => Self::Disabled,
            "readonly" => Self::Readonly,
            "required" => Self::Required,
            "bool" => Self::Bool,
            "csrf" => Self::Csrf,
            "method" => Self::Method,
            "error" => Self::Error,
            "enderror" => Self::Enderror,
            "json" => Self::Json,
            "js" => Self::Js,
            "include" => Self::Include,
            "includeif" => Self::IncludeIf,
            "includewhen" => Self::IncludeWhen,
            "includeunless" => Self::IncludeUnless,
            "includefirst" => Self::IncludeFirst,
            "includeisolated" => Self::IncludeIsolated,
            "each" => Self::Each,
            "extends" => Self::Extends,
            "extendsfirst" => Self::ExtendsFirst,
            "section" => Self::Section,
            "endsection" => Self::Endsection,
            "stop" => Self::Stop,
            "show" => Self::Show,
            "append" => Self::Append,
            "overwrite" => Self::Overwrite,
            "yield" => Self::Yield,
            "parent" => Self::Parent,
            "push" => Self::Push,
            "endpush" => Self::Endpush,
            "prepend" => Self::Prepend,
            "endprepend" => Self::Endprepend,
            "pushonce" => Self::PushOnce,
            "endpushonce" => Self::Endpushonce,
            "prependonce" => Self::PrependOnce,
            "endprependonce" => Self::Endprependonce,
            "pushif" => Self::PushIf,
            "elsepushif" => Self::ElsePushIf,
            "elsepush" => Self::ElsePush,
            "endpushif" => Self::Endpushif,
            "stack" => Self::Stack,
            "once" => Self::Once,
            "endonce" => Self::Endonce,
            "fragment" => Self::Fragment,
            "endfragment" => Self::Endfragment,
            "props" => Self::Props,
            "aware" => Self::Aware,
            "component" => Self::Component,
            "endcomponent" => Self::Endcomponent,
            "componentfirst" => Self::ComponentFirst,
            "endcomponentfirst" => Self::Endcomponentfirst,
            "slot" => Self::Slot,
            "endslot" => Self::Endslot,
            "lang" => Self::Lang,
            "endlang" => Self::Endlang,
            "choice" => Self::Choice,
            "vite" => Self::Vite,
            "vitereactrefresh" => Self::ViteReactRefresh,
            "fonts" => Self::Fonts,
            "dump" => Self::Dump,
            "dd" => Self::Dd,
            _ => return None,
        })
    }

    /// Returns the canonical spelling without the leading @.
    pub fn spelling(&self) -> String {
        match self {
            Self::If => "if".into(),
            Self::Elseif => "elseif".into(),
            Self::Else => "else".into(),
            Self::Endif => "endif".into(),
            Self::Unless => "unless".into(),
            Self::Endunless => "endunless".into(),
            Self::Isset => "isset".into(),
            Self::Endisset => "endisset".into(),
            Self::Empty => "empty".into(),
            Self::Endempty => "endempty".into(),
            Self::Switch => "switch".into(),
            Self::Case => "case".into(),
            Self::Default => "default".into(),
            Self::Endswitch => "endswitch".into(),
            Self::Auth => "auth".into(),
            Self::Elseauth => "elseauth".into(),
            Self::Endauth => "endauth".into(),
            Self::Guest => "guest".into(),
            Self::Elseguest => "elseguest".into(),
            Self::Endguest => "endguest".into(),
            Self::Can => "can".into(),
            Self::Elsecan => "elsecan".into(),
            Self::Endcan => "endcan".into(),
            Self::Cannot => "cannot".into(),
            Self::Elsecannot => "elsecannot".into(),
            Self::Endcannot => "endcannot".into(),
            Self::CanAny => "canany".into(),
            Self::Elsecanany => "elsecanany".into(),
            Self::Endcanany => "endcanany".into(),
            Self::Env => "env".into(),
            Self::Endenv => "endenv".into(),
            Self::Production => "production".into(),
            Self::Endproduction => "endproduction".into(),
            Self::Session => "session".into(),
            Self::Endsession => "endsession".into(),
            Self::Context => "context".into(),
            Self::Endcontext => "endcontext".into(),
            Self::HasSection => "hassection".into(),
            Self::SectionMissing => "sectionmissing".into(),
            Self::HasStack => "hasstack".into(),
            Self::Foreach => "foreach".into(),
            Self::Endforeach => "endforeach".into(),
            Self::Forelse => "forelse".into(),
            Self::Endforelse => "endforelse".into(),
            Self::For => "for".into(),
            Self::Endfor => "endfor".into(),
            Self::While => "while".into(),
            Self::Endwhile => "endwhile".into(),
            Self::Break => "break".into(),
            Self::Continue => "continue".into(),
            Self::Let => "let".into(),
            Self::Code => "code".into(),
            Self::Endcode => "endcode".into(),
            Self::Php => "php".into(),
            Self::Endphp => "endphp".into(),
            Self::Verbatim => "verbatim".into(),
            Self::Endverbatim => "endverbatim".into(),
            Self::Unset => "unset".into(),
            Self::Use => "use".into(),
            Self::Inject => "inject".into(),
            Self::Class => "class".into(),
            Self::Style => "style".into(),
            Self::Checked => "checked".into(),
            Self::Selected => "selected".into(),
            Self::Disabled => "disabled".into(),
            Self::Readonly => "readonly".into(),
            Self::Required => "required".into(),
            Self::Bool => "bool".into(),
            Self::Csrf => "csrf".into(),
            Self::Method => "method".into(),
            Self::Error => "error".into(),
            Self::Enderror => "enderror".into(),
            Self::Json => "json".into(),
            Self::Js => "js".into(),
            Self::Include => "include".into(),
            Self::IncludeIf => "includeif".into(),
            Self::IncludeWhen => "includewhen".into(),
            Self::IncludeUnless => "includeunless".into(),
            Self::IncludeFirst => "includefirst".into(),
            Self::IncludeIsolated => "includeisolated".into(),
            Self::Each => "each".into(),
            Self::Extends => "extends".into(),
            Self::ExtendsFirst => "extendsfirst".into(),
            Self::Section => "section".into(),
            Self::Endsection => "endsection".into(),
            Self::Stop => "stop".into(),
            Self::Show => "show".into(),
            Self::Append => "append".into(),
            Self::Overwrite => "overwrite".into(),
            Self::Yield => "yield".into(),
            Self::Parent => "parent".into(),
            Self::Push => "push".into(),
            Self::Endpush => "endpush".into(),
            Self::Prepend => "prepend".into(),
            Self::Endprepend => "endprepend".into(),
            Self::PushOnce => "pushonce".into(),
            Self::Endpushonce => "endpushonce".into(),
            Self::PrependOnce => "prependonce".into(),
            Self::Endprependonce => "endprependonce".into(),
            Self::PushIf => "pushif".into(),
            Self::ElsePushIf => "elsepushif".into(),
            Self::ElsePush => "elsepush".into(),
            Self::Endpushif => "endpushif".into(),
            Self::Stack => "stack".into(),
            Self::Once => "once".into(),
            Self::Endonce => "endonce".into(),
            Self::Fragment => "fragment".into(),
            Self::Endfragment => "endfragment".into(),
            Self::Props => "props".into(),
            Self::Aware => "aware".into(),
            Self::Component => "component".into(),
            Self::Endcomponent => "endcomponent".into(),
            Self::ComponentFirst => "componentfirst".into(),
            Self::Endcomponentfirst => "endcomponentfirst".into(),
            Self::Slot => "slot".into(),
            Self::Endslot => "endslot".into(),
            Self::Lang => "lang".into(),
            Self::Endlang => "endlang".into(),
            Self::Choice => "choice".into(),
            Self::Vite => "vite".into(),
            Self::ViteReactRefresh => "vitereactrefresh".into(),
            Self::Fonts => "fonts".into(),
            Self::Dump => "dump".into(),
            Self::Dd => "dd".into(),
            Self::Custom(name)
            | Self::CustomBlock(name, _)
            | Self::EndCustomBlock(name)
            | Self::Condition(name)
            | Self::RegionOpen(name, _)
            | Self::RegionClose(name)
            | Self::ClosureOpen(name, _)
            | Self::ClosureClose(name) => name.clone(),
            Self::UnlessCondition(name) => format!("unless{name}"),
            Self::ElseCondition(name) => format!("else{name}"),
            Self::EndCondition(name) => format!("end{name}"),
        }
    }
}
