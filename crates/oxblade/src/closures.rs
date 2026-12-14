//! Template closures: block bodies that a package binds in the view as callable values.
//!
//! A closure directive pair compiles like a region pair: the body becomes a sub-program of the
//! owning `Program`. Where the block stands, the engine binds the target name to a
//! `TemplateClosure` until the end of the enclosing view. Each call enters the body in a
//! renderer of its own and returns trusted HTML. See `design/decisions/issue-56-template-closures.md`.
//!
//! ```
//! use oxblade::{
//!     closures::{ClosureHeader, ClosureHeaderError, ClosureParameter, ClosureStyle},
//!     engine::Environment,
//!     loader::MemoryLoader,
//!     region::Registration,
//! };
//! use serde_json::json;
//!
//! let views = MemoryLoader::new().view(
//!     "page",
//!     "@define(badge(label))<span class=\"badge\">{{ label }}</span>@enddefine\
//!      {{ badge(title) }}",
//! );
//! let env = Environment::builder(views)
//!     .closure_directive(
//!         "define",
//!         "enddefine",
//!         Registration::new("doc.define", "1"),
//!         ClosureStyle::default(),
//!         |opener| {
//!             let open = opener.find('(').ok_or_else(|| ClosureHeaderError {
//!                 message: "expected parameter list".into(),
//!                 offset: 0,
//!             })?;
//!             let close = opener.rfind(')').ok_or_else(|| ClosureHeaderError {
//!                 message: "unclosed parameter list".into(),
//!                 offset: open,
//!             })?;
//!             let target = opener[..open].trim();
//!             let param = opener[open + 1..close].trim();
//!             Ok(ClosureHeader {
//!                 target: target.into(),
//!                 target_offset: opener.find(target).unwrap_or(0),
//!                 parameters: vec![ClosureParameter {
//!                     name: param.into(),
//!                     offset: open + 1,
//!                     default: None,
//!                 }],
//!             })
//!         },
//!     )?
//!     .build();
//!
//! assert_eq!(
//!     env.render_json("page", &json!({ "title": "New" }))?,
//!     r#"<span class="badge">New</span>"#
//! );
//! # Ok::<(), oxblade::error::Error>(())
//! ```

use std::{ops::Range, rc::Rc, sync::Arc};

use crate::{
    ast::Expr,
    compile::Program,
    error::{Error, ErrorKind, Result},
    eval::Eval,
    loader::Source,
    span::Span,
    value::{Object, Value},
};

/// The text a closure directive writes around a call and where the block stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClosureStyle {
    /// Written before the body's bytes, each time the value is called.
    pub lead: String,
    /// Written after the body's bytes, each time the value is called.
    pub trail: String,
    /// Written where the block stands.
    pub at_site: String,
}

/// One parameter of a closure directive opener, as the package parsed it.
///
/// Offsets and ranges count bytes from the start of the opener text handed to the parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureParameter {
    /// The name the argument binds to inside the body.
    pub name: String,
    /// The name's byte offset in the opener text.
    pub offset: usize,
    /// The default expression's byte range in the opener text, when it has one.
    pub default: Option<Range<usize>>,
}

/// The target and the parameters of one closure directive opener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureHeader {
    /// The name the closure binds to until the end of the enclosing view.
    pub target: String,
    /// The target's byte offset in the opener text.
    pub target_offset: usize,
    /// The parameters, in declaration order.
    pub parameters: Vec<ClosureParameter>,
}

/// Why a package rejected a closure directive opener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureHeaderError {
    /// What is wrong, for the template's author.
    pub message: String,
    /// The offending text's byte offset in the opener text.
    pub offset: usize,
}

impl std::fmt::Display for ClosureHeaderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ClosureHeaderError {}

/// A package's parser for one closure directive's opener text.
///
/// [`EnvironmentBuilder::closure_directive`](crate::engine::EnvironmentBuilder::closure_directive)
/// takes the function and the engine wraps it. The static checker runs the parser again on
/// each opener it meets.
pub struct ClosureParser(std::panic::AssertUnwindSafe<ParseFn>);

/// What a package's opener parser returns.
type Parsed = std::result::Result<ClosureHeader, ClosureHeaderError>;
type ParseFn = Arc<dyn Fn(&str) -> Parsed + Send + Sync>;

impl Clone for ClosureParser {
    fn clone(&self) -> Self {
        Self(std::panic::AssertUnwindSafe(Arc::clone(&self.0.0)))
    }
}

impl ClosureParser {
    pub(crate) fn new(parse: impl Fn(&str) -> Parsed + Send + Sync + 'static) -> Self {
        Self(std::panic::AssertUnwindSafe(Arc::new(parse)))
    }

    /// Parses the trimmed text inside an opener's parentheses.
    pub fn parse(&self, opener: &str) -> std::result::Result<ClosureHeader, ClosureHeaderError> {
        (self.0.0)(opener)
    }
}

impl std::fmt::Debug for ClosureParser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ClosureParser")
    }
}

/// A closure directive opener as compiled: the package's header with its defaults as expressions.
#[derive(Debug)]
pub(crate) struct ClosureProgram {
    pub(crate) header: ClosureHeader,
    /// The compiled defaults, in declaration order.
    pub(crate) defaults: Vec<Option<Expr>>,
    pub(crate) style: ClosureStyle,
}

impl ClosureProgram {
    /// How many leading parameters a call must supply.
    ///
    /// Every position up to the last parameter without a default is mandatory, as in PHP.
    pub(crate) fn required(&self) -> usize {
        self.defaults
            .iter()
            .rposition(Option::is_none)
            .map_or(0, |last| last + 1)
    }
}

/// One call of a template closure, handed to the render that created it.
#[doc(hidden)]
pub struct BodyCall<'r, 'a> {
    #[doc(hidden)]
    pub closure: &'r TemplateClosure<'a>,
    #[doc(hidden)]
    pub args: &'r [Value<'a>],
    #[doc(hidden)]
    pub span: Option<Span>,
}

/// Enters a template closure's body. Only the renderer implements it.
///
/// The trait is sealed by its argument: a [`BodyCall`] names a closure the engine created.
#[doc(hidden)]
pub trait ClosureHost<'a> {
    /// Renders the body and returns its HTML, with the closure's lead and trail text.
    fn enter(&self, call: BodyCall<'_, 'a>) -> Result<Value<'a>>;
}

/// A callable value over a template body and a copy of the bindings where the block stood.
///
/// The engine creates it from a registered closure directive. It has no public constructor,
/// does not deserialize, and cannot be printed: call it.
#[doc(hidden)]
pub struct TemplateClosure<'a> {
    pub(crate) name: String,
    pub(crate) host_id: u64,
    pub(crate) captured: Eval<'a, 'static>,
    pub(crate) program: Arc<ClosureProgram>,
    pub(crate) owner: Arc<Program>,
    pub(crate) entry: usize,
    pub(crate) source: Source,
    pub(crate) loader_key: Option<Arc<str>>,
    pub(crate) stack_source: Option<[u8; 32]>,
}

impl std::fmt::Debug for TemplateClosure<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("closure")
    }
}

impl TemplateClosure<'_> {
    pub(crate) fn not_printed(&self) -> Error {
        Error::new(
            ErrorKind::Render,
            format!(
                "captured block `{}` is not printed; call it: `{}()`",
                self.name, self.name
            ),
            None,
        )
    }
}

impl<'a> Object<'a> for TemplateClosure<'a> {
    fn type_name(&self) -> &'static str {
        "closure"
    }

    fn call(&self, _args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        Some(Err(Error::new(
            ErrorKind::Render,
            format!(
                "captured block `{}` is called outside its render",
                self.name
            ),
            None,
        )))
    }

    fn call_in(
        &self,
        args: &[Value<'a>],
        host: Option<&Rc<dyn ClosureHost<'a> + '_>>,
    ) -> Option<Result<Value<'a>>> {
        let Some(host) = host else {
            return self.call(args);
        };
        Some(host.enter(BodyCall {
            closure: self,
            args,
            span: None,
        }))
    }

    fn is_callable(&self) -> bool {
        true
    }

    fn display(&self) -> Result<String> {
        Err(self.not_printed())
    }

    fn template_closure(&self) -> Option<&TemplateClosure<'a>> {
        Some(self)
    }
}

/// The host an evaluator reaches a template closure through, shared into the evaluator's clones.
pub(crate) type SharedHost<'a, 'h> = Rc<dyn ClosureHost<'a> + 'h>;

impl std::fmt::Debug for dyn ClosureHost<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ClosureHost")
    }
}

impl<L: crate::loader::Loader> crate::engine::EnvironmentBuilder<L> {
    /// Registers a case-sensitive directive pair whose body becomes a callable value.
    ///
    /// Where `@open(...)` stands, the engine binds the target that `parse` reads from the
    /// opener text to a closure over the body and a copy of the visible bindings, until the
    /// end of the enclosing view. Calling the value renders the body with the arguments bound
    /// to the parameters and returns trusted HTML, framed by the lead and trail text of
    /// `style`; `style` also gives the text written where the block stands. `@close` ends the
    /// body and its arguments are dropped. Openers and closers keep the newline after them.
    ///
    /// `parse` runs when the template compiles, so a malformed opener fails even in a branch
    /// that never runs. Section and fragment directives are compile errors inside the body.
    ///
    /// # Errors
    ///
    /// Rejects identical names or names already used by a directive of another kind.
    /// Registering over the names of another closure pair replaces that pair, as registering
    /// a region replaces the regions it overlaps.
    pub fn closure_directive(
        mut self,
        open: &str,
        close: &str,
        registration: crate::region::Registration,
        style: ClosureStyle,
        parse: impl Fn(&str) -> std::result::Result<ClosureHeader, ClosureHeaderError>
        + Send
        + Sync
        + 'static,
    ) -> Result<Self> {
        use crate::ast::DirectiveName::{ClosureClose, ClosureOpen};

        if open == close {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("closure directive `@{open}` cannot close with its own name"),
                None,
            ));
        }
        for name in [open, close] {
            if matches!(self.0.directives.resolve(name), Some(directive)
                if !matches!(directive, ClosureOpen(..) | ClosureClose(_)))
            {
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!(
                        "cannot register closure directive `@{open}`: `@{name}` is already a directive"
                    ),
                    None,
                ));
            }
        }
        self.0.directives.register_closure(
            open,
            close,
            registration,
            style,
            ClosureParser::new(parse),
        );
        Ok(self)
    }
}
