//! Static checking of parsed Blade templates against application-provided shapes.
//!
//! # Checking a template against a shape
//!
//! ```
//! use std::{collections::BTreeMap, sync::Arc};
//! use oxblade::{
//!     check::{Checker, DiagnosticKind, HtmlAttributeValue, Scope},
//!     engine::Environment,
//!     loader::{MemoryLoader, Source},
//!     shape::{TypeDesc, TypeRegistry},
//!     span::SourceMap,
//! };
//!
//! let env = Environment::builder(MemoryLoader::new()).build();
//! let mut sources = SourceMap::new();
//! let parsed = env.parse_source(
//!     &Source::new("welcome", r#"<button wire:click="save">{{ name }}</button>"#),
//!     &mut sources,
//! )?;
//! assert!(parsed.errors.is_empty());
//!
//! let registry = TypeRegistry::default();
//! let mut checker = Checker::new(&registry, &sources, &());
//! checker.add_template_check(Arc::new(|cx| {
//!     for &attr in cx.html_attributes() {
//!         if attr.name == "wire:click"
//!             && matches!(attr.value, Some(HtmlAttributeValue::Literal { raw: "save", .. }))
//!         {
//!             cx.warn("demo.action", attr.span, "action inspected");
//!         }
//!     }
//! }));
//!
//! let scope = Scope::from(BTreeMap::from([("name".into(), TypeDesc::String)]));
//! let report = checker.check(&parsed.template, &scope);
//! assert_eq!(report.diagnostics.len(), 1);
//! assert_eq!(report.diagnostics[0].kind, DiagnosticKind::Warning);
//! assert_eq!(report.diagnostics[0].code, "demo.action");
//! # Ok::<(), oxblade::error::Error>(())
//! ```

mod components;
mod diagnostics;
mod expressions;
mod hooks;
mod registrations;
mod signatures;
mod templates;
mod types;

pub use components::ClassComponentCheck;
pub use hooks::{
    DiagnosticHandle, HtmlAttribute, HtmlAttributeValue, TemplateCheck, TemplateCheckContext,
};

/// Support for component metadata emitted by the proc macro.
#[doc(hidden)]
pub mod __private {
    pub use super::components::{ComponentMetadata, MethodMetadata};
}

pub use diagnostics::{Diagnostic, DiagnosticKind, Fix, Report};

use crate::ast::Template;
use crate::shape::{TypeDesc, TypeRegistry};
use crate::span::{SourceMap, Span};
use std::collections::{BTreeMap, BTreeSet};

use types::{Environment, Ty};

pub(crate) const ATTRIBUTE_BAG_RECEIVER: &str = "oxblade::attributes::AttributeBag";

/// Named view, shared, or component data, including names omitted by serialization.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Types of bindings when present.
    pub bindings: BTreeMap<String, TypeDesc>,
    /// Bindings that can be absent, even when their value type is non-null.
    pub absent: BTreeSet<String>,
}

impl Scope {
    /// Creates an empty scope.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a binding that will be present.
    pub fn insert(&mut self, name: String, ty: TypeDesc) -> Option<TypeDesc> {
        self.absent.remove(&name);
        self.bindings.insert(name, ty)
    }

    /// Layers view data over this scope. An omitted callback field leaves existing data intact.
    pub fn overlay(&mut self, added: &Self) {
        for (name, ty) in added {
            if added.absent.contains(name) {
                if let Some(previous) = self.bindings.get_mut(name) {
                    if *previous != *ty {
                        *previous = TypeDesc::Union(vec![previous.clone(), ty.clone()]);
                    }
                } else {
                    self.bindings.insert(name.clone(), ty.clone());
                    self.absent.insert(name.clone());
                }
            } else {
                self.insert(name.clone(), ty.clone());
            }
        }
    }

    fn binding_type(&self, name: &str, ty: &TypeDesc, direction: crate::shape::Direction) -> Ty {
        let ty = Ty::shape(ty.clone(), direction);
        if self.absent.contains(name) {
            Ty::Absent(Box::new(ty))
        } else {
            ty
        }
    }
}

impl From<BTreeMap<String, TypeDesc>> for Scope {
    fn from(bindings: BTreeMap<String, TypeDesc>) -> Self {
        Self {
            bindings,
            ..Self::default()
        }
    }
}

impl<const N: usize> From<[(String, TypeDesc); N]> for Scope {
    fn from(bindings: [(String, TypeDesc); N]) -> Self {
        BTreeMap::from(bindings).into()
    }
}

impl<'a> IntoIterator for &'a Scope {
    type Item = (&'a String, &'a TypeDesc);
    type IntoIter = std::collections::btree_map::Iter<'a, String, TypeDesc>;

    fn into_iter(self) -> Self::IntoIter {
        self.bindings.iter()
    }
}

/// Signature of a registered helper, receiver method, or custom condition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Signature {
    /// Positional parameters. Trailing optional shapes may be omitted.
    pub parameters: Vec<TypeDesc>,
    /// Type of each additional argument, if this signature is variadic.
    pub variadic: Option<TypeDesc>,
    /// Return type.
    pub returns: TypeDesc,
}

impl Signature {
    /// Creates a signature with no variadic parameter.
    pub fn new(parameters: Vec<TypeDesc>, returns: TypeDesc) -> Self {
        Self {
            parameters,
            variadic: None,
            returns,
        }
    }
}

/// A resolved component, including any class-component metadata.
#[derive(Clone, Debug, Default)]
pub struct ComponentDefinition<'a> {
    /// Parsed implementation, when available.
    pub template: Option<&'a Template>,
    /// Deserialization shape of registered props, if this is a class component.
    pub props: Option<TypeDesc>,
    /// Named slots and whether each is mandatory.
    pub slots: BTreeMap<String, bool>,
    /// Callable members exposed within the component template.
    pub helpers: BTreeMap<String, Signature>,
    /// Extra values exposed by a class component.
    pub computed: Scope,
}

/// Supplies parsed includes and component contracts. All spans must refer to the checker's source map.
pub trait Resolver {
    /// Resolves an include or layout name.
    fn include(&self, name: &str) -> Option<&Template>;

    /// Reports whether a failed lookup proves that this view source does not exist.
    ///
    /// Return false for names that the runtime can resolve outside the checker catalogue.
    fn has_complete_view_sources(&self, _name: &str) -> bool {
        false
    }

    /// Resolves a component tag or legacy component name.
    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>>;

    /// Reports whether a tag is handled at runtime with no static prop or slot contract.
    fn has_runtime_component(&self, _name: &str) -> bool {
        false
    }

    /// Legacy source hint. The checker uses `class_component` instead to follow render paths.
    fn has_runtime_component_bindings(&self, _template: Span) -> bool {
        false
    }

    /// Describes the effective class registration for a tag, after alias resolution.
    fn class_component(&self, _name: &str) -> Option<&ClassComponentCheck> {
        None
    }

    /// Returns per-view bindings from creators and composers in runtime order.
    fn view_scopes(&self, _name: &str) -> &[Scope] {
        &[]
    }

    /// Returns package-supplied scope and overlay types for a region body.
    fn region_scope(&self, _kind: &str) -> Option<&Scope> {
        None
    }

    /// Returns the opener parser for a registered closure directive, if `kind` is one.
    fn closure_parser(&self, _kind: &str) -> Option<&crate::closures::ClosureParser> {
        None
    }

    /// Whether debug directives execute in the checked environment.
    fn debug_directives(&self) -> bool {
        true
    }

    /// Whether a render helper is registered, even if it has no signature.
    fn has_helper(&self, _name: &str) -> bool {
        false
    }

    /// Whether a framework-provided signature is enabled in the checked application.
    fn framework_helper_available(&self, _name: &str) -> bool {
        true
    }

    /// Whether this resolver can tell when a parsed directive lacks a render handler.
    fn has_complete_directive_registrations(&self) -> bool {
        false
    }

    /// Returns a function directive's declared signature, if it has one.
    fn function_directive_signature(&self, _name: &str) -> Option<&Signature> {
        None
    }

    /// Whether the directive has a runtime function callback.
    fn has_function_directive(&self, _name: &str) -> bool {
        false
    }

    /// Returns the view targeted by an include alias.
    fn include_alias(&self, _name: &str) -> Option<&str> {
        None
    }

    /// Resolves an `action()` handler to its route alias when route metadata is available.
    fn action_alias(&self, _name: &str) -> Option<Result<&str, String>> {
        None
    }

    /// Helper selected by the runtime for the Vite directive.
    fn vite_directive_helper(&self) -> &str {
        if self.has_helper("vite") && !self.has_helper("@vite") {
            "vite"
        } else {
            "@vite"
        }
    }

    /// Returns an application-expanded directive, when available for this invocation.
    fn directive(&self, _name: &str, _arguments: Option<Span>) -> Option<&Template> {
        None
    }
}

impl Resolver for () {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }
    fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
        None
    }
}

/// One URI placeholder in declaration order.
#[derive(Clone, Debug)]
pub struct Placeholder {
    /// Parameter in a named argument map.
    pub name: String,
    /// Expected scalar after any model key has been extracted.
    pub ty: TypeDesc,
    /// Whether the placeholder may be omitted.
    pub optional: bool,
    /// Explicit field to extract when a whole model is supplied.
    pub model_key: Option<String>,
}

/// Routes indexed by the aliases and handler paths the application exposes.
pub type Routes = BTreeMap<String, Vec<Placeholder>>;

/// Dependencies and application registrations for a checking run.
#[non_exhaustive]
pub struct Checker<'a> {
    /// Registered named shapes in their respective Serde directions.
    pub types: &'a TypeRegistry,
    /// Original source text for diagnostics and source-only lints.
    pub sources: &'a SourceMap,
    /// Include and component resolver.
    pub resolver: &'a dyn Resolver,
    /// Route aliases and handler paths.
    pub routes: Routes,
    /// Shared values inherited by views and components.
    pub shared: Scope,
    /// Shared values for which middleware execution cannot be established.
    pub middleware: BTreeSet<String>,
    /// Registered helper signatures indexed by template name.
    pub helpers: BTreeMap<String, Signature>,
    /// Registered methods indexed by qualified shape name and method name.
    pub methods: BTreeMap<(String, String), Signature>,
    /// Registered condition signatures.
    pub conditions: BTreeMap<String, Signature>,
    /// Paginator shape references and the serialized type of their items.
    pub paginators: BTreeMap<String, TypeDesc>,
    /// Emit warnings for unread fields of each supplied root scope.
    pub warn_unused_fields: bool,
    /// Constants imported from application code, indexed by template path.
    pub constants: Scope,
    pub(crate) exact_arity_methods: BTreeSet<(String, String)>,
    pub(crate) template_checks: Vec<TemplateCheck>,
}

impl<'a> Checker<'a> {
    /// Creates a checker with the built-in signatures and no application registrations.
    pub fn new(
        types: &'a TypeRegistry,
        sources: &'a SourceMap,
        resolver: &'a dyn Resolver,
    ) -> Self {
        Self {
            types,
            sources,
            resolver,
            routes: Routes::new(),
            shared: Scope::new(),
            middleware: BTreeSet::new(),
            helpers: BTreeMap::new(),
            methods: BTreeMap::new(),
            conditions: BTreeMap::new(),
            paginators: BTreeMap::new(),
            constants: Scope::new(),
            warn_unused_fields: true,
            exact_arity_methods: BTreeSet::new(),
            template_checks: Vec::new(),
        }
    }

    /// Registers a static template check callback to run once per checked template.
    pub fn add_template_check(&mut self, check: TemplateCheck) {
        self.template_checks.push(check);
    }

    /// Checks one root and its reachable templates.
    pub fn check(&self, template: &Template, scope: &Scope) -> Report {
        self.check_views([(template, scope)])
    }

    /// Checks roots together so repeated partial findings collect callers across views.
    pub fn check_views<'b>(
        &self,
        roots: impl IntoIterator<Item = (&'b Template, &'b Scope)>,
    ) -> Report {
        self.check_all_views(roots, [])
    }

    /// Checks modelled roots first, then any other source not reached through those roots.
    ///
    /// Missing bindings in an untyped root are reported as runtime-supplied data.
    pub fn check_all_views<'b>(
        &self,
        roots: impl IntoIterator<Item = (&'b Template, &'b Scope)>,
        untyped: impl IntoIterator<Item = (&'b str, &'b Template)>,
    ) -> Report {
        self.check_views_with_classes(roots, untyped, [])
    }

    /// Checks modelled roots, registered class view entry points, and remaining discovered sources.
    ///
    /// The class names are effective registry keys. Their view scopes are kept separate from
    /// any ordinary include or modelled entry point for the same template.
    pub fn check_views_with_classes<'b>(
        &self,
        roots: impl IntoIterator<Item = (&'b Template, &'b Scope)>,
        untyped: impl IntoIterator<Item = (&'b str, &'b Template)>,
        classes: impl IntoIterator<Item = &'b str>,
    ) -> Report {
        let mut run = Run::new(self);
        let untyped: Vec<(&'b str, &'b Template)> = untyped.into_iter().collect();
        for &(name, template) in &untyped {
            run.record_file_name(template.span.file.0, name);
        }
        for (template, scope) in roots {
            let mut env = run.root();
            for (name, ty) in scope {
                env.bind_model(
                    name,
                    scope.binding_type(name, ty, crate::shape::Direction::Serialize),
                );
            }
            run.frames.push(Frame::default());
            run.template(template, &mut env);
            let frame = run.frames.pop().unwrap_or_default();
            if self.warn_unused_fields {
                for name in scope
                    .bindings
                    .keys()
                    .filter(|name| !frame.reads.contains(*name))
                {
                    run.warn(
                        "unused-view-field",
                        Span::new(template.span.file, template.span.start, template.span.start),
                        format!("view-model field `{name}` is never read"),
                    );
                }
            }
        }
        for name in classes {
            run.class_root(name);
        }
        for (name, template) in untyped {
            if run.visited.contains(&template.span.file.0) {
                continue;
            }
            let mut env = run.root();
            env.untyped = true;
            run.view_scopes(name, &mut env);
            run.frames.push(Frame::default());
            run.template(template, &mut env);
            run.frames.pop();
        }
        hooks::run_template_checks(
            &self.template_checks,
            self.sources,
            &run.visited,
            &run.file_names,
            &mut run.report,
        );
        run.report.templates = run.visited.len();
        run.report
    }

    /// Helper names covered by the Laravel adapter's builtin checker signatures.
    #[doc(hidden)]
    pub fn adapter_helper_names() -> &'static [&'static str] {
        signatures::ADAPTER_HELPERS
    }

    /// Extracts the fields of a serialized shape for use as a root scope.
    pub fn scope(&self, shape: TypeDesc) -> Scope {
        types::shape_fields(self.types, &shape, crate::shape::Direction::Serialize)
    }
}

#[derive(Clone, Default)]
struct Frame {
    diagnostics: BTreeSet<usize>,
    reads: BTreeSet<String>,
}

struct Memo {
    scope: Environment,
    frame: Frame,
}

struct Run<'a, 'config> {
    config: &'a Checker<'config>,
    report: Report,
    frames: Vec<Frame>,
    active: Vec<Span>,
    visited: BTreeSet<u32>,
    file_names: BTreeMap<u32, String>,
    checked_classes: BTreeSet<String>,
    script_attributes: BTreeMap<u32, Vec<(usize, usize)>>,
    memo: BTreeMap<(u32, u32, u32), Vec<Memo>>,
}

impl<'a, 'config> Run<'a, 'config> {
    fn new(config: &'a Checker<'config>) -> Self {
        Self {
            config,
            report: Report::default(),
            frames: Vec::new(),
            active: Vec::new(),
            visited: BTreeSet::new(),
            file_names: BTreeMap::new(),
            checked_classes: BTreeSet::new(),
            script_attributes: BTreeMap::new(),
            memo: BTreeMap::new(),
        }
    }

    pub(super) fn record_file_name(&mut self, file: u32, name: &str) {
        self.file_names
            .entry(file)
            .or_insert_with(|| hooks::normalize_view_name(name));
    }

    fn root(&self) -> Environment {
        let mut env = Environment::default();
        env.bind("errors".into(), Ty::Errors, false);
        for (name, ty) in &self.config.shared {
            env.bind(
                name.clone(),
                self.config
                    .shared
                    .binding_type(name, ty, crate::shape::Direction::Serialize),
                false,
            );
            if self.config.middleware.contains(name) {
                env.mark_middleware(name);
            }
        }
        env
    }

    fn view_scopes(&self, name: &str, env: &mut Environment) {
        for scope in self.config.resolver.view_scopes(name) {
            for (name, ty) in scope {
                use crate::shape::Direction;
                let supplied = if scope.absent.contains(name)
                    && let Some(previous) = env.bindings.get(name)
                {
                    let supplied = Ty::shape(ty.clone(), Direction::Serialize);
                    match &previous.ty {
                        Ty::Absent(previous) => {
                            Ty::Absent(Box::new(types::union(*previous.clone(), supplied)))
                        }
                        previous => types::union(previous.clone(), supplied),
                    }
                } else {
                    scope.binding_type(name, ty, Direction::Serialize)
                };
                env.bind(name.clone(), supplied, false);
            }
        }
    }

    fn issue(
        &mut self,
        kind: DiagnosticKind,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> usize {
        let index = self
            .report
            .add(self.config.sources, kind, code, span, message.into());
        if let Some(frame) = self.frames.last_mut() {
            frame.diagnostics.insert(index);
        }
        index
    }

    fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.issue(DiagnosticKind::Error, code, span, message);
    }

    fn warn(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.issue(DiagnosticKind::Warning, code, span, message);
    }

    fn unchecked(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.issue(DiagnosticKind::Unchecked, code, span, message);
    }
}
