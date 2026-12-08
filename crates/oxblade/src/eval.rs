//! Runtime evaluation of the template expression and statement AST.

pub(crate) mod imports;
mod loop_state;
mod operators;
pub(crate) mod range;
pub(crate) use loop_state::LoopState;
mod statements;

#[cfg(feature = "check")]
pub(crate) use statements::is_mutator;

use std::{cell::Cell, rc::Rc, sync::Arc};

use crate::{
    ast::{
        BinaryOp, Block, CallArgs, Expr, ExprKind, Literal, MapKey, Pattern, PatternKind, Stmt,
        UnaryOp,
    },
    error::{Error, LimitDiagnostic, Result},
    extend::EvaluatedDirectiveArgs,
    library::{self, boolean, fault, integer, key},
    span::Span,
    value::{Arg, Callable, Object, Value, ValueMap, expansion_error},
};
use operators::{binary, cast};
use range::Range;

pub(crate) use operators::equal;

#[derive(Clone, Debug)]
struct Binding<'a> {
    value: Rc<Value<'a>>,
    mutable: bool,
}

#[derive(Clone, Default)]
struct Scope<'a> {
    bindings: Rc<indexmap::IndexMap<String, Option<Binding<'a>>>>,
    loop_state: Option<LoopState<'a>>,
    data: Rc<ValueMap<'a>>,
    props: Option<Rc<ValueMap<'a>>>,
}

impl<'a> Scope<'a> {
    fn view_value(&self, name: &str) -> Option<&Value<'a>> {
        self.data
            .get(name)
            .or_else(|| self.props.as_ref()?.get(name))
    }
}

#[derive(Clone)]
struct Undo<'a> {
    scope: usize,
    binding: usize,
    value: Rc<Value<'a>>,
}

/// An application helper that can borrow runtime values.
pub type Helper = Arc<dyn for<'a> Fn(&[Value<'a>]) -> Result<Value<'a>> + Send + Sync>;

/// A shared clock used by date and number formatting helpers.
#[cfg(feature = "format")]
pub type Clock = Arc<dyn Fn() -> jiff::ZonedDateTime + Send + Sync>;

#[derive(Default)]
pub(crate) struct Services<'a> {
    pub(crate) helpers: Arc<indexmap::IndexMap<String, Helper>>,
    pub(crate) methods: Arc<Vec<crate::render::components::MethodRegistration>>,
    pub(crate) attribute_bag_methods:
        Arc<std::collections::HashMap<String, crate::extend::AttributeBagMethod>>,
    pub(crate) errors: Option<Rc<ValueMap<'a>>>,
    pub(crate) user: Option<Value<'a>>,
    pub(crate) session: ValueMap<'a>,
    pub(crate) old_input: ValueMap<'a>,
    pub(crate) context: ValueMap<'a>,
    #[cfg(feature = "format")]
    pub(crate) clock: Option<Clock>,
    pub(crate) translator: Option<Arc<dyn crate::translate::Translator + Send + Sync>>,
    pub(crate) locale: Option<Arc<str>>,
    #[cfg(feature = "format")]
    pub(crate) handles: crate::formatting::php_migration::HandleArena<'a>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CodeFlow {
    #[default]
    Normal,
    Break,
    Continue,
}

/// An evaluator with lexical bindings and a shared per-render budget.
#[derive(Clone)]
pub struct Evaluator<'a>(pub(crate) Eval<'a, 'static>);

impl<'a> Evaluator<'a> {
    /// Creates an evaluator. Later layers override earlier ones.
    pub fn new(layers: impl IntoIterator<Item = ValueMap<'a>>) -> Self {
        Self(Eval::new(layers))
    }

    /// Evaluates an expression with strict runtime type checking.
    pub fn eval(&mut self, expr: &Expr) -> Result<Value<'a>> {
        self.0.eval(expr)
    }

    /// Executes statements in the current lexical scope.
    pub fn execute(&mut self, statements: &[Stmt]) -> Result<()> {
        self.0.execute(statements)
    }
}

/// Internal evaluator parameterized by the render lifetime `'h` for template closures.
pub(crate) struct Eval<'a, 'h> {
    layers: Vec<Rc<ValueMap<'a>>>,
    top_level: Rc<ValueMap<'a>>,
    top_level_visible: bool,
    shared_layers: Option<usize>,
    facts_visible: bool,
    scopes: Vec<Scope<'a>>,
    spare_scopes: Vec<Scope<'a>>,
    scope_start: usize,
    layer_count: usize,
    view_start: usize,
    undo: Vec<Undo<'a>>,
    undo_start: usize,
    services: Rc<Services<'a>>,
    method_cache: Rc<crate::render::components::MethodCache<'a>>,
    aliases: indexmap::IndexMap<String, String>,
    budget: crate::engine::RenderBudget,
    shared_budget: bool,
    depth: Rc<Cell<usize>>,
    expansion: usize,
    value_bytes: usize,
    data_depth: usize,
    flow: CodeFlow,
    host: Option<crate::closures::SharedHost<'a, 'h>>,
    /// True only for the top-level evaluator created for a render; cleared in clones/closures so
    /// dropping the root evaluator deterministically clears `services.handles` even when a
    /// `PhpCollection` stores a closure that captures a cloned `Eval`.
    #[cfg_attr(not(feature = "format"), allow(dead_code))]
    is_root: bool,
}

impl<'a, 'h> Clone for Eval<'a, 'h> {
    fn clone(&self) -> Self {
        Self {
            layers: self.layers.clone(),
            top_level: Rc::clone(&self.top_level),
            top_level_visible: self.top_level_visible,
            shared_layers: self.shared_layers,
            facts_visible: self.facts_visible,
            scopes: self.scopes.clone(),
            spare_scopes: self.spare_scopes.clone(),
            scope_start: self.scope_start,
            layer_count: self.layer_count,
            view_start: self.view_start,
            undo: self.undo.clone(),
            undo_start: self.undo_start,
            services: Rc::clone(&self.services),
            method_cache: Rc::clone(&self.method_cache),
            aliases: self.aliases.clone(),
            budget: self.budget.clone(),
            shared_budget: self.shared_budget,
            depth: Rc::clone(&self.depth),
            expansion: self.expansion,
            value_bytes: self.value_bytes,
            data_depth: self.data_depth,
            flow: self.flow,
            host: self.host.clone(),
            is_root: false,
        }
    }
}

impl Drop for Eval<'_, '_> {
    fn drop(&mut self) {
        #[cfg(feature = "format")]
        if self.is_root {
            self.services.handles.clear_all();
        }
    }
}

impl<'a, 'h> Eval<'a, 'h> {
    /// Creates an evaluator. Later layers override earlier ones.
    pub(crate) fn new(layers: impl IntoIterator<Item = ValueMap<'a>>) -> Self {
        Self::configured(
            layers.into_iter().collect(),
            Services::default(),
            crate::engine::RenderBudget::new(crate::engine::Limits::default()),
            false,
        )
    }

    pub(crate) fn configured(
        mut layers: Vec<ValueMap<'a>>,
        mut services: Services<'a>,
        budget: crate::engine::RenderBudget,
        shared_budget: bool,
    ) -> Self {
        layers.iter_mut().for_each(crate::value::bound_owned_layer);
        if let Some(user) = &mut services.user {
            user.reject_if_too_deep();
        }
        crate::value::bound_owned_layer(&mut services.session);
        crate::value::bound_owned_layer(&mut services.old_input);
        crate::value::bound_owned_layer(&mut services.context);
        let layers: Vec<_> = layers.into_iter().map(Rc::new).collect();
        let limits = budget.limits();
        let mut eval = Self {
            layer_count: layers.len(),
            layers,
            top_level: Rc::default(),
            top_level_visible: true,
            shared_layers: None,
            facts_visible: true,
            scopes: vec![Default::default()],
            spare_scopes: Vec::new(),
            scope_start: 0,
            view_start: 0,
            undo: Vec::new(),
            undo_start: 0,
            services: Rc::new(services),
            method_cache: Rc::default(),
            budget,
            shared_budget,
            depth: Rc::new(Cell::new(0)),
            expansion: limits.expansion,
            value_bytes: limits.output,
            data_depth: limits.depth,
            aliases: Default::default(),
            flow: CodeFlow::Normal,
            host: None,
            is_root: true,
        };
        let bag_limits = crate::render::components::BagLimits::new(&eval);
        for layer in &mut eval.layers {
            for value in Rc::make_mut(layer).values_mut() {
                crate::render::components::bind_attribute_bags_infallible(value, &bag_limits);
            }
        }
        if let Some(services) = Rc::get_mut(&mut eval.services) {
            if let Some(user) = &mut services.user {
                crate::render::components::bind_attribute_bags_infallible(user, &bag_limits);
            }
            for map in [
                &mut services.session,
                &mut services.old_input,
                &mut services.context,
            ] {
                for value in map.values_mut() {
                    crate::render::components::bind_attribute_bags_infallible(value, &bag_limits);
                }
            }
        }
        eval
    }

    pub(crate) fn set_host(&mut self, host: Option<crate::closures::SharedHost<'a, 'h>>) {
        self.host = host;
    }

    /// Copies this evaluator with another closure host, or with none.
    ///
    /// The maps behind the bindings are shared, so the copy is cheap: a map is copied only
    /// when something later writes through a shared handle.
    pub(crate) fn with_host<'x>(
        &self,
        host: Option<crate::closures::SharedHost<'a, 'x>>,
    ) -> Eval<'a, 'x> {
        Eval {
            layers: self.layers.clone(),
            top_level: Rc::clone(&self.top_level),
            top_level_visible: self.top_level_visible,
            shared_layers: self.shared_layers,
            facts_visible: self.facts_visible,
            scopes: self.scopes.clone(),
            spare_scopes: Vec::new(),
            scope_start: self.scope_start,
            layer_count: self.layer_count,
            view_start: self.view_start,
            undo: Vec::new(),
            undo_start: 0,
            services: Rc::clone(&self.services),
            method_cache: Rc::clone(&self.method_cache),
            aliases: self.aliases.clone(),
            budget: self.budget.clone(),
            shared_budget: self.shared_budget,
            depth: Rc::clone(&self.depth),
            expansion: self.expansion,
            value_bytes: self.value_bytes,
            data_depth: self.data_depth,
            flow: self.flow,
            host,
            is_root: false,
        }
    }

    /// Copies the visible bindings for a template closure and charges the copy.
    ///
    /// A definition costs one expansion and work unit plus one per block binding it retains.
    /// A data map is charged for its entries once, when it is first shared.
    pub(crate) fn snapshot(&self) -> Result<Eval<'a, 'static>> {
        let mut units = 1usize;
        let shared = |map: &Rc<ValueMap<'a>>| Rc::strong_count(map) == 1;
        for scope in &self.scopes[self.scope_start..] {
            units = units.saturating_add(scope.bindings.len());
            if shared(&scope.data) {
                units = units.saturating_add(scope.data.len());
            }
        }
        if self.top_level_visible && shared(&self.top_level) {
            units = units.saturating_add(self.top_level.len());
        }
        for layer in &self.layers {
            if shared(layer) {
                units = units.saturating_add(layer.len());
            }
        }
        self.budget.charge_work(units)?;
        self.budget.charge_expansion(units)?;
        Ok(self.with_host(None))
    }

    /// Starts a fresh view-base scope for a closure body without hiding captured `top_level` data.
    pub(crate) fn enter_closure_scope(&mut self) {
        self.view_start = self.scopes.len();
        self.scopes.push(Scope::default());
    }

    /// Binds a name until the end of the enclosing view, whatever block it is called from.
    pub(crate) fn bind_in_view(&mut self, name: String, value: Value<'a>) -> Result<()> {
        if let Some(scope) = self.scopes.get_mut(self.view_start) {
            if Rc::strong_count(&scope.bindings) > 1 {
                self.budget.charge_work(scope.bindings.len())?;
            }
            Rc::make_mut(&mut scope.bindings).insert(
                name.clone(),
                Some(Binding {
                    value: Rc::new(value),
                    mutable: false,
                }),
            );
        }
        if let Some(inner) = self.scopes.get_mut(self.view_start + 1..) {
            for scope in inner {
                if scope.bindings.contains_key(&name) {
                    if Rc::strong_count(&scope.bindings) > 1 {
                        self.budget.charge_work(scope.bindings.len())?;
                    }
                    Rc::make_mut(&mut scope.bindings).shift_remove(&name);
                }
            }
        }
        Ok(())
    }

    /// Calls a template closure through the render's host.
    fn enter_closure<'v>(
        &mut self,
        closure: &crate::closures::TemplateClosure<'a>,
        args: &'v [Value<'a>],
        span: Span,
    ) -> Result<Value<'a>> {
        let Some(host) = &self.host else {
            return Err(at(
                fault(format!(
                    "captured block `{}` is called outside its render",
                    closure.name
                )),
                span,
            ));
        };
        host.enter(crate::closures::BodyCall {
            closure,
            args,
            span: Some(span),
        })
        .map_err(|error| at(error, span))
    }

    fn charge_snapshot(&self) -> Result<()> {
        for layer in &self.layers {
            for (key, value) in layer.iter() {
                self.budget.charge_work(key.len())?;
                value.charge_copy(&self.budget)?;
            }
        }
        for (key, value) in self.top_level.iter() {
            self.budget.charge_work(key.len())?;
            value.charge_copy(&self.budget)?;
        }
        for scope in &self.scopes {
            self.budget.charge_work(1)?;
            for (name, binding) in scope.bindings.iter() {
                self.budget.charge_work(name.len())?;
                if let Some(binding) = binding {
                    binding.value.charge_copy(&self.budget)?;
                }
            }
            for (key, value) in scope.data.iter() {
                self.budget.charge_work(key.len())?;
                value.charge_copy(&self.budget)?;
            }
        }
        for undo in &self.undo {
            undo.value.charge_copy(&self.budget)?;
        }
        Ok(())
    }

    pub(crate) fn retain_shared_layers(mut self, count: Option<usize>) -> Self {
        self.shared_layers = count;
        self
    }

    pub(crate) fn with_top_level(mut self, values: ValueMap<'a>) -> Result<Self> {
        let mut values = crate::value::check_owned_layer(values)?;
        self.install_top_level(&mut values)?;
        Ok(self)
    }

    pub(crate) fn install_top_level(&mut self, values: &mut ValueMap<'a>) -> Result<()> {
        let limits = crate::render::components::BagLimits::new(self);
        for value in values.values_mut() {
            crate::render::components::bind_attribute_bags_checked(value, &limits)?;
        }
        self.top_level = Rc::new(std::mem::take(values));
        Ok(())
    }

    pub(crate) fn take_top_level(&mut self) -> ValueMap<'a> {
        Rc::try_unwrap(std::mem::take(&mut self.top_level)).unwrap_or_else(|rc| (*rc).clone())
    }

    pub(crate) fn has_top_level(&self) -> bool {
        !self.top_level.is_empty()
    }

    pub(crate) fn with_view<T>(
        &mut self,
        data: ValueMap<'a>,
        isolated: bool,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.with_view_data(data, None, isolated, run)
    }

    pub(crate) fn with_component_view<T>(
        &mut self,
        data: ValueMap<'a>,
        props: Rc<ValueMap<'a>>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.with_view_data(data, Some(props), true, run)
    }

    fn with_view_data<T>(
        &mut self,
        data: ValueMap<'a>,
        props: Option<Rc<ValueMap<'a>>>,
        isolated: bool,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let start = self.scopes.len();
        let view_start = std::mem::replace(&mut self.view_start, start);
        let top_level_visible = std::mem::replace(&mut self.top_level_visible, false);
        let scope_start = self.scope_start;
        let layer_count = self.layer_count;
        let facts_visible = self.facts_visible;
        let aliases = std::mem::take(&mut self.aliases);
        let flow = std::mem::take(&mut self.flow);
        let boundary = self.undo.len();
        let undo_start = std::mem::replace(&mut self.undo_start, boundary);
        if isolated {
            self.scope_start = start;
            self.layer_count = self.layer_count.min(self.shared_layers.unwrap_or(0));
            self.facts_visible &= self.shared_layers.is_some();
        }
        let result = self.scoped(|eval| {
            if let Some(scope) = eval.scopes.last_mut() {
                scope.data = Rc::new(data);
                scope.props = props;
            }
            run(eval)
        });
        while self.undo.len() > boundary {
            let undo = self.undo.pop();
            if let Some(undo) = undo
                && let Some((_, Some(binding))) =
                    Rc::make_mut(&mut self.scopes[undo.scope].bindings).get_index_mut(undo.binding)
            {
                binding.value = undo.value;
            }
        }
        self.undo_start = undo_start;
        self.scope_start = scope_start;
        self.layer_count = layer_count;
        self.facts_visible = facts_visible;
        self.top_level_visible = top_level_visible;
        self.view_start = view_start;
        self.aliases = aliases;
        self.flow = flow;
        result
    }

    pub(crate) fn import(&mut self, tree: &str) {
        use self::imports::register;
        register(tree, "", &mut self.aliases);
    }

    pub(crate) fn path_name<'b>(&self, path: &'b [String]) -> std::borrow::Cow<'b, str> {
        match path {
            [name] if !self.aliases.contains_key(name) => std::borrow::Cow::Borrowed(name),
            _ => std::borrow::Cow::Owned(self.resolve_path(path)),
        }
    }

    fn resolve_path(&self, path: &[String]) -> String {
        if let Some((head, tail)) = path.split_first()
            && let Some(prefix) = self.aliases.get(head)
        {
            return if tail.is_empty() {
                prefix.clone()
            } else {
                format!("{prefix}::{}", tail.join("::"))
            };
        }
        path.join("::")
    }

    pub(crate) fn lookup(&self, name: &str) -> Option<Value<'a>> {
        self.lookup_ref(name).map(std::borrow::Cow::into_owned)
    }

    pub(crate) fn lookup_ref(&self, name: &str) -> Option<std::borrow::Cow<'_, Value<'a>>> {
        use std::borrow::Cow::{Borrowed, Owned};
        for scope in self.scopes[self.scope_start..].iter().rev() {
            if let Some(binding) = scope.bindings.get(name) {
                return binding
                    .as_ref()
                    .map(|binding| Borrowed(binding.value.as_ref()));
            }
            if let Some(value) = scope.view_value(name) {
                return Some(Borrowed(value));
            }
            if name == crate::implicit::LOOP
                && let Some(state) = &scope.loop_state
            {
                return Some(Owned(state.materialize()));
            }
        }
        if self.top_level_visible
            && let Some(value) = self.top_level.get(name)
        {
            return Some(Borrowed(value));
        }
        let value = self.layers[..self.layer_count]
            .iter()
            .rev()
            .find_map(|layer| layer.get(name))
            .map(Borrowed);
        if value.is_none() && self.facts_visible {
            return match name {
                crate::implicit::USER => self.services.user.as_ref().map(Borrowed),
                crate::implicit::ERRORS => self.services.errors.as_ref().map(|bags| {
                    Owned(crate::render::errors::error_bag(Rc::clone(bags), "default"))
                }),
                _ => None,
            };
        }
        value
    }

    pub(crate) fn copy_binding(&self, name: &str) -> Result<Option<Value<'a>>> {
        self.lookup_ref(name)
            .map(|value| match value {
                std::borrow::Cow::Borrowed(value) => {
                    self.budget.charge_work(name.len())?;
                    value.charge_copy(&self.budget)?;
                    Ok(value.clone())
                }
                std::borrow::Cow::Owned(value) => Ok(value),
            })
            .transpose()
    }

    pub(crate) fn bind(&mut self, name: String, value: Value<'a>, mutable: bool) {
        if let Some(scope) = self.scopes.last_mut() {
            Rc::make_mut(&mut scope.bindings).insert(
                name,
                Some(Binding {
                    value: Rc::new(value),
                    mutable,
                }),
            );
        }
    }

    pub(crate) fn unset(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            Rc::make_mut(&mut scope.bindings).insert(name.to_owned(), None);
        }
    }

    pub(crate) fn bind_loop(&mut self, state: LoopState<'a>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.loop_state = Some(state);
        }
    }

    pub(crate) fn inherited_loop(&self) -> LoopState<'a> {
        if let Some(state) = self.local_loop() {
            return state.child();
        }
        LoopState::from_parent(self.lookup(crate::implicit::LOOP).unwrap_or(Value::Null))
    }

    fn local_loop(&self) -> Option<&LoopState<'a>> {
        for scope in self.scopes[self.scope_start..].iter().rev() {
            if scope.bindings.contains_key("loop") || scope.view_value("loop").is_some() {
                return None;
            }
            if scope.loop_state.is_some() {
                return scope.loop_state.as_ref();
            }
        }
        None
    }

    pub(crate) fn with_component_binding<T>(
        &mut self,
        component: Option<Value<'a>>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(component) = component else {
            return run(self);
        };
        let Some(scope) = self.scopes.len().checked_sub(1) else {
            return run(self);
        };
        let name = crate::implicit::COMPONENT.to_owned();
        let previous = Rc::make_mut(&mut self.scopes[scope].bindings).insert(
            name.clone(),
            Some(Binding {
                value: Rc::new(component),
                mutable: false,
            }),
        );
        let result = run(self);
        if let Some(previous) = previous {
            Rc::make_mut(&mut self.scopes[scope].bindings).insert(name, previous);
        } else {
            Rc::make_mut(&mut self.scopes[scope].bindings).shift_remove(&name);
        }
        result
    }

    pub(crate) fn has_registered_methods(&self) -> bool {
        !self.services.methods.is_empty()
    }

    pub(crate) fn typed_receiver(&self, name: &str, value: Value<'a>) -> Result<Value<'a>> {
        if value.is_null() || matches!(value, Value::Object(_)) {
            return Ok(value);
        }
        let name = name.trim();
        let mut matches = self.services.methods.iter().filter(|method| {
            let qualified = (method.type_name)();
            qualified == name || qualified.rsplit("::").next() == Some(name)
        });
        let Some(method) = matches.next() else {
            return Ok(value);
        };
        if matches.next().is_some() {
            return Err(fault(format!("ambiguous method receiver type `{name}`")));
        }
        (method.wrap)(value)
    }

    fn attribute_bag_extension_method(
        &self,
        bag: &crate::attributes::AttributeBag,
        name: &str,
        args: &CallArgs,
        operands: &[Value<'a>],
    ) -> Result<Value<'a>> {
        if self.services.attribute_bag_methods.is_empty() {
            return Err(fault(format!("invalid attribute bag method `{name}`")));
        }
        self.budget.charge_work(1usize.saturating_add(name.len()))?;
        let Some(method) = self.services.attribute_bag_methods.get(name) else {
            return Err(fault(format!("invalid attribute bag method `{name}`")));
        };
        self.budget.charge_work(1)?;
        if !args.types.is_empty() {
            return Err(fault(format!("`{name}` does not accept type arguments")));
        }
        if args
            .values
            .iter()
            .any(|expr| matches!(expr.kind, ExprKind::NamedArgument { .. }))
        {
            return Err(fault(format!("`{name}` does not accept named arguments")));
        }
        if operands
            .iter()
            .any(|value| matches!(value, Value::Object(object) if object.is_callable()))
        {
            return Err(fault(format!("`{name}` does not accept closure arguments")));
        }
        #[cfg(feature = "check")]
        {
            let signature = &method.signature;
            let min = signature
                .parameters
                .iter()
                .rposition(|ty| !matches!(ty, crate::shape::TypeDesc::Option(_)))
                .map_or(0, |index| index + 1);
            let max = signature
                .variadic
                .is_none()
                .then_some(signature.parameters.len());
            if operands.len() < min || max.is_some_and(|max| operands.len() > max) {
                return Err(fault(match max {
                    Some(max) if min == max => format!(
                        "`{name}` expects {min} argument{}, got {}",
                        if min == 1 { "" } else { "s" },
                        operands.len()
                    ),
                    Some(max) => format!(
                        "`{name}` expects {min} to {max} arguments, got {}",
                        operands.len()
                    ),
                    None => format!(
                        "`{name}` expects at least {min} argument{}, got {}",
                        if min == 1 { "" } else { "s" },
                        operands.len()
                    ),
                }));
            }
        }
        let ctx = crate::extend::AttributeBagMethodContext::new(&self.budget);
        let mut value = (method.invoke)(bag, operands, &ctx)?;
        let limits = crate::render::components::BagLimits::new(self);
        if let Err(error) =
            crate::render::components::bind_attribute_bags_checked(&mut value, &limits)
        {
            value.discard_deep_owned();
            return Err(error);
        }
        Ok(value)
    }

    fn registered_method(
        &self,
        receiver: &Value<'a>,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>> {
        let receiver_name = receiver.type_name();
        if let Some(entry) = self
            .services
            .methods
            .iter()
            .find(|entry| (entry.type_name)() == receiver_name)
        {
            if !entry.names.contains(&name) {
                return Err(fault(format!("unknown method `{name}` on {receiver_name}")));
            }
            let mut value = (entry.invoke)(&self.method_cache, receiver, name, args)?;
            let limits = crate::render::components::BagLimits::new(self);
            if let Err(error) =
                crate::render::components::bind_attribute_bags_checked(&mut value, &limits)
            {
                value.discard_deep_owned();
                return Err(error);
            }
            return Ok(value);
        }
        let mut methods = self
            .services
            .methods
            .iter()
            .filter(|entry| entry.names.contains(&name));
        let Some(method) = methods.next() else {
            return Err(fault(format!(
                "unknown method `{name}` on {}",
                receiver.type_name()
            )));
        };
        if methods.next().is_some() {
            return Err(fault(format!(
                "ambiguous method `{name}`; declare the receiver type"
            )));
        }
        let mut value = (method.invoke)(&self.method_cache, receiver, name, args)?;
        let limits = crate::render::components::BagLimits::new(self);
        if let Err(error) =
            crate::render::components::bind_attribute_bags_checked(&mut value, &limits)
        {
            value.discard_deep_owned();
            return Err(error);
        }
        Ok(value)
    }

    pub(crate) fn scoped<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes
            .push(self.spare_scopes.pop().unwrap_or_default());
        let result = run(self);
        if let Some(mut scope) = self.scopes.pop() {
            scope.bindings = Rc::default();
            scope.loop_state = None;
            scope.data = Rc::default();
            scope.props = None;
            self.spare_scopes.push(scope);
        }
        result
    }

    pub(crate) fn with_capture_imports<T>(
        &mut self,
        rejection: &crate::error::CompletionRejection,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let imports = self.aliases.clone();
        let result = run(self);
        if result.as_ref().is_err_and(|error| rejection.matches(error)) {
            self.aliases = imports;
        }
        result
    }

    pub(crate) fn charge_iteration(&self) -> Result<()> {
        self.budget.charge_work(1)?;
        self.budget.charge_iteration()
    }

    pub(crate) fn entries<'v>(&self, value: &Value<'v>) -> Result<Vec<(Value<'v>, Value<'v>)>> {
        value.charge_entries_work(&self.budget)?;
        let entries = value.entries(self.expansion_limit())?;
        if matches!(
            value,
            Value::Object(object)
                if object.native_seq_len().is_none() && !object.is_native_map()
        ) {
            self.budget.charge_work(entries.len())?;
        }
        self.charge_expansion(entries.len())?;
        Ok(entries)
    }

    pub(crate) fn take_entries(&self, value: Value<'a>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        value.charge_entries_work(&self.budget)?;
        let limit = self.expansion_limit();
        match value {
            Value::List(values) => {
                if values.len() > limit {
                    return Err(expansion_error());
                }
                self.charge_expansion(values.len())?;
                Ok(values
                    .into_iter()
                    .enumerate()
                    .map(|(index, item)| (Value::Int(index as i64), item))
                    .collect())
            }
            Value::Map(values) => {
                if values.len() > limit {
                    return Err(expansion_error());
                }
                self.charge_expansion(values.len())?;
                Ok(values
                    .into_iter()
                    .map(|(key, item)| (Value::string(key), item))
                    .collect())
            }
            other => {
                let entries = other.entries(limit)?;
                if matches!(
                    other,
                    Value::Object(object)
                        if object.native_seq_len().is_none() && !object.is_native_map()
                ) {
                    self.budget.charge_work(entries.len())?;
                }
                self.charge_expansion(entries.len())?;
                Ok(entries)
            }
        }
    }

    pub(crate) fn expansion_limit(&self) -> usize {
        if self.shared_budget {
            self.budget.remaining_expansion()
        } else {
            self.expansion
        }
    }

    pub(crate) fn budget(&self) -> &crate::engine::RenderBudget {
        &self.budget
    }

    pub(crate) fn has_shared_budget(&self) -> bool {
        self.shared_budget
    }

    pub(crate) fn with_shared_budget<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let previous = std::mem::replace(&mut self.shared_budget, true);
        let result = run(self);
        self.shared_budget = previous;
        result
    }

    pub(crate) fn charge_expansion(&self, entries: usize) -> Result<()> {
        if self.shared_budget {
            self.budget.charge_expansion(entries)?;
        }
        Ok(())
    }

    pub(crate) fn bind_pattern(
        &mut self,
        pattern: &Pattern,
        value: &Value<'a>,
        mutable: bool,
    ) -> Result<()> {
        if let PatternKind::Binding(name) = &pattern.kind {
            value.charge_copy(&self.budget)?;
            self.bind(name.clone(), value.clone(), mutable);
            return Ok(());
        }
        let mut bindings = ValueMap::new();
        if !self.pattern(pattern, value, &mut bindings)? {
            return Err(at(
                fault("binding pattern does not match the value"),
                pattern.span,
            ));
        }
        for (name, value) in bindings {
            self.bind(name, value, mutable);
        }
        Ok(())
    }

    pub(crate) fn loop_binding(
        &mut self,
        pattern: &Pattern,
        key: Value<'a>,
        value: Value<'a>,
        keyed: bool,
    ) -> Result<()> {
        if let PatternKind::Binding(name) = &pattern.kind {
            if let Err(error) = value.charge_copy(&self.budget) {
                value.discard_deep_owned();
                return Err(error);
            }
            self.bind(name.clone(), value, false);
            return Ok(());
        }
        if keyed
            && let PatternKind::Tuple(items) = &pattern.kind
            && let [
                Pattern {
                    kind: PatternKind::Binding(key_name),
                    ..
                },
                Pattern {
                    kind: PatternKind::Binding(value_name),
                    ..
                },
            ] = items.as_slice()
        {
            if 2 > self.expansion_limit() {
                key.discard_deep_owned();
                value.discard_deep_owned();
                return Err(expansion_error());
            }
            if let Err(error) = self.charge_expansion(2) {
                key.discard_deep_owned();
                value.discard_deep_owned();
                return Err(error);
            }
            let check = if self.budget.has_work_limit() {
                self.budget
                    .charge_work(1)
                    .and_then(|()| key.charge_copy(&self.budget))
                    .and_then(|()| value.charge_copy(&self.budget))
                    .and_then(|()| key.charge_copy(&self.budget))
                    .and_then(|()| value.charge_copy(&self.budget))
            } else {
                key.charge_copy(&self.budget)
                    .and_then(|()| value.charge_copy(&self.budget))
            };
            if let Err(error) = check {
                key.discard_deep_owned();
                value.discard_deep_owned();
                return Err(error);
            }
            self.bind(key_name.clone(), key, false);
            self.bind(value_name.clone(), value, false);
            return Ok(());
        }
        let value =
            if keyed && matches!(&pattern.kind, PatternKind::Tuple(items) if items.len() == 2) {
                Value::List(vec![key, value])
            } else {
                value
            };
        self.bind_pattern(pattern, &value, false)
    }

    /// Evaluates an expression with strict runtime type checking.
    pub(crate) fn eval(&mut self, expr: &Expr) -> Result<Value<'a>> {
        self.evaluate(expr, false)
    }

    pub(crate) fn optional(&mut self, expr: &Expr) -> Result<Value<'a>> {
        self.evaluate(expr, true)
    }

    fn evaluate(&mut self, expr: &Expr, missing: bool) -> Result<Value<'a>> {
        let depth = self.depth.get();
        if depth >= 48 {
            return Err(at(LimitDiagnostic::ExpressionDepth.error(None), expr.span));
        }
        self.budget
            .charge_work(1)
            .map_err(|error| at(error, expr.span))?;
        self.depth.set(depth + 1);
        let result = self.inner(expr, missing).and_then(|mut value| {
            if matches!(value, Value::List(_) | Value::Map(_))
                && let Err(error) = value.check_owned_work(&self.budget)
            {
                value.discard_deep_owned();
                return Err(error);
            }
            if crate::render::components::is_unbound_attribute_bag(&value) {
                let limits = crate::render::components::BagLimits::new(self);
                if let Err(error) =
                    crate::render::components::bind_attribute_bags_checked(&mut value, &limits)
                {
                    value.discard_deep_owned();
                    return Err(error);
                }
            }
            self.check_value(&value)?;
            Ok(value)
        });
        self.depth.set(depth);
        result.map_err(|error| at(error, expr.span))
    }

    pub(crate) fn check_borrowed_receiver(&self, receiver: &Expr, value: &Value<'a>) -> Result<()> {
        if self.depth.get() >= 48 {
            return Err(LimitDiagnostic::ExpressionDepth.error(receiver.span));
        }
        self.budget
            .charge_work(1)
            .and_then(|()| self.check_value(value))
            .map_err(|error| at(error, receiver.span))
    }

    pub(crate) fn check_value(&self, value: &Value<'a>) -> Result<()> {
        check_value(value, self.expansion, self.value_bytes)
    }

    pub(crate) fn check_expansion(&self, count: usize) -> Result<()> {
        if count > self.expansion {
            return Err(expansion_error());
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn read_field(
        receiver: &Value<'a>,
        name: &str,
        nullable: bool,
        budget: &crate::engine::RenderBudget,
    ) -> Result<Value<'a>> {
        if nullable && receiver.is_null() {
            return Ok(Value::Null);
        }
        #[cfg(feature = "format")]
        if matches!(receiver, Value::Object(_))
            && let Some(result) = crate::formatting::property(name, receiver)
        {
            return result;
        }
        budget.charge_work(name.len())?;
        match receiver {
            Value::Json(serde_json::Value::Object(fields)) => {
                if let Some(value) = fields.get(name) {
                    return Ok(Value::Json(value));
                }
            }
            Value::Map(fields) => {
                if let Some(value) = fields.get(name) {
                    value.charge_copy(budget)?;
                    return Ok(value.clone());
                }
            }
            Value::Object(object)
                if !receiver.is_marked_html() && object.native_seq_len().is_none() =>
            {
                if let Some(value) = object.field(name) {
                    return Ok(value);
                }
            }
            _ => {
                return Err(fault(format!(
                    "cannot read field `{name}` on {}",
                    receiver.type_name()
                )));
            }
        }
        if nullable {
            return Ok(Value::Null);
        }
        let keys: Vec<std::borrow::Cow<'_, str>> = match receiver {
            Value::Map(fields) => fields
                .keys()
                .map(|k| std::borrow::Cow::Borrowed(k.as_str()))
                .collect(),
            Value::Json(serde_json::Value::Object(fields)) => fields
                .keys()
                .map(|k| std::borrow::Cow::Borrowed(k.as_str()))
                .collect(),
            Value::Object(object) => object.native_field_names().unwrap_or_default(),
            _ => Vec::new(),
        };
        let keys: Vec<&str> = keys.iter().map(std::borrow::Cow::as_ref).collect();
        Err(fault(format!(
            "{} has no field `{name}`; available fields: {}",
            receiver.type_name(),
            keys.join(", ")
        )))
    }

    pub(crate) fn has_alias(&self, name: &str) -> bool {
        self.aliases.contains_key(name)
    }

    fn inner(&mut self, expr: &Expr, missing: bool) -> Result<Value<'a>> {
        match &expr.kind {
            ExprKind::Literal(value) => {
                if let Literal::String(text) = value {
                    self.budget.charge_work(text.len())?;
                }
                Ok(literal(value))
            }
            ExprKind::Path(path) => {
                let name = self.path_name(path);
                if let Some(value) = self.copy_binding(&name)? {
                    return Ok(value);
                }
                if missing {
                    return Ok(Value::Null);
                }
                Err(fault(format!("undefined variable or constant `{name}`")))
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                self.check_expansion(items.len())?;
                self.charge_expansion(items.len())?;
                self.arguments(items).map(Value::List)
            }
            ExprKind::Map(items) => {
                self.check_expansion(items.len())?;
                self.charge_expansion(items.len())?;
                let mut map = ValueMap::new();
                for (field, value) in items {
                    let field = match field {
                        MapKey::Static(field) => {
                            self.budget.charge_work(field.len())?;
                            field.clone()
                        }
                        MapKey::Computed(expr) => key(&self.eval(expr)?)?,
                    };
                    map.insert(field, self.eval(value)?);
                }
                Ok(Value::Map(map))
            }
            ExprKind::ConditionalEntry { value, condition } => {
                if boolean(&self.eval(condition)?)? {
                    self.eval(value)
                } else {
                    Ok(Value::Null)
                }
            }
            ExprKind::NamedArgument { value, .. } => self.eval(value),
            ExprKind::Field {
                receiver,
                name,
                optional,
            } => {
                if let ExprKind::Path(path) = &receiver.kind
                    && matches!(path.as_slice(), [name] if name == crate::implicit::LOOP)
                    && !self.aliases.contains_key("loop")
                    && let Some(state) = self.local_loop()
                {
                    self.check_expansion(LoopState::FIELD_COUNT)
                        .map_err(|error| at(error, receiver.span))?;
                    if let Some(value) = state.field(name) {
                        return Ok(value);
                    }
                }
                let nullable = missing || *optional;
                if let ExprKind::Path(path) = &receiver.kind
                    && let Some(value) = self.lookup_ref(&self.path_name(path))
                {
                    self.check_borrowed_receiver(receiver, &value)?;
                    return Self::read_field(&value, name, nullable, &self.budget);
                }
                let receiver = self.evaluate(receiver, nullable)?;
                Self::read_field(&receiver, name, nullable, &self.budget)
            }
            ExprKind::Index {
                receiver,
                index,
                optional,
            } => {
                let nullable = missing || *optional;
                let receiver = self.evaluate(receiver, nullable)?;
                if receiver.is_null() && nullable {
                    return Ok(Value::Null);
                }
                let index = self.eval(index)?;
                lookup_index(&receiver, &index, self.call_limits())?.map_or_else(
                    || {
                        if nullable {
                            Ok(Value::Null)
                        } else {
                            Err(fault(format!(
                                "missing key or out-of-range index `{}`",
                                index.display().unwrap_or_default()
                            )))
                        }
                    },
                    Ok,
                )
            }
            ExprKind::Call { callee, args } => self.call(callee, args),
            ExprKind::Method {
                receiver,
                name,
                optional,
                args,
            } => {
                // Metadata methods need neither ownership of the receiver nor a depth walk.
                if args.values.is_empty()
                    && matches!(
                        name.as_str(),
                        "len" | "is_empty" | "is_not_empty" | "first" | "last"
                    )
                    && let ExprKind::Path(path) = &receiver.kind
                    && let Some(value) = self.lookup_ref(&self.path_name(path))
                    && matches!(value.type_name(), "list" | "map")
                    && !matches!(&*value, Value::Object(_))
                {
                    self.check_borrowed_receiver(receiver, &value)?;
                    if let Some(result) =
                        library::method_with_limits(name, &value, vec![], self.call_limits())
                    {
                        return result;
                    }
                }
                let value = self.evaluate(receiver, *optional || missing)?;
                if value.is_null() && (*optional || missing) {
                    return Ok(Value::Null);
                }
                if (matches!(value.type_name(), "list" | "map")
                    || matches!(&value, Value::Object(object) if object.is_native_map()))
                    && statements::is_mutator(name)
                {
                    return self.mutate(receiver, name, &args.values);
                }
                if name == "parse" {
                    return parse_number(&value, args);
                }
                let operands = self.arguments(&args.values)?;
                if !self.services.attribute_bag_methods.is_empty()
                    && let Some(bag) = crate::render::components::Bag::extract(&value)
                    && !crate::render::components::is_native_attribute_bag_method(name)
                {
                    return self.attribute_bag_extension_method(bag, name, args, &operands);
                }
                self.check_string_method(name, &value, &operands)?;
                let operands = Operands(operands, self.host.clone());
                #[cfg(feature = "format")]
                if value.php_collection().is_some() {
                    let mut closures = operands.closures();
                    if let Some(result) =
                        crate::formatting::php_migration::PhpCollection::dispatch_method(
                            &value,
                            name,
                            operands.borrow(&mut closures, self.call_limits())?,
                            self.call_limits(),
                            Some(&self.services.handles),
                        )
                    {
                        return result;
                    }
                }
                let mut closures = operands.closures();
                library::method_with_limits(
                    name,
                    &value,
                    operands.borrow(&mut closures, self.call_limits())?,
                    self.call_limits(),
                )
                .unwrap_or_else(|| self.registered_method(&value, name, &operands.0))
            }
            ExprKind::Try(value) => {
                let value = self.eval(value)?;
                if value.is_null() {
                    Err(fault("postfix ? encountered None or a failed parse"))
                } else {
                    Ok(value)
                }
            }
            ExprKind::Cast { value, ty } => cast(&self.eval(value)?, ty),
            ExprKind::Unary { op, value } => {
                let value = self.eval(value)?;
                match op {
                    UnaryOp::Not => Ok(Value::Bool(!boolean(&value)?)),
                    UnaryOp::Negate => match value.scalar() {
                        Value::Int(value) => value
                            .checked_neg()
                            .map(Value::Int)
                            .ok_or_else(|| fault("integer overflow")),
                        Value::Float(value) => Ok(Value::Float(-value)),
                        _ => Err(fault("negation requires a number")),
                    },
                }
            }
            ExprKind::Binary { op, left, right } => {
                let left = self.evaluate(left, *op == BinaryOp::Coalesce)?;
                match op {
                    BinaryOp::Coalesce => {
                        if left.is_null() {
                            self.eval(right)
                        } else {
                            Ok(left)
                        }
                    }
                    BinaryOp::And if !boolean(&left)? => Ok(Value::Bool(false)),
                    BinaryOp::Or if boolean(&left)? => Ok(Value::Bool(true)),
                    _ => binary(op, &left, &self.eval(right)?, self.call_limits()),
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let start = start
                    .as_ref()
                    .map(|value| range::bound(&self.eval(value)?, self.call_limits(), false))
                    .transpose()?;
                let end = end
                    .as_ref()
                    .map(|value| range::bound(&self.eval(value)?, self.call_limits(), false))
                    .transpose()?;
                Range::new(start, end, *inclusive).map(Value::object)
            }
            ExprKind::If {
                test,
                then,
                otherwise,
            } => {
                if boolean(&self.eval(test)?)? {
                    self.block(then)
                } else if let Some(otherwise) = otherwise {
                    self.eval(otherwise)
                } else {
                    Ok(Value::Null)
                }
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Match { value, arms } => {
                let value = self.eval(value)?;
                for arm in arms {
                    let mut bindings = ValueMap::new();
                    if self.pattern(&arm.pattern, &value, &mut bindings)? {
                        let found = self.scoped(|this| {
                            for (name, value) in bindings {
                                this.bind(name, value, false);
                            }
                            if let Some(guard) = &arm.guard
                                && !boolean(&this.eval(guard)?)?
                            {
                                return Ok(None);
                            }
                            this.eval(&arm.value).map(Some)
                        })?;
                        if let Some(value) = found {
                            return Ok(value);
                        }
                    }
                }
                Err(fault("no match arm matched the value"))
            }
            ExprKind::Closure { params, body } => {
                if let [
                    Pattern {
                        kind: PatternKind::Binding(parameter),
                        ..
                    },
                ] = params.as_slice()
                    && let ExprKind::Field {
                        receiver,
                        name,
                        optional,
                    } = &body.kind
                    && matches!(&receiver.kind, ExprKind::Path(path) if matches!(path.as_slice(), [name] if name == parameter))
                    && !self.aliases.contains_key(parameter)
                {
                    return Ok(Value::object(FieldClosure {
                        name: name.clone(),
                        optional: *optional,
                        receiver: receiver.span,
                        body: body.span,
                        depth: Rc::clone(&self.depth),
                        budget: self.budget.clone(),
                        expansion: self.expansion,
                        value_bytes: self.value_bytes,
                    }));
                }
                self.charge_snapshot()?;
                Ok(Value::object(Closure {
                    captured: self.with_host(None),
                    params: params.clone(),
                    body: (**body).clone(),
                }))
            }
        }
    }

    pub(crate) fn arguments(&mut self, expressions: &[Expr]) -> Result<Vec<Value<'a>>> {
        expressions.iter().map(|expr| self.eval(expr)).collect()
    }

    pub(crate) fn directive_arguments<'p>(
        &mut self,
        expressions: &'p [Expr],
    ) -> Result<EvaluatedDirectiveArgs<'p, 'a>> {
        let values = expressions
            .iter()
            .map(|expr| match &expr.kind {
                // A top-level directive label is metadata, not another evaluation step.
                ExprKind::NamedArgument { value, .. } => self.eval(value),
                _ => self.eval(expr),
            })
            .collect::<Result<_>>()?;
        Ok(EvaluatedDirectiveArgs {
            values,
            expressions,
        })
    }

    pub(crate) fn encoding_arguments(&mut self, args: &[Expr]) -> Result<Vec<Value<'a>>> {
        let mut result = Vec::new();
        for (index, expr) in args.iter().enumerate() {
            if index == 1
                && let ExprKind::List(flags) = &expr.kind
            {
                let mut values = Vec::new();
                for flag in flags {
                    if let ExprKind::Path(path) = &flag.kind
                        && path.len() == 1
                    {
                        values.push(Value::string(path[0].clone()));
                    } else {
                        values.push(self.eval(flag)?);
                    }
                }
                result.push(Value::List(values));
            } else {
                result.push(self.eval(expr)?);
            }
        }
        Ok(result)
    }

    fn call(&mut self, callee: &Expr, args: &CallArgs) -> Result<Value<'a>> {
        if let ExprKind::Path(path) = &callee.kind {
            let name = self.resolve_path(path);
            if self.lookup_ref(&name).is_none() {
                if name == "format" {
                    return self.format(&args.values);
                }
                if matches!(name.as_str(), "isset" | "empty") {
                    let value = match args.values.as_slice() {
                        [value] => self.optional(value)?,
                        _ => return Err(fault(format!("{name} expects one operand"))),
                    };
                    return Ok(Value::Bool(if name == "isset" {
                        !value.is_null()
                    } else {
                        library::blank(&value, self.call_limits())?
                    }));
                }
                let operands = if matches!(name.as_str(), "json" | "js") {
                    self.encoding_arguments(&args.values)?
                } else {
                    self.arguments(&args.values)?
                };
                return self.function(&name, operands);
            }
        }
        let callable = self.eval(callee)?;
        let args = self.arguments(&args.values)?;
        if let Value::Object(callable) = &callable
            && let Some(closure) = callable.template_closure()
        {
            return self.enter_closure(closure, &args, callee.span);
        }
        if let Value::Object(callable) = callable
            && let Some(result) = callable.call_in(&args, self.host.as_ref())
        {
            return result;
        }
        Err(fault("value is not callable"))
    }

    pub(crate) fn function(&self, name: &str, values: Vec<Value<'a>>) -> Result<Value<'a>> {
        if matches!(name, "str::repeat" | "php::str_repeat")
            && let [value, rest @ ..] = values.as_slice()
        {
            self.check_string_method("repeat", value, rest)?;
        }
        if matches!(name, "json" | "js") {
            let (encoded, entries) = library::encode(name, &values, self.call_limits())?;
            self.charge_expansion(entries)?;
            return Ok(Value::html(encoded));
        }
        let operands = Operands(values, self.host.clone());
        #[cfg(feature = "format")]
        let first_is_php_collection = operands
            .0
            .first()
            .is_some_and(|v| v.php_collection().is_some());
        let mut closures = operands.closures();
        let args = operands.borrow(&mut closures, self.call_limits())?;
        #[cfg(feature = "format")]
        if let Some(php_name) = name.strip_prefix("php::")
            && let Some(result) = crate::formatting::php_migration::collect_with_arena(
                php_name,
                &args,
                self.call_limits(),
                &self.services.handles,
            )
        {
            return result;
        }
        #[cfg(feature = "format")]
        let result = if let Some(clock) = &self.services.clock {
            library::function_with_clock_and_limits(name, args, clock.as_ref(), self.call_limits())
        } else {
            library::function_with_limits(name, args, self.call_limits())
        };
        #[cfg(not(feature = "format"))]
        let result = library::function_with_limits(name, args, self.call_limits());
        if let Some(result) = result {
            let value = result?;
            #[cfg(feature = "format")]
            if first_is_php_collection
                && matches!(
                    name,
                    "php::array_filter"
                        | "php::array_keys"
                        | "php::array_slice"
                        | "php::collection_pluck"
                )
            {
                let handle = crate::formatting::php_migration::PhpCollection::from_value(
                    &value,
                    self.call_limits(),
                    Some(&self.services.handles),
                )?;
                return Ok(Value::Object(handle));
            }
            return Ok(value);
        }
        if let Some(helper) = self.services.helpers.get(name) {
            let mut value = helper(&operands.0)?;
            let limits = crate::render::components::BagLimits::new(self);
            if let Err(error) =
                crate::render::components::bind_attribute_bags_checked(&mut value, &limits)
            {
                value.discard_deep_owned();
                return Err(error);
            }
            return Ok(value);
        }
        if let Some(result) = library::translations::call(
            name,
            &operands.0,
            self.services.translator.as_deref(),
            self.services.locale.as_deref(),
            self.call_limits(),
        ) {
            return result;
        }
        let from = match name {
            "session" => Some(&self.services.session),
            "old" => Some(&self.services.old_input),
            "context" => Some(&self.services.context),
            _ => None,
        };
        if let Some(from) = from {
            let [field, rest @ ..] = operands.0.as_slice() else {
                return Err(fault(format!("{name} requires a key")));
            };
            let field = library::string(field)?;
            return Ok(from
                .get(field)
                .cloned()
                .or_else(|| rest.first().cloned())
                .unwrap_or(Value::Null));
        }
        if matches!(name, "csrf_token" | "csrf_field") && operands.0.is_empty() {
            let token = self
                .services
                .session
                .get("_token")
                .ok_or_else(|| fault("CSRF requires a session token"))?;
            return if name == "csrf_field" {
                let token = token.as_str().map_or_else(
                    || token.display().map(std::borrow::Cow::Owned),
                    |text| Ok(std::borrow::Cow::Borrowed(text)),
                )?;
                let mut html = String::new();
                write_csrf_field(&token, |part| {
                    self.call_limits()
                        .check_bytes(html.len().checked_add(part.len()))?;
                    html.push_str(part);
                    Ok(())
                })?;
                Ok(Value::html(html))
            } else {
                Ok(token.clone())
            };
        }
        Err(fault(format!("unknown function `{name}`")))
    }

    pub(crate) fn call_limits(&self) -> library::CallLimits<'_> {
        library::CallLimits {
            output: self.budget.remaining_output(),
            expansion: self.expansion_limit(),
            depth: self.data_depth,
            work: Some(&self.budget),
            shared_budget: self.shared_budget,
        }
    }

    pub(crate) fn check_value_bytes(&self, bytes: Option<usize>) -> Result<()> {
        if bytes.is_none_or(|bytes| bytes > self.value_bytes) {
            return Err(LimitDiagnostic::TextOutput.error(None));
        }
        Ok(())
    }

    fn check_string_method(
        &self,
        name: &str,
        value: &Value<'_>,
        operands: &[Value<'_>],
    ) -> Result<()> {
        let Some(text) = value.as_str() else {
            return Ok(());
        };
        match (name, operands) {
            ("repeat", [count]) => {
                if let Ok(count) = integer(count)
                    && let Ok(count) = usize::try_from(count)
                {
                    self.check_value_bytes(text.len().checked_mul(count))?;
                }
            }
            ("replace", [from, to]) => {
                if let (Some(from), Some(to)) = (from.as_str(), to.as_str())
                    && to.len() > from.len()
                {
                    let matches = if from.len() > text.len() {
                        0
                    } else {
                        self.budget.charge_work(text.len())?;
                        text.matches(from).count()
                    };
                    let bytes = matches
                        .checked_mul(to.len() - from.len())
                        .and_then(|increase| text.len().checked_add(increase));
                    self.check_value_bytes(bytes)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn format(&mut self, args: &[Expr]) -> Result<Value<'a>> {
        let [
            Expr {
                kind: ExprKind::Literal(Literal::String(format)),
                ..
            },
            operands @ ..,
        ] = args
        else {
            return Err(fault("format requires a literal format string"));
        };
        let values = self.arguments(operands)?;
        let mut output = String::new();
        let mut position = 0;
        self.budget.charge_work(format.len())?;
        for piece in format_pieces(format)? {
            match piece {
                FormatPiece::Text(text) => {
                    self.budget.charge_work(text.len())?;
                    output.push_str(text);
                }
                FormatPiece::Positional => {
                    let value = values
                        .get(position)
                        .ok_or_else(|| fault("missing positional format argument"))?;
                    self.call_limits().charge_text(value)?;
                    let text = value.display_with_limits(self.call_limits())?;
                    self.budget.charge_work(text.len())?;
                    output.push_str(&text);
                    position += 1;
                }
                FormatPiece::Named(name) => {
                    let value = self
                        .lookup_ref(name)
                        .ok_or_else(|| fault(format!("undefined format variable `{name}`")))?;
                    self.call_limits().charge_text(&value)?;
                    let text = value.display_with_limits(self.call_limits())?;
                    self.budget.charge_work(text.len())?;
                    output.push_str(&text);
                }
            }
        }
        if position != values.len() {
            return Err(fault("unused positional format argument"));
        }
        Ok(Value::string(output))
    }

    fn block(&mut self, block: &Block) -> Result<Value<'a>> {
        self.scoped(|this| {
            this.statements(&block.statements)?;
            if this.flow == CodeFlow::Normal
                && let Some(tail) = &block.tail
            {
                return this.eval(tail);
            }
            Ok(Value::Null)
        })
    }

    fn pattern(
        &self,
        pattern: &Pattern,
        value: &Value<'a>,
        bindings: &mut ValueMap<'a>,
    ) -> Result<bool> {
        Ok(match &pattern.kind {
            PatternKind::Binding(name) => {
                value.charge_copy(&self.budget)?;
                bindings.insert(name.clone(), value.clone());
                true
            }
            PatternKind::Wildcard => true,
            PatternKind::Literal(expected) => {
                let expected = literal(expected);
                value.type_name() == expected.type_name()
                    && equal(value, &expected, self.call_limits())?
            }
            PatternKind::Path(path) => {
                let name = self.resolve_path(path);
                let expected = self
                    .lookup_ref(&name)
                    .ok_or_else(|| at(fault(format!("unknown constant `{name}`")), pattern.span))?;
                let both_maps = (value.type_name() == "map"
                    || matches!(value, Value::Object(object) if object.is_native_map()))
                    && (expected.type_name() == "map"
                        || matches!(expected.as_ref(), Value::Object(object) if object.is_native_map()));
                (value.type_name() == expected.type_name() || both_maps)
                    && equal(value, &expected, self.call_limits())?
            }
            PatternKind::Tuple(patterns) | PatternKind::List(patterns) => {
                if value.type_name() != "list" {
                    return Ok(false);
                }
                let entries = self.entries(value)?;
                if entries.len() != patterns.len() {
                    return Ok(false);
                }
                for (pattern, (_, item)) in patterns.iter().zip(entries) {
                    if !self.pattern(pattern, &item, bindings)? {
                        return Ok(false);
                    }
                }
                true
            }
            PatternKind::Or(patterns) => {
                for pattern in patterns {
                    let mut attempt = ValueMap::new();
                    if self.pattern(pattern, value, &mut attempt)? {
                        bindings.extend(attempt);
                        return Ok(true);
                    }
                }
                false
            }
        })
    }
}

pub(crate) fn at(mut error: Error, span: Span) -> Error {
    error.span.get_or_insert(span);
    error
}

pub(crate) fn write_csrf_field(
    token: &str,
    mut write: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    write("<input type=\"hidden\" name=\"_token\" value=\"")?;
    crate::encode::escape_parts(token, true, &mut write)?;
    write("\" autocomplete=\"off\">")
}

fn literal<'a>(value: &Literal) -> Value<'a> {
    match value {
        Literal::Null => Value::Null,
        Literal::Bool(value) => Value::Bool(*value),
        Literal::Int(value) => Value::Int(*value),
        Literal::Float(value) => Value::Float(*value),
        Literal::String(value) => Value::string(value.clone()),
    }
}

pub(crate) fn lookup_index<'a>(
    receiver: &Value<'a>,
    index: &Value<'a>,
    limits: library::CallLimits<'_>,
) -> Result<Option<Value<'a>>> {
    limits.charge_text(index)?;
    Ok(match receiver {
        Value::List(values) => usize::try_from(integer(index)?)
            .ok()
            .and_then(|index| values.get(index))
            .map(|value| {
                limits.charge_copy(value)?;
                Ok(value.clone())
            })
            .transpose()?,
        Value::Map(fields) => fields
            .get(&key(index)?)
            .map(|value| {
                limits.charge_copy(value)?;
                Ok(value.clone())
            })
            .transpose()?,
        Value::Json(serde_json::Value::Array(values)) => usize::try_from(integer(index)?)
            .ok()
            .and_then(|index| values.get(index))
            .map(Value::Json),
        Value::Json(serde_json::Value::Object(_)) => receiver.field(&key(index)?),
        Value::Object(object) if !receiver.is_marked_html() => {
            #[cfg(feature = "format")]
            if let Some(handle) = receiver.php_collection() {
                let k = crate::php_compat::array_key(index)?;
                return handle.get_key(&k, limits);
            }
            if let Some(len) = object.native_seq_len() {
                usize::try_from(integer(index)?)
                    .ok()
                    .filter(|&i| i < len)
                    .and_then(|i| object.native_seq_get(i))
            } else {
                receiver.field(&key(index)?)
            }
        }
        _ => return Err(fault(format!("cannot index {}", receiver.type_name()))),
    })
}

fn parse_number<'a>(receiver: &Value<'_>, args: &CallArgs) -> Result<Value<'a>> {
    let ([ty], []) = (args.types.as_slice(), args.values.as_slice()) else {
        return Err(fault("parse requires a numeric type and no arguments"));
    };
    let text = library::string(receiver)?;
    Ok(match ty.as_str() {
        "i64" => text.parse().map(Value::Int).unwrap_or(Value::Null),
        "f64" => text.parse().map(Value::Float).unwrap_or(Value::Null),
        _ => return Err(fault(format!("unsupported parse type `{ty}`"))),
    })
}

pub(crate) enum FormatPiece<'s> {
    Text(&'s str),
    Positional,
    Named(&'s str),
}

pub(crate) fn format_pieces(mut format: &str) -> Result<Vec<FormatPiece<'_>>> {
    let mut pieces = Vec::new();
    while let Some(index) = format.find(['{', '}']) {
        let (plain, rest) = format.split_at(index);
        pieces.push(FormatPiece::Text(plain));
        if rest.starts_with("{{") || rest.starts_with("}}") {
            pieces.push(FormatPiece::Text(&rest[..1]));
            format = &rest[2..];
        } else if let Some(rest) = rest.strip_prefix('{') {
            let (field, tail) = rest
                .split_once('}')
                .ok_or_else(|| fault("unterminated format placeholder"))?;
            if field.is_empty() {
                pieces.push(FormatPiece::Positional);
            } else {
                let mut chars = field.chars();
                if !chars
                    .next()
                    .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
                    || !chars.all(|ch| ch == '_' || ch.is_alphanumeric())
                {
                    return Err(fault(
                        "format placeholders must be empty or name a variable",
                    ));
                }
                pieces.push(FormatPiece::Named(field));
            }
            format = tail;
        } else {
            return Err(fault("unmatched } in format string"));
        }
    }
    pieces.push(FormatPiece::Text(format));
    Ok(pieces)
}

pub(crate) fn check_value(value: &Value<'_>, expansion: usize, value_bytes: usize) -> Result<()> {
    if let Some(error) = value.rejected_owned_error() {
        return Err(error);
    }
    let size = match value {
        Value::List(items) => items.len(),
        Value::Map(items) => items.len(),
        Value::Json(serde_json::Value::Array(items)) => items.len(),
        Value::Json(serde_json::Value::Object(items)) => items.len(),
        Value::Object(object) => object
            .native_seq_len()
            .or_else(|| object.native_map_len())
            .or_else(|| crate::render::components::bag_entry_len(value))
            .unwrap_or(0),
        _ => 0,
    };
    if size > expansion {
        return Err(expansion_error());
    }
    if let Value::Str(std::borrow::Cow::Owned(text)) | Value::Html(std::borrow::Cow::Owned(text)) =
        value
        && text.len() > value_bytes
    {
        return Err(LimitDiagnostic::TextOutput.error(None));
    }
    if value.is_marked_html()
        && let Some(text) = value.html_str()
        && text.len() > value_bytes
    {
        return Err(LimitDiagnostic::TextOutput.error(None));
    }
    Ok(())
}

struct FieldClosure {
    name: String,
    optional: bool,
    receiver: Span,
    body: Span,
    depth: Rc<Cell<usize>>,
    budget: crate::engine::RenderBudget,
    expansion: usize,
    value_bytes: usize,
}

impl std::fmt::Debug for FieldClosure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("closure")
    }
}

impl<'a> Object<'a> for FieldClosure {
    fn type_name(&self) -> &'static str {
        "closure"
    }

    fn is_callable(&self) -> bool {
        true
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        Some((|| {
            let item = args
                .first()
                .ok_or_else(|| fault("too few arguments for closure"))?;
            let depth = self.depth.get();
            let limit = |span| LimitDiagnostic::ExpressionDepth.error(span);
            if depth >= 47 {
                return Err(limit(if depth == 47 {
                    self.receiver
                } else {
                    self.body
                }));
            }
            check_value(item, self.expansion, self.value_bytes)
                .map_err(|error| at(error, self.receiver))?;
            self.budget
                .charge_work(2)
                .map_err(|error| at(error, self.body))?;
            self.depth.set(depth + 1);
            let result = Eval::read_field(item, &self.name, self.optional, &self.budget);
            self.depth.set(depth);
            let value = result.map_err(|error| at(error, self.body))?;
            check_value(&value, self.expansion, self.value_bytes)
                .map_err(|error| at(error, self.body))?;
            Ok(value)
        })())
    }
}

struct Closure<'a> {
    captured: Eval<'a, 'static>,
    params: Vec<Pattern>,
    body: Expr,
}

impl std::fmt::Debug for Closure<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("closure")
    }
}

impl<'a> Object<'a> for Closure<'a> {
    fn type_name(&self) -> &'static str {
        "closure"
    }
    fn is_callable(&self) -> bool {
        true
    }
    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        self.call_in(args, None)
    }
    fn call_in(
        &self,
        args: &[Value<'a>],
        host: Option<&Rc<dyn crate::closures::ClosureHost<'a> + '_>>,
    ) -> Option<Result<Value<'a>>> {
        Some((|| {
            if args.len() < self.params.len() {
                return Err(fault("too few arguments for closure"));
            }
            self.captured.charge_snapshot()?;
            let mut env = self.captured.with_host(host.cloned());
            for (pattern, value) in self.params.iter().zip(args) {
                env.bind_pattern(pattern, value, false)?;
            }
            env.eval(&self.body)
        })())
    }
}

struct Callback<'a, 'h> {
    object: Rc<dyn Object<'a> + 'a>,
    host: Option<crate::closures::SharedHost<'a, 'h>>,
}

impl<'a, 'h> Callable<'a> for Callback<'a, 'h> {
    fn call(&mut self, args: &[Value<'a>]) -> Result<Value<'a>> {
        self.object
            .call_in(args, self.host.as_ref())
            .unwrap_or_else(|| Err(fault("value is not callable")))
    }
}

struct Operands<'a, 'h>(Vec<Value<'a>>, Option<crate::closures::SharedHost<'a, 'h>>);

impl<'a, 'h> Operands<'a, 'h> {
    fn closures(&self) -> Vec<Option<Callback<'a, 'h>>> {
        self.0
            .iter()
            .map(|value| match value {
                Value::Object(object) if object.is_callable() => Some(Callback {
                    object: object.clone(),
                    host: self.1.clone(),
                }),
                _ => None,
            })
            .collect()
    }
    fn borrow<'c>(
        &self,
        callbacks: &'c mut [Option<Callback<'a, 'h>>],
        limits: library::CallLimits<'_>,
    ) -> Result<Vec<Arg<'a, 'c>>> {
        self.0
            .iter()
            .zip(callbacks)
            .map(|(value, callback)| match callback {
                Some(callback) => Ok(Arg::Closure(callback)),
                None => {
                    limits.charge_copy(value)?;
                    Ok(Arg::Value(value.clone()))
                }
            })
            .collect()
    }
}
