use super::expressions::{integer, narrow, present, string};
use super::signatures::flag_names;
use super::types::{Environment, Place, Ty, shape_fields, union};
use super::{ClassComponentCheck, ComponentDefinition, Frame, Memo, Run};
use crate::ast::*;
use crate::shape::{Direction, Presence, TypeDesc};
use crate::span::Span;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Prop {
    ty: Ty,
    required: bool,
    typed: bool,
    spelling: Option<String>,
    aliases: Vec<String>,
}

struct Input {
    ty: Ty,
    span: Span,
    literal: Option<String>,
}

#[derive(Default)]
struct Slots {
    named: BTreeMap<String, (Span, bool)>,
    dynamic: bool,
}

impl Run<'_, '_> {
    pub(super) fn template(&mut self, template: &Template, env: &mut Environment) {
        self.active.push(template.span);
        self.visited.insert(template.span.file.0);
        self.nodes(&template.nodes, env);
        self.active.pop();
    }

    fn dependent(&mut self, template: &Template, mut env: Environment, call: Span) {
        if self.active.contains(&template.span) {
            self.unchecked(
                "recursive-template",
                call,
                "recursive template edge is checked at runtime",
            );
            return;
        }
        let scope = env.for_include();
        let key = (template.span.file.0, template.span.start, template.span.end);
        let cached = self
            .memo
            .get(&key)
            .and_then(|entries| entries.iter().find(|memo| memo.scope == scope));
        let result = if let Some(memo) = cached {
            memo.frame.clone()
        } else {
            self.frames.push(Frame::default());
            self.template(template, &mut env);
            let frame = self.frames.pop().unwrap_or_default();
            self.memo.entry(key).or_default().push(Memo {
                scope,
                frame: frame.clone(),
            });
            frame
        };
        for index in &result.diagnostics {
            let callers = &mut self.report.diagnostics[*index].callers;
            if !callers.contains(&call) {
                callers.push(call);
            }
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.diagnostics.extend(result.diagnostics);
            frame.reads.extend(result.reads);
        }
    }

    fn in_script_attribute(&mut self, span: Span) -> bool {
        // A template can be revisited with a different scope, or entered out of
        // source order (through a region or component). Index each source once.
        let ranges = self
            .script_attributes
            .entry(span.file.0)
            .or_insert_with(|| {
                self.config
                    .sources
                    .source(span.file)
                    .map_or_else(Vec::new, script_attribute_ranges)
            });
        let offset = span.start as usize;
        let at = ranges.partition_point(|&(_, end)| end < offset);
        ranges.get(at).is_some_and(|&(start, _)| start <= offset)
    }

    fn nodes(&mut self, nodes: &[Node], env: &mut Environment) {
        for node in nodes {
            let span = node.span;
            match &node.kind {
                NodeKind::Text(_) => {}
                NodeKind::Comment => {
                    let source = self
                        .config
                        .sources
                        .source(span.file)
                        .and_then(|src| span.slice(src))
                        .unwrap_or_default();
                    for (offset, marker) in source.match_indices("RUST-BLADE-TODO") {
                        let start = span.start + offset as u32;
                        let at = Span::new(span.file, start, start + marker.len() as u32);
                        self.error("migration-todo", at, "unresolved RUST-BLADE-TODO marker");
                    }
                }
                NodeKind::Echo(kind, expr) => {
                    self.echo(*kind, expr, env);
                    if *kind != EchoKind::Raw && self.in_script_attribute(span) {
                        self.warn(
                            "script-attribute-echo",
                            expr.span,
                            "escaped HTML is not JavaScript encoding; use `js()`",
                        );
                    }
                }
                NodeKind::Code(stmts) => self.statements(stmts, env),
                NodeKind::Inline {
                    kind: InlineKind::Custom(name),
                    raw_args,
                    args,
                } => {
                    let resolver = self.config.resolver;
                    if let Some(expansion) = resolver.directive(name, *raw_args) {
                        self.dependent(expansion, env.for_include(), span);
                    } else if let Some(signature) = resolver.function_directive_signature(name) {
                        self.check_signature(name, signature, args, span, env);
                    } else if resolver.has_function_directive(name) {
                        self.untyped_call("directive", name, args, span, env);
                    } else if let Some(view) = resolver.include_alias(name) {
                        self.arity(name, args.len(), 0, Some(1), span);
                        let mut caller = env.for_include();
                        self.include_data(args.first(), env, &mut caller);
                        if !self.check_include(view, caller, span) {
                            self.error(
                                "missing-include",
                                span,
                                format!("cannot resolve template `{view}`"),
                            );
                        }
                    } else {
                        self.directive_helper(name, args, span, env);
                    }
                }
                NodeKind::Inline { kind, args, .. } => self.inline(kind, args, span, env),
                NodeKind::Conditional(branches) => {
                    let mut remaining = env.clone();
                    let mut exits = Vec::new();
                    for branch in branches {
                        let mut local = remaining.clone();
                        if let Some(test) = &branch.test {
                            self.directive_condition(test, branch.span, &mut local);
                            remaining.join(&local);
                            condition_facts(test, false, &mut remaining);
                            condition_facts(test, true, &mut local);
                            match test.kind {
                                ConditionKind::Error => local.bind(
                                    crate::implicit::ERROR_MESSAGE.into(),
                                    Ty::String,
                                    false,
                                ),
                                ConditionKind::Session | ConditionKind::Context => local.bind(
                                    crate::implicit::CONTEXT_VALUE.into(),
                                    Ty::Any,
                                    false,
                                ),
                                _ => {}
                            }
                        }
                        self.nodes(&branch.body, &mut local);
                        exits.push(local);
                    }
                    for exit in exits {
                        env.join(&exit);
                    }
                }
                NodeKind::Loop {
                    pattern,
                    iterable,
                    body,
                    empty,
                    ..
                } => {
                    let ty = self.expr(iterable, env);
                    let (key, value) = self.iterable(&ty, iterable.span);
                    let ty = if matches!(pattern.kind, PatternKind::Tuple(_)) {
                        Ty::Tuple(vec![key, value])
                    } else {
                        value
                    };
                    let mut local = env.clone();
                    local.loop_depth += 1;
                    local.jump_scopes += 1;
                    local.bind(
                        crate::implicit::LOOP.into(),
                        Ty::Loop(local.loop_depth),
                        false,
                    );
                    self.pattern(pattern, &ty, false, &mut local);
                    let mut next = local.clone();
                    self.nodes(body, &mut local);
                    if next.forget_loop_mutations(env, &local) {
                        self.nodes(body, &mut next);
                    }
                    let mut fallback = env.clone();
                    if let Some(empty) = empty {
                        self.nodes(empty, &mut fallback);
                    }
                    env.join(&local);
                    env.join(&fallback);
                }
                NodeKind::While { test, body } => {
                    self.condition(test, env);
                    let mut local = env.clone();
                    local.jump_scopes += 1;
                    narrow(test, true, &mut local);
                    self.nodes(body, &mut local);
                    let mut next = env.clone();
                    if next.forget_loop_mutations(env, &local) {
                        self.condition(test, &mut next);
                        narrow(test, true, &mut next);
                        next.jump_scopes += 1;
                        self.nodes(body, &mut next);
                    }
                    env.join(&local);
                }
                NodeKind::Switch { value, arms } => {
                    let ty = self.expr(value, env);
                    let mut previous = env.clone();
                    for (index, arm) in arms.iter().enumerate() {
                        let mut local = env.clone();
                        local.join(&previous);
                        local.jump_scopes += 1;
                        if let Some(test) = &arm.test {
                            let actual = self.expr(test, &mut local);
                            if !self.comparable(&actual, &ty) {
                                self.require(&actual, &ty, test.span, "switch-type");
                            }
                        }
                        if index + 1 < arms.len() && !arm.body.iter().any(unconditional_break)
                            && arm.body.iter().any(|node| !matches!(&node.kind, NodeKind::Comment) && !matches!(&node.kind, NodeKind::Text(text) if text.trim().is_empty()))
                        {
                            self.warn("switch-fallthrough", arm.span, "switch case falls through without an unconditional `@break`");
                        }
                        self.nodes(&arm.body, &mut local);
                        previous = local;
                    }
                    env.join(&previous);
                }
                NodeKind::Block {
                    kind: kind @ (BlockKind::Component | BlockKind::ComponentFirst),
                    args,
                    body,
                } => {
                    self.legacy_component(kind, args, body, span, env);
                }
                NodeKind::Region(region) => match self.config.resolver.closure_parser(&region.kind)
                {
                    Some(parser) => self.template_closure(region, parser, env),
                    None => self.region(region),
                },
                NodeKind::Block { kind, args, body } => {
                    if let BlockKind::Custom(name) = kind
                        && let Some(signature) =
                            self.config.resolver.function_directive_signature(name)
                    {
                        self.check_signature(name, signature, args, span, env);
                    } else {
                        for arg in args {
                            self.expr(arg, env);
                        }
                    }
                    let mut local = env.clone();
                    self.nodes(body, &mut local);
                    env.join(&local);
                }
                NodeKind::Section {
                    name,
                    content,
                    body,
                    ..
                } => {
                    let ty = self.expr(name, env);
                    self.require(&ty, &Ty::String, name.span, "section-name");
                    if let Some(content) = content {
                        self.expr(content, env);
                    }
                    let mut local = env.clone();
                    self.nodes(body, &mut local);
                    env.join(&local);
                }
                NodeKind::PushIf(branches) => {
                    let mut remaining = env.clone();
                    let mut exits = Vec::new();
                    for branch in branches {
                        let mut local = remaining.clone();
                        if let Some(test) = &branch.condition {
                            self.condition(test, &mut local);
                            remaining.join(&local);
                            narrow(test, false, &mut remaining);
                            narrow(test, true, &mut local);
                        }
                        self.expr(&branch.stack, &mut local);
                        self.nodes(&branch.body, &mut local);
                        exits.push(local);
                    }
                    for exit in exits {
                        env.join(&exit);
                    }
                }
                NodeKind::Props(decls) | NodeKind::Aware(decls) => {
                    for decl in decls {
                        if matches!(node.kind, NodeKind::Props(_))
                            && env.contract.contains(&decl.name)
                        {
                            continue;
                        }
                        let prop = self.declaration(decl, env);
                        env.bind(decl.name.clone(), prop.ty, false);
                    }
                }
                NodeKind::Inject(decl) => {
                    if let Some(name) = &decl.ty {
                        if !self.config.methods.keys().any(|(id, _)| id == name) {
                            self.unchecked(
                                "injected-service",
                                span,
                                format!("no registered signatures for injected service `{name}`"),
                            );
                        }
                        env.bind(decl.name.clone(), Ty::Service(name.clone()), false);
                    } else {
                        self.error("inject-type", span, "injected service needs a type");
                    }
                }
                NodeKind::Use(tree) => crate::eval::imports::register(tree, "", &mut env.aliases),
                NodeKind::Component(component) => self.component(component, span, env),
                NodeKind::Slot(slot) => {
                    self.attributes(&slot.attributes, env);
                    let mut local = env.clone();
                    self.nodes(&slot.body, &mut local);
                    env.join(&local);
                }
            }
        }
    }

    fn region(&mut self, region: &RegionNode) {
        if !region.args.is_empty() {
            self.unchecked(
                "region-opener",
                region.opener,
                "the package decides whether opener arguments run in the caller, body, or both",
            );
        }
        let mut body = self.isolated_root(true);
        if let Some(scope) = self.config.resolver.region_scope(&region.kind) {
            for (name, ty) in scope {
                body.bind(
                    name.clone(),
                    scope.binding_type(name, ty, Direction::Serialize),
                    false,
                );
            }
        } else {
            body.untyped = true;
            self.unchecked(
                "region-scope",
                region.opener,
                "region uses package-supplied scope",
            );
        }
        self.nodes(&region.body, &mut body);
    }

    /// Checks the block of a closure directive: the body once, in the caller's scope with
    /// the parameters bound, and the target after it as a value that only a call prints.
    fn template_closure(
        &mut self,
        region: &RegionNode,
        parser: &crate::closures::ClosureParser,
        env: &mut Environment,
    ) {
        let Some(source) = self.config.sources.source(region.opener.file) else {
            return;
        };
        let Some(opener) = region.opener.slice(source) else {
            return;
        };
        let Some((args_offset, arguments)) = opener_arguments(opener) else {
            self.error(
                "closure-opener",
                region.opener,
                format!("`@{}` needs its target in parentheses", region.kind),
            );
            return;
        };
        let trimmed = arguments.trim();
        // Offsets in the header count bytes from the trimmed text, as the engine's do.
        let leading = arguments.len() - arguments.trim_start().len();
        let base = region
            .opener
            .start
            .saturating_add((args_offset + leading) as u32);
        let header = match parser.parse(trimmed) {
            Ok(header) => header,
            Err(error) => {
                let at = base.saturating_add(error.offset as u32);
                self.error(
                    "closure-opener",
                    Span::new(region.opener.file, at, at.saturating_add(1)),
                    error.message,
                );
                return;
            }
        };
        let mut body = env.clone();
        body.jump_scopes = 0;
        body.code_loops = 0;
        body.view_closures.clear();
        for parameter in &header.parameters {
            let ty = match &parameter.default {
                Some(range) => {
                    if range.start > range.end
                        || range.end > trimmed.len()
                        || !trimmed.is_char_boundary(range.start)
                        || !trimmed.is_char_boundary(range.end)
                    {
                        self.error(
                            "closure-default",
                            region.opener,
                            "closure default range is outside the opener",
                        );
                        Ty::Error
                    } else {
                        self.closure_default(
                            source,
                            Span::new(
                                region.opener.file,
                                base.saturating_add(range.start as u32),
                                base.saturating_add(range.end as u32),
                            ),
                            env,
                        )
                    }
                }
                None => Ty::Any,
            };
            body.bind(parameter.name.clone(), ty, false);
        }
        if let Err(error) = crate::compile::reject_view_state(&region.body)
            && let Some(span) = error.span
        {
            self.error("closure-view-state", span, error.message);
        }
        self.nodes(&region.body, &mut body);
        let required = header
            .parameters
            .iter()
            .rposition(|parameter| parameter.default.is_none())
            .map_or(0, |index| index + 1);
        env.bind_view_closure(header.target.clone(), required);
    }

    /// Checks a parameter's default in the caller's scope. The parameter has the type of a
    /// literal default and is unknown otherwise, as template values are dynamic.
    fn closure_default(&mut self, source: &str, span: Span, env: &mut Environment) -> Ty {
        let expr = match crate::syntax::parse_expression(source, span) {
            Ok(expr) => expr,
            Err(error) => {
                self.error("closure-default", error.span.unwrap_or(span), error.message);
                return Ty::Error;
            }
        };
        self.expr(&expr, env);
        match &expr.kind {
            ExprKind::Literal(literal) => Ty::literal(literal),
            ExprKind::List(_) => Ty::list(Ty::Any),
            ExprKind::Map(_) => Ty::map(Ty::Any, Ty::Any),
            _ => Ty::Any,
        }
    }

    fn echo(&mut self, kind: EchoKind, expr: &Expr, env: &mut Environment) {
        let ty = self.expr(expr, env);
        let resolved = self.resolve(&ty);
        if kind == EchoKind::Raw {
            if !trusted(&resolved) {
                self.error(
                    "untrusted-html",
                    expr.span,
                    format!(
                        "raw echo requires trusted HTML, found {}",
                        self.type_name(&ty)
                    ),
                );
            }
        } else {
            if resolved == Ty::Bool {
                self.warn(
                    "echo-bool",
                    expr.span,
                    "echo prints a Bool; use `@bool` when intentional",
                );
            }
            self.require_printable(&ty, expr.span);
        }
    }

    fn directive_condition(&mut self, test: &Condition, span: Span, env: &mut Environment) {
        let args = &test.args;
        match &test.kind {
            ConditionKind::If | ConditionKind::Unless => {
                self.arity("condition", args.len(), 1, Some(1), span);
                for arg in args {
                    self.condition(arg, env);
                }
            }
            ConditionKind::Isset => {
                self.arity("@isset", args.len(), 1, None, span);
                for arg in args {
                    self.guarded(arg, env);
                }
            }
            ConditionKind::Auth | ConditionKind::Guest => {
                if let Some(signature) = self.config.helpers.get("@auth") {
                    let result = self.check_signature("@auth", signature, args, span, env);
                    self.require(&result, &Ty::Bool, span, "condition-type");
                } else if self.config.resolver.has_helper("@auth") {
                    self.untyped_call("authentication helper", "@auth", args, span, env);
                } else {
                    self.arity("authentication directive", args.len(), 0, Some(1), span);
                    for arg in args {
                        let actual = self.expr(arg, env);
                        self.require(&actual, &Ty::String, arg.span, "argument-type");
                    }
                }
            }
            ConditionKind::Can | ConditionKind::Cannot | ConditionKind::CanAny => {
                let name = match test.kind {
                    ConditionKind::Can => "@can",
                    ConditionKind::Cannot => "@cannot",
                    _ => "@canany",
                };
                self.arity(name, args.len(), 1, Some(2), span);
                for (index, arg) in args.iter().enumerate() {
                    let actual = self.expr(arg, env);
                    if index == 0 {
                        let expected = if test.kind == ConditionKind::CanAny {
                            Ty::list(Ty::String)
                        } else {
                            Ty::String
                        };
                        self.require(&actual, &expected, arg.span, "ability-name");
                        let empty =
                            |expr: &Expr| string(expr).is_some_and(|name| name.trim().is_empty());
                        if empty(arg)
                            || matches!(&arg.kind, ExprKind::List(list) if list.is_empty() || list.iter().any(empty))
                        {
                            self.error("ability-name", arg.span, "ability names must be nonempty");
                        }
                    }
                }
            }
            ConditionKind::Custom { name, .. } => {
                if let Some(sig) = self.config.conditions.get(name) {
                    let result = self.check_signature(name, sig, args, span, env);
                    self.require(&result, &Ty::Bool, span, "condition-type");
                } else {
                    for arg in args {
                        self.expr(arg, env);
                    }
                    self.unchecked(
                        "custom-condition",
                        span,
                        format!("condition `{name}` has no registered signature"),
                    );
                }
            }
            _ => {
                for arg in args {
                    self.expr(arg, env);
                }
            }
        }
    }

    fn inline(&mut self, kind: &InlineKind, args: &[Expr], span: Span, env: &mut Environment) {
        match kind {
            InlineKind::Include
            | InlineKind::IncludeIf
            | InlineKind::IncludeWhen
            | InlineKind::IncludeUnless
            | InlineKind::IncludeFirst
            | InlineKind::IncludeIsolated
            | InlineKind::Each
            | InlineKind::Extends
            | InlineKind::ExtendsFirst => self.include(kind, args, span, env),
            InlineKind::Checked
            | InlineKind::Selected
            | InlineKind::Disabled
            | InlineKind::Readonly
            | InlineKind::Required
            | InlineKind::Bool => {
                self.arity("boolean directive", args.len(), 1, Some(1), span);
                for arg in args {
                    self.condition(arg, env);
                }
            }
            InlineKind::Class | InlineKind::Style => {
                for arg in args {
                    self.class_or_style(arg, *kind == InlineKind::Class, env);
                }
            }
            InlineKind::Unset => {
                for arg in args {
                    if let ExprKind::Path(path) = &arg.kind
                        && let [name] = path.as_slice()
                    {
                        self.name(path, arg.span, env, false);
                        env.unset(name);
                    } else {
                        self.expr(arg, env);
                        self.error("unset-target", arg.span, "`@unset` requires a binding name");
                    }
                }
            }
            InlineKind::Break | InlineKind::Continue => {
                let available = env.jump_scopes;
                if available == 0 {
                    self.error(
                        "loop-control",
                        span,
                        "directive requires an enclosing loop or switch",
                    );
                }
                for arg in args {
                    let ty = self.expr(arg, env);
                    if !self.fits(&ty, &Ty::Union(vec![Ty::Int, Ty::Bool])) {
                        self.error(
                            "loop-control-depth",
                            arg.span,
                            format!(
                                "expected a Bool condition or Int depth, found {}",
                                self.type_name(&ty)
                            ),
                        );
                    } else if let Some(depth) = integer(arg) {
                        if depth <= 0 {
                            self.error(
                                "loop-control-depth",
                                arg.span,
                                "loop control depth must be positive",
                            );
                        } else if available > 0
                            && usize::try_from(depth).map_or(true, |depth| depth > available)
                        {
                            self.error(
                                "loop-control-depth",
                                arg.span,
                                format!(
                                    "depth {depth} exceeds {available} enclosing loops or switches"
                                ),
                            );
                        }
                    } else if !self.fits(&ty, &Ty::Bool) {
                        self.unchecked(
                            "loop-control-depth",
                            arg.span,
                            "computed depth must be positive and within the enclosing loops or switches",
                        );
                    }
                }
            }
            InlineKind::Dump | InlineKind::Dd => {
                let message = "debug directive remains in the template";
                if self.config.resolver.debug_directives() {
                    for arg in args {
                        self.expr(arg, env);
                    }
                    self.warn("debug-directive", span, message);
                } else {
                    self.error("debug-directive", span, message);
                }
            }
            InlineKind::Vite => self.directive_helper(
                self.config.resolver.vite_directive_helper(),
                args,
                span,
                env,
            ),
            InlineKind::ViteReactRefresh => {
                self.directive_helper("vite_react_refresh", args, span, env)
            }
            InlineKind::Fonts => self.directive_helper("fonts", args, span, env),
            InlineKind::Lang | InlineKind::Choice => self.directive_helper(
                if *kind == InlineKind::Lang {
                    "__"
                } else {
                    "trans_choice"
                },
                args,
                span,
                env,
            ),
            InlineKind::Json | InlineKind::Js => {
                let flags = flag_names();
                for (index, arg) in args.iter().enumerate() {
                    if index == 1
                        && let ExprKind::List(list) = &arg.kind
                    {
                        for value in list {
                            if !matches!(&value.kind, ExprKind::Path(path) if path.len() == 1 && flags.contains(path[0].as_str()))
                            {
                                self.expr(value, env);
                            }
                        }
                    } else {
                        self.expr(arg, env);
                    }
                }
            }
            _ => {
                for arg in args {
                    self.expr(arg, env);
                }
            }
        }
    }

    pub(super) fn class_or_style(&mut self, arg: &Expr, class: bool, env: &mut Environment) {
        use crate::attributes::is_numeric_css_key;
        match &arg.kind {
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    let positional = match key {
                        MapKey::Static(key) => Some(is_numeric_css_key(key)),
                        MapKey::Computed(key) => {
                            let ty = self.expr(key, env);
                            self.require(
                                &ty,
                                &Ty::Union(vec![Ty::String, Ty::Int]),
                                key.span,
                                "css-map-key",
                            );
                            if self.resolve(&ty) == Ty::Int {
                                Some(true)
                            } else {
                                string(key).map(is_numeric_css_key)
                            }
                        }
                    };
                    match positional {
                        Some(true) => self.css_text(value, class, env),
                        Some(false) => self.condition(value, env),
                        None => {
                            self.expr(value, env);
                            self.unchecked(
                                "css-map-key",
                                value.span,
                                "CSS entry is positional only if the computed key is numeric",
                            );
                        }
                    }
                }
            }
            ExprKind::List(values) => {
                for value in values {
                    self.css_text(value, class, env);
                }
            }
            _ => {
                self.expr(arg, env);
            }
        }
    }

    fn css_text(&mut self, value: &Expr, class: bool, env: &mut Environment) {
        let actual = self.expr(value, env);
        let ty = self.resolve(&actual);
        let array = matches!(
            ty,
            Ty::List(..) | Ty::ListLiteral(_) | Ty::Tuple(_) | Ty::Map(..) | Ty::Record(_)
        );
        if !(super::signatures::printable(&ty) || class && array) {
            self.error(
                "css-text",
                value.span,
                format!("{} cannot be printed as a CSS value", ty.label()),
            );
        }
    }

    fn isolated_root(&self, region: bool) -> Environment {
        if !region {
            return self.root();
        }
        let mut scope = Environment::default();
        scope.region_isolation = true;
        scope.bind(crate::implicit::ERRORS.into(), Ty::Errors, false);
        let user = self
            .config
            .shared
            .bindings
            .get("user")
            .map_or(Ty::Any, |ty| Ty::shape(ty.clone(), Direction::Serialize));
        scope.bind(
            crate::implicit::USER.into(),
            Ty::Absent(Box::new(user)),
            false,
        );
        scope
    }

    fn include(&mut self, kind: &InlineKind, args: &[Expr], span: Span, env: &mut Environment) {
        use InlineKind::*;
        let conditional = matches!(kind, IncludeWhen | IncludeUnless);
        if conditional && let Some(test) = args.first() {
            self.condition(test, env);
        }
        let mut caller = env.for_include();
        if conditional && let Some(test) = args.first() {
            narrow(test, kind == &IncludeWhen, &mut caller);
        }
        let Some(view) = args.get(usize::from(conditional)) else {
            self.error("include-arguments", span, "missing template name");
            return;
        };
        self.expr(view, env);
        if kind == &Each {
            self.each(view, args, span, env);
            return;
        }
        if kind == &IncludeIsolated {
            caller = self.isolated_root(env.region_isolation);
        }
        self.include_data(args.get(1 + usize::from(conditional)), env, &mut caller);
        let first = matches!(kind, IncludeFirst | ExtendsFirst);
        let mut names = Vec::new();
        if first && let ExprKind::List(list) = &view.kind {
            for candidate in list {
                if let Some(name) = string(candidate) {
                    names.push(name);
                } else {
                    self.unchecked(
                        "dynamic-include",
                        candidate.span,
                        "template candidate is computed at runtime",
                    );
                    return;
                }
            }
        } else if let Some(name) = string(view) {
            names.push(name);
        } else {
            self.unchecked(
                "dynamic-include",
                view.span,
                "template name is computed at runtime",
            );
            return;
        }
        if !names
            .iter()
            .any(|name| self.check_include(name, caller.clone(), span))
            && kind != &IncludeIf
        {
            self.error(
                "missing-include",
                view.span,
                format!("cannot resolve template {}", names.join(", ")),
            );
        }
    }

    fn include_data(
        &mut self,
        data: Option<&Expr>,
        env: &mut Environment,
        caller: &mut Environment,
    ) {
        if let Some(arg) = data {
            let ty = self.expr(arg, env);
            for (name, ty) in self.data_fields(&ty, arg.span) {
                caller.bind(name, ty, false);
            }
        }
    }

    fn check_include(&mut self, name: &str, mut caller: Environment, span: Span) -> bool {
        let Some(template) = self.config.resolver.include(name) else {
            return false;
        };
        self.record_file_name(template.span.file.0, name);
        self.view_scopes(name, &mut caller);
        let caller = self.partial_scope(&template.nodes, caller, span);
        self.dependent(template, caller, span);
        true
    }

    fn each(&mut self, view: &Expr, args: &[Expr], span: Span, env: &mut Environment) {
        self.arity("@each", args.len(), 3, Some(4), span);
        let Some(iterable) = args.get(1) else {
            return;
        };
        let ty = self.expr(iterable, env);
        let (key, value) = self.iterable(&ty, iterable.span);
        let item = args.get(2).and_then(string);
        if let (Some(name), Some(item)) = (string(view), item) {
            let mut scope = self.isolated_root(env.region_isolation);
            scope.bind(item.into(), value, false);
            scope.bind("key".into(), key, false);
            let empty = matches!(self.resolve(&ty), Ty::ListLiteral(items) if items.is_empty());
            if !empty && !self.check_include(name, scope, span) {
                self.error(
                    "missing-include",
                    view.span,
                    format!("cannot resolve template `{name}`"),
                );
            }
        } else {
            if let Some(arg) = args.get(2) {
                self.expr(arg, env);
            }
            self.unchecked(
                "dynamic-include",
                view.span,
                "`@each` template or item binding is computed at runtime",
            );
        }
        if let Some(empty) = args.get(3) {
            if let Some(name) = string(empty) {
                if !name.starts_with("raw|")
                    && !self.check_include(name, self.isolated_root(env.region_isolation), span)
                {
                    self.error(
                        "missing-include",
                        empty.span,
                        format!("cannot resolve template `{name}`"),
                    );
                }
            } else {
                self.expr(empty, env);
                self.unchecked(
                    "dynamic-include",
                    empty.span,
                    "empty template name is computed at runtime",
                );
            }
        }
    }

    fn partial_scope(&mut self, nodes: &[Node], caller: Environment, span: Span) -> Environment {
        let mut props = declarations(nodes).peekable();
        if props.peek().is_none() {
            return caller;
        }
        let mut scope = if caller.region_isolation {
            self.isolated_root(true)
        } else {
            Environment::default()
        };
        scope.untyped = caller.untyped;
        scope.optional_slots = caller.optional_slots;
        scope.dynamic_slots = caller.dynamic_slots;
        scope.helpers.clone_from(&caller.helpers);
        scope.runtime_component_callables = caller.runtime_component_callables;
        for name in &caller.component_bindings {
            if let Some(binding) = caller.bindings.get(name) {
                scope.bind(name.clone(), binding.ty.clone(), binding.mutable);
            }
        }
        scope.component_bindings = caller.component_bindings.clone();
        scope.bind(crate::implicit::ATTRIBUTES.into(), Ty::Attributes, false);
        for decl in props {
            let prop = self.declaration(decl, &mut scope);
            if let Some(binding) = caller.bindings.get(&decl.name) {
                let offered = if caller
                    .narrowed
                    .iter()
                    .any(|p| p.name == decl.name && p.is_root())
                {
                    self.present_type(binding.ty.clone())
                } else {
                    binding.ty.clone()
                };
                self.require(&offered, &prop.ty, span, "include-prop-type");
            } else if prop.required && !caller.untyped {
                self.error(
                    "include-missing-prop",
                    span,
                    format!("include needs `{}`", decl.name),
                );
            }
            scope.contract.insert(decl.name.clone());
            if let Some(binding) = caller.bindings.get(&decl.name)
                && binding.model
            {
                scope.bind_model(&decl.name, prop.ty);
            } else {
                scope.bind(decl.name.clone(), prop.ty, false);
            }
        }
        scope
    }

    fn data_fields(&mut self, ty: &Ty, span: Span) -> BTreeMap<String, Ty> {
        if let Some(fields) = self.members(ty) {
            return fields;
        }
        if matches!(self.resolve(ty), Ty::Map(..) | Ty::Any) {
            self.unchecked(
                "dynamic-template-data",
                span,
                "data keys are known only at runtime",
            );
        } else if !ty.unknown() {
            self.error(
                "template-data-type",
                span,
                "template data must be a named map",
            );
        }
        BTreeMap::new()
    }

    fn declaration(&mut self, decl: &FieldDecl, env: &mut Environment) -> Prop {
        let default = decl.default.as_ref().map(|value| self.expr(value, env));
        let ty = if let Some(spelling) = &decl.ty {
            if let Some(ty) = self.annotation(spelling) {
                if let Some(default) = &default {
                    let at = decl.default.as_ref().map_or(decl.span, |value| value.span);
                    self.require(default, &ty, at, "prop-default-type");
                }
                ty
            } else {
                self.error(
                    "unknown-type",
                    decl.span,
                    format!("unknown type `{spelling}`"),
                );
                Ty::Error
            }
        } else {
            default.unwrap_or_else(|| {
                self.unchecked(
                    "untyped-prop",
                    decl.span,
                    format!("prop `{}` has no declared type or default", decl.name),
                );
                Ty::Any
            })
        };
        Prop {
            ty,
            required: decl.default.is_none(),
            typed: decl.ty.is_some(),
            spelling: decl.ty.clone(),
            aliases: Vec::new(),
        }
    }

    fn component(&mut self, component: &Component, span: Span, env: &mut Environment) {
        let (mut inputs, spread) = self.attributes(&component.attributes, env);
        let mut slots = Slots::default();
        let mut local = env.clone();
        self.slot_names(&component.body, &mut slots, true);
        self.nodes(&component.body, &mut local);
        env.join(&local);
        let resolver = self.config.resolver;
        let name = if component.name == "dynamic-component" {
            let input = inputs.remove("component");
            if let Some(input) = &input {
                self.require(&input.ty, &Ty::String, input.span, "component-name-type");
            } else if !spread {
                self.error(
                    "missing-component-name",
                    span,
                    "dynamic component requires a component name",
                );
                return;
            }
            let name = input.and_then(|input| input.literal).or_else(|| {
                component
                    .attributes
                    .iter()
                    .find_map(|attr| match &attr.kind {
                        ComponentAttrKind::Bound { name, value } if name == "component" => {
                            string(value).map(str::to_owned)
                        }
                        _ => None,
                    })
            });
            let Some(name) = name else {
                self.unchecked(
                    "dynamic-component",
                    span,
                    "component name is computed at runtime",
                );
                return;
            };
            name
        } else {
            component.name.clone()
        };
        if resolver.has_runtime_component(&name) {
            self.unchecked(
                "runtime-component",
                span,
                format!("props and slots for `<x-{name}>` are checked by its runtime handler"),
            );
            return;
        }
        let class = resolver.class_component(&name);
        if let Some(definition) = resolver.component(&name) {
            self.component_contract(
                &name,
                definition,
                &inputs,
                &slots,
                spread,
                (span, env.region_isolation),
            );
            if let Some(class) = class {
                self.check_class_view(class, &slots, Some(span), env.region_isolation);
            }
        } else {
            self.error(
                "missing-component",
                span,
                format!("cannot resolve component `{name}`"),
            );
        }
    }

    fn legacy_component(
        &mut self,
        kind: &BlockKind,
        args: &[Expr],
        body: &[Node],
        span: Span,
        env: &mut Environment,
    ) {
        let mut local = env.clone();
        self.nodes(body, &mut local);
        env.join(&local);
        let Some(view) = args.first() else {
            self.error(
                "component-arguments",
                span,
                "component needs a template name",
            );
            return;
        };
        self.expr(view, env);
        let mut inputs = BTreeMap::new();
        if let Some(data) = args.get(1) {
            let ty = self.expr(data, env);
            for (name, ty) in self.data_fields(&ty, data.span) {
                inputs.insert(
                    normalize(&name),
                    Input {
                        ty,
                        span: data.span,
                        literal: None,
                    },
                );
            }
        }
        let mut slots = Slots::default();
        self.slot_names(body, &mut slots, true);
        let mut candidates = Vec::new();
        if let Some(name) = string(view) {
            candidates.push(name);
        } else if kind == &BlockKind::ComponentFirst
            && let ExprKind::List(items) = &view.kind
        {
            candidates.extend(items.iter().filter_map(string));
        }
        if candidates.is_empty() {
            self.unchecked(
                "dynamic-component",
                view.span,
                "component name is computed at runtime",
            );
            return;
        }
        let resolver = self.config.resolver;
        for name in candidates {
            if let Some(definition) = resolver
                .include(name)
                .map(|template| {
                    self.record_file_name(template.span.file.0, name);
                    ComponentDefinition {
                        template: Some(template),
                        ..Default::default()
                    }
                })
                .or_else(|| {
                    resolver
                        .class_component(name)
                        .is_none()
                        .then(|| resolver.component(name))
                        .flatten()
                })
            {
                self.component_contract(
                    name,
                    definition,
                    &inputs,
                    &slots,
                    false,
                    (span, env.region_isolation),
                );
                return;
            }
        }
        self.error(
            "missing-component",
            view.span,
            "cannot resolve legacy component",
        );
    }

    pub(super) fn class_root(&mut self, tag: &str) {
        if let Some(class) = self.config.resolver.class_component(tag)
            && !self.checked_classes.contains(&class.tag)
        {
            self.check_class_view(class, &Slots::default(), None, false);
        }
    }

    fn check_class_view(
        &mut self,
        class: &ClassComponentCheck,
        supplied_slots: &Slots,
        caller: Option<Span>,
        region: bool,
    ) {
        let Some(view) = &class.view else {
            // The component contract already reports the runtime-selected output at the tag.
            return;
        };
        let resolver = self.config.resolver;
        let Some(template) = resolver.include(view) else {
            // The fallback name is only a guess for a manual registration, already
            // reported as runtime-selected at the tag.
            if let Some(at) = caller.filter(|_| !class.bindings_unknown) {
                if resolver.has_complete_view_sources(view) {
                    self.error(
                        "missing-class-view",
                        at,
                        format!(
                            "class component `<x-{}>` cannot resolve view `{view}`",
                            class.tag
                        ),
                    );
                } else {
                    self.unchecked(
                        "opaque-class-view",
                        at,
                        format!("view `{view}` is not in the checker source catalogue"),
                    );
                }
            }
            return;
        };
        self.record_file_name(template.span.file.0, view);
        self.checked_classes.insert(class.tag.clone());
        let mut scope = self.isolated_root(region);
        scope.untyped = class.extra_view_data || caller.is_none() || supplied_slots.dynamic;
        scope.runtime_component_callables = class.bindings_unknown;
        scope.optional_slots = true;
        for (name, ty) in &class.projected {
            scope.bind(name.clone(), Ty::from(ty.clone()), false);
            scope.component_bindings.insert(name.clone());
        }
        for &(name, arity) in class.methods {
            scope.bind(
                name.into(),
                Ty::Closure(vec![Ty::Any; arity], Box::new(Ty::Any)),
                false,
            );
            scope.component_bindings.insert(name.into());
        }
        for (name, (_, guaranteed)) in &supplied_slots.named {
            let ty = if *guaranteed {
                Ty::Slot
            } else {
                Ty::Slot.optional()
            };
            scope.bind(name.clone(), ty, false);
            scope.component_bindings.insert(name.clone());
        }
        for (name, ty) in [("slot", Ty::Slot), ("attributes", Ty::Attributes)] {
            scope.bind(name.into(), ty, false);
            scope.component_bindings.insert(name.into());
        }
        self.view_scopes(view, &mut scope);
        let at = caller.unwrap_or(template.span);
        let mut scope = self.partial_scope(&template.nodes, scope, at);
        if let Some(caller) = caller {
            self.dependent(template, scope, caller);
        } else {
            self.frames.push(Frame::default());
            self.template(template, &mut scope);
            self.frames.pop();
        }
    }

    fn component_contract(
        &mut self,
        name: &str,
        definition: ComponentDefinition<'_>,
        inputs: &BTreeMap<String, Input>,
        supplied_slots: &Slots,
        spread: bool,
        (span, region): (Span, bool),
    ) {
        let mut scope = self.isolated_root(region);
        scope.optional_slots = supplied_slots.dynamic;
        scope.dynamic_slots = supplied_slots.dynamic;
        scope.untyped = spread;
        scope.helpers = definition.helpers;
        scope.bind(crate::implicit::SLOT.into(), Ty::Slot, false);
        scope.bind(crate::implicit::ATTRIBUTES.into(), Ty::Attributes, false);
        let mut props = BTreeMap::new();
        let mut slots = definition
            .slots
            .into_iter()
            .map(|(name, required)| (normalize(&name), required))
            .collect::<BTreeMap<_, _>>();
        if let Some(desc) = definition.props.as_ref() {
            let mut required = BTreeMap::new();
            self.prop_presence(desc, &mut required, &mut BTreeSet::new());
            for (name, ty) in shape_fields(self.config.types, desc, Direction::Deserialize).bindings
            {
                let (presence, aliases) = required.remove(&name).unwrap_or_default();
                props.insert(
                    name,
                    Prop {
                        ty: Ty::shape(ty, Direction::Deserialize),
                        required: presence,
                        typed: true,
                        spelling: None,
                        aliases,
                    },
                );
            }
        }
        let mut explicit_slots = !slots.is_empty();
        if let Some(template) = definition.template {
            for decl in declarations(&template.nodes) {
                let prop = self.declaration(decl, &mut scope);
                if matches!(self.resolve(&prop.ty), Ty::Slot | Ty::Option(_))
                    && slot_type(&self.resolve(&prop.ty))
                {
                    explicit_slots = true;
                    slots.insert(decl.name.clone(), prop.required && prop.ty == Ty::Slot);
                } else {
                    props.insert(decl.name.clone(), prop);
                }
            }
            for (name, input) in inputs {
                if !matches!(name.as_str(), "attributes" | "slot") && !props.contains_key(name) {
                    scope.bind(name.clone(), input.ty.clone(), false);
                }
            }
            implicit_slots(&template.nodes, &mut slots, &props, &scope);
        }
        for (prop_name, prop) in &props {
            scope.contract.insert(prop_name.clone());
            let input = inputs.get(&normalize(prop_name)).or_else(|| {
                prop.aliases
                    .iter()
                    .find_map(|alias| inputs.get(&normalize(alias)))
            });
            let mut effective_type = prop.ty.clone();
            if let Some(input) = input {
                let ty = if !prop.typed {
                    input.ty.clone()
                } else if let Some(literal) = &input.literal {
                    self.literal_prop(literal, prop, input.span)
                } else {
                    input.ty.clone()
                };
                if !prop.typed {
                    effective_type = match self.resolve(&ty) {
                        Ty::Null if !prop.required => prop.ty.clone(),
                        Ty::Option(_) | Ty::Absent(_) if !prop.required => {
                            union(self.present_type(ty), prop.ty.clone())
                        }
                        _ => ty,
                    };
                } else if !self.fits(&ty, &prop.ty) {
                    self.error(
                        "component-prop-type",
                        input.span,
                        format!(
                            "`<x-{name}>` prop `{prop_name}` expects {}, found {}",
                            self.type_name(&prop.ty),
                            self.type_name(&ty)
                        ),
                    );
                }
            } else if prop.required {
                let message = format!("`<x-{name}>` needs the prop `{prop_name}`");
                if spread {
                    self.unchecked("spread-component-prop", span, message);
                } else {
                    self.error("missing-component-prop", span, message);
                }
            }
            if !prop.typed && input.is_none() && spread {
                effective_type = Ty::Any;
            }
            scope.bind(prop_name.clone(), effective_type, false);
        }
        let runtime_class = definition.props.is_some() && definition.template.is_none();
        if runtime_class
            && self
                .config
                .resolver
                .class_component(name)
                .is_none_or(|class| class.view.is_none() || class.bindings_unknown)
        {
            self.unchecked(
                "runtime-class-component",
                span,
                format!(
                    "slots and output for `<x-{name}>` depend on the class component at runtime"
                ),
            );
        }
        if !runtime_class {
            for (slot, &(at, _)) in &supplied_slots.named {
                if let std::collections::btree_map::Entry::Vacant(entry) = slots.entry(slot.clone())
                {
                    if explicit_slots {
                        self.error(
                            "unknown-component-slot",
                            at,
                            format!("`<x-{name}>` has no named slot `{slot}`"),
                        );
                    } else {
                        entry.insert(false);
                    }
                }
            }
        }
        let contract_names: BTreeSet<_> = props.keys().chain(slots.keys()).cloned().collect();
        for (slot, required) in slots {
            scope.contract.insert(slot.clone());
            let provided = supplied_slots.named.get(&slot);
            let supplied = provided.is_some_and(|(_, guaranteed)| *guaranteed);
            if required && !supplied {
                if provided.is_some() || supplied_slots.dynamic {
                    self.unchecked(
                        "conditional-component-slot",
                        span,
                        format!("`<x-{name}>` may omit required slot `{slot}` at runtime"),
                    );
                } else {
                    self.error(
                        "missing-component-slot",
                        span,
                        format!("`<x-{name}>` needs the slot `{slot}`"),
                    );
                }
            }
            scope.bind(
                slot.clone(),
                if supplied || required {
                    Ty::Slot
                } else {
                    Ty::Slot.optional()
                },
                false,
            );
            if !required && provided.is_none() && !supplied_slots.dynamic {
                scope.absent.insert(slot);
            }
        }
        for (field, ty) in &definition.computed {
            if contract_names.contains(field) || matches!(field.as_str(), "attributes" | "slot") {
                self.error(
                    "component-shadow",
                    span,
                    format!("computed field `{field}` shadows a prop or slot on `<x-{name}>`"),
                );
            }
            scope.bind(field.clone(), Ty::from(ty.clone()), false);
        }
        if let Some(template) = definition.template {
            self.dependent(template, scope, span);
        }
    }

    fn prop_presence(
        &self,
        shape: &TypeDesc,
        props: &mut BTreeMap<String, (bool, Vec<String>)>,
        seen: &mut BTreeSet<&'static str>,
    ) {
        match shape {
            TypeDesc::Ref(name) if seen.insert(name) => {
                if let Some(named) = self.config.types.get(name, Direction::Deserialize) {
                    self.prop_presence(&named.ty, props, seen);
                }
            }
            TypeDesc::Display { ty, .. } => self.prop_presence(ty, props, seen),
            TypeDesc::Struct(fields) => {
                for field in fields {
                    if field.flatten {
                        self.prop_presence(&field.ty, props, seen);
                    } else {
                        props.insert(
                            field.name.into(),
                            (
                                field.presence == Presence::Required,
                                field.aliases.iter().map(|alias| (*alias).into()).collect(),
                            ),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn literal_prop(&mut self, literal: &str, prop: &Prop, span: Span) -> Ty {
        let mut expected = self.resolve(&prop.ty);
        if let Ty::Option(inner) = expected {
            expected = self.resolve(&inner);
        }
        let valid = match expected {
            Ty::Bool => literal.parse::<bool>().is_ok(),
            Ty::Int => {
                let spelling = prop.spelling.as_deref().map(|text| {
                    text.trim()
                        .strip_prefix("Option<")
                        .and_then(|inner| inner.strip_suffix('>'))
                        .unwrap_or(text)
                        .trim()
                });
                let typed = match spelling {
                    Some("i8") => literal.parse::<i8>().is_ok(),
                    Some("i16") => literal.parse::<i16>().is_ok(),
                    Some("i32") => literal.parse::<i32>().is_ok(),
                    Some("u8") => literal.parse::<u8>().is_ok(),
                    Some("u16") => literal.parse::<u16>().is_ok(),
                    Some("u32") => literal.parse::<u32>().is_ok(),
                    Some("u64" | "usize" | "u128") => literal.parse::<u64>().is_ok(),
                    _ => true,
                };
                typed && literal.parse::<i64>().is_ok()
            }
            Ty::Float => literal.parse::<f64>().is_ok_and(f64::is_finite),
            _ => return Ty::String,
        };
        if valid {
            expected
        } else {
            self.error("literal-prop-type", span, format!("literal `{literal}` cannot be parsed as {}; use a bound attribute for an expression", expected.label()));
            Ty::Error
        }
    }

    fn attributes(
        &mut self,
        attributes: &[ComponentAttr],
        env: &mut Environment,
    ) -> (BTreeMap<String, Input>, bool) {
        let mut inputs = BTreeMap::new();
        let mut spread = false;
        for attr in attributes {
            let span = attr.span;
            let (name, ty, literal) = match &attr.kind {
                ComponentAttrKind::Literal { name, parts } => {
                    self.attribute_parts(name, parts, env);
                    let literal = literal_parts(parts);
                    (name, Ty::String, literal)
                }
                ComponentAttrKind::Escaped { name, parts } => {
                    if let Some(parts) = parts {
                        self.attribute_parts(name, parts, env);
                    }
                    continue;
                }
                ComponentAttrKind::Bound { name, value } => (name, self.expr(value, env), None),
                ComponentAttrKind::Shorthand(name) => {
                    let ty = self.expr(
                        &Expr {
                            span,
                            kind: ExprKind::Path(vec![name.clone()]),
                        },
                        env,
                    );
                    (name, ty, None)
                }
                ComponentAttrKind::Bare(name) => (name, Ty::Bool, None),
                ComponentAttrKind::Spread(value) => {
                    let ty = self.expr(value, env);
                    if let Some(fields) = self.members(&ty) {
                        for (name, ty) in fields {
                            inputs.insert(
                                normalize(&name),
                                Input {
                                    ty,
                                    span,
                                    literal: None,
                                },
                            );
                        }
                    } else {
                        spread = true;
                    }
                    continue;
                }
                ComponentAttrKind::Class(expr) | ComponentAttrKind::Style(expr) => {
                    self.class_or_style(
                        expr,
                        matches!(attr.kind, ComponentAttrKind::Class(_)),
                        env,
                    );
                    continue;
                }
            };
            inputs.insert(normalize(name), Input { ty, span, literal });
        }
        (inputs, spread)
    }

    fn attribute_parts(&mut self, name: &str, parts: &[AttributePart], env: &mut Environment) {
        for part in parts {
            if let AttributePart::Echo(kind, expr) = part {
                self.echo(*kind, expr, env);
                if *kind != EchoKind::Raw && script_attribute(name) {
                    self.warn(
                        "script-attribute-echo",
                        expr.span,
                        "escaped HTML is not JavaScript encoding; use `js()`",
                    );
                }
            }
        }
    }

    fn slot_names(&mut self, nodes: &[Node], slots: &mut Slots, guaranteed: bool) {
        for node in nodes {
            let name = match &node.kind {
                NodeKind::Slot(slot) => slot.name.clone().or_else(|| {
                    slot.attributes.iter().find_map(|attr| match &attr.kind {
                        ComponentAttrKind::Literal { name, parts } if name == "name" => {
                            literal_parts(parts)
                        }
                        ComponentAttrKind::Bound { name, value } if name == "name" => {
                            string(value).map(str::to_owned)
                        }
                        _ => None,
                    })
                }),
                NodeKind::Inline {
                    kind: InlineKind::Slot,
                    args,
                    ..
                }
                | NodeKind::Block {
                    kind: BlockKind::Slot,
                    args,
                    ..
                } => args.first().and_then(string).map(str::to_owned),
                NodeKind::Conditional(branches) => {
                    for branch in branches {
                        self.slot_names(&branch.body, slots, false);
                    }
                    continue;
                }
                NodeKind::Loop { body, empty, .. } => {
                    self.slot_names(body, slots, false);
                    if let Some(empty) = empty {
                        self.slot_names(empty, slots, false);
                    }
                    continue;
                }
                NodeKind::While { body, .. } => {
                    self.slot_names(body, slots, false);
                    continue;
                }
                NodeKind::Switch { arms, .. } => {
                    for arm in arms {
                        self.slot_names(&arm.body, slots, false);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(name) = name {
                slots
                    .named
                    .entry(normalize(&name))
                    .and_modify(|(_, existing)| *existing |= guaranteed)
                    .or_insert((node.span, guaranteed));
            } else {
                slots.dynamic = true;
                self.unchecked(
                    "dynamic-slot",
                    node.span,
                    "named slot is computed at runtime",
                );
            }
        }
    }
}

fn declarations(nodes: &[Node]) -> impl Iterator<Item = &FieldDecl> {
    nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Props(decls) => Some(decls.as_slice()),
            _ => None,
        })
        .flatten()
}

fn slot_type(ty: &Ty) -> bool {
    matches!(ty, Ty::Slot) || matches!(ty, Ty::Option(inner) if **inner == Ty::Slot)
}

fn implicit_slots(
    nodes: &[Node],
    slots: &mut BTreeMap<String, bool>,
    props: &BTreeMap<String, Prop>,
    scope: &Environment,
) {
    for node in nodes {
        match &node.kind {
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.test {
                        for expr in &test.args {
                            if test.kind == ConditionKind::Isset {
                                discover_slot(expr, slots, props, scope);
                            } else {
                                guarded_slots(expr, slots, props, scope);
                            }
                        }
                    }
                    implicit_slots(&branch.body, slots, props, scope);
                }
            }
            NodeKind::Block { body, .. }
            | NodeKind::Section { body, .. }
            | NodeKind::While { body, .. }
            | NodeKind::Loop { body, .. } => implicit_slots(body, slots, props, scope),
            NodeKind::Echo(_, expr) => guarded_slots(expr, slots, props, scope),
            _ => {}
        }
    }
}

fn guarded_slots(
    expr: &Expr,
    slots: &mut BTreeMap<String, bool>,
    props: &BTreeMap<String, Prop>,
    scope: &Environment,
) {
    match &expr.kind {
        ExprKind::Call { callee, args } if matches!(&callee.kind, ExprKind::Path(path) if path == &["isset"]) => {
            for arg in &args.values {
                discover_slot(arg, slots, props, scope);
            }
        }
        ExprKind::Binary {
            op: BinaryOp::Coalesce,
            left,
            right,
        } => {
            discover_slot(left, slots, props, scope);
            guarded_slots(right, slots, props, scope);
        }
        ExprKind::Binary { left, right, .. } => {
            guarded_slots(left, slots, props, scope);
            guarded_slots(right, slots, props, scope);
        }
        ExprKind::Unary { value, .. } => guarded_slots(value, slots, props, scope),
        _ => {}
    }
}

fn discover_slot(
    expr: &Expr,
    slots: &mut BTreeMap<String, bool>,
    props: &BTreeMap<String, Prop>,
    scope: &Environment,
) {
    if let Some(name) = Place::root(expr)
        && !props.contains_key(name)
        && !scope.bindings.contains_key(name)
        && name != "loop"
    {
        slots.entry(name.into()).or_insert(false);
    }
}

fn condition_facts(test: &Condition, positive: bool, env: &mut Environment) {
    match test.kind {
        ConditionKind::If | ConditionKind::Unless => {
            if let Some(expr) = test.args.first() {
                narrow(expr, positive == (test.kind == ConditionKind::If), env);
            }
        }
        ConditionKind::Isset if positive => {
            for arg in &test.args {
                present(arg, env);
            }
        }
        ConditionKind::Auth if positive && test.args.is_empty() => env.mark_present("auth_user"),
        ConditionKind::Guest if !positive && test.args.is_empty() => env.mark_present("auth_user"),
        _ => {}
    }
}

fn trusted(ty: &Ty) -> bool {
    match ty {
        Ty::Html | Ty::Slot | Ty::Attributes | Ty::Error | Ty::Any => true,
        Ty::Union(types) => types.iter().all(trusted),
        _ => false,
    }
}

fn unconditional_break(node: &Node) -> bool {
    matches!(&node.kind, NodeKind::Inline { kind: InlineKind::Break | InlineKind::Continue, args, .. }
    if args.first().is_none_or(|arg| {
        integer(arg).is_some_and(|depth| depth > 0)
            || matches!(arg.kind, ExprKind::Literal(Literal::Bool(true)))
    }))
}

fn normalize(name: &str) -> String {
    name.replace('-', "_")
}

fn literal_parts(parts: &[AttributePart]) -> Option<String> {
    parts
        .iter()
        .map(|part| match part {
            AttributePart::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn script_attribute(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("x-")
        || name.starts_with(':')
        || name.starts_with('@')
        || name
            .strip_prefix("on")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()))
}

fn next_non_comment_char(
    source: &str,
    mut offset: usize,
    no_blade_comment_closer_from: &mut usize,
) -> Option<char> {
    loop {
        let rest = &source[offset..];
        if offset < *no_blade_comment_closer_from
            && let Some(after_open) = rest.strip_prefix("{{--")
        {
            if let Some(end) = after_open.find("--}}") {
                offset += 4 + end + 4;
                continue;
            }
            *no_blade_comment_closer_from = (*no_blade_comment_closer_from).min(offset);
        }
        return rest.chars().next();
    }
}

fn script_attribute_ranges(source: &str) -> Vec<(usize, usize)> {
    enum Value {
        Pending,
        Quoted(char),
        Unquoted,
    }

    let mut ranges = Vec::new();
    let mut tag = false;
    let mut attr_name = String::new();
    let mut attr_name_closed = false;
    let mut attribute: Option<(usize, bool, Value)> = None;
    let mut chars = source.char_indices().peekable();
    let mut no_closer = [usize::MAX; 4];
    while let Some((index, c)) = chars.next() {
        let rest = &source[index..];
        let markers = [
            ("{{--", "--}}"),
            ("{{", "}}"),
            ("{!!", "!!}"),
            ("<!--", "-->"),
        ];
        if let Some((marker, &(open, close))) = markers.iter().enumerate().find(|(_, (open, _))| {
            // HTML markup openers in attribute values are ordinary value
            // text. Blade echoes and comments still have their own delimiters.
            (*open != "<!--" || attribute.is_none()) && rest.starts_with(open)
        }) && index < no_closer[marker]
        {
            if let Some(length) = rest[open.len()..].find(close) {
                // An echo can itself be the first part of an unquoted value.
                // Its internal whitespace does not end the attribute value.
                if matches!(marker, 1 | 2)
                    && let Some((_, _, value @ Value::Pending)) = attribute.as_mut()
                {
                    *value = Value::Unquoted;
                } else if marker != 0 && tag && attribute.is_none() {
                    // Blade comments (`marker == 0`) are stripped before HTML
                    // reaches the browser and must not split attribute names;
                    // non-comment markers stay part of the current attribute token
                    // as a non-whitespace, non-alphabetic placeholder.
                    if attr_name_closed {
                        attr_name.clear();
                        attr_name_closed = false;
                    }
                    attr_name.push('{');
                }
                let end = index + open.len() + length + close.len();
                while chars.peek().is_some_and(|(next, _)| *next < end) {
                    chars.next();
                }
                continue;
            }
            // An unterminated marker must not rescan the remaining suffix for
            // every later opener of that kind.
            no_closer[marker] = no_closer[marker].min(index);
        }

        if let Some((start, script, value)) = attribute.as_mut() {
            match *value {
                Value::Pending if c.is_whitespace() => continue,
                Value::Pending if matches!(c, '\'' | '"') => {
                    *value = Value::Quoted(c);
                    continue;
                }
                Value::Pending | Value::Unquoted if !c.is_whitespace() && c != '>' => {
                    *value = Value::Unquoted;
                    continue;
                }
                Value::Quoted(quote) if c != quote => continue,
                _ => {}
            }
            if *script {
                ranges.push((*start, index));
            }
            let quoted = matches!(value, Value::Quoted(_));
            attribute = None;
            if quoted {
                continue;
            }
        }

        if c == '<'
            && next_non_comment_char(source, index + 1, &mut no_closer[0])
                .is_some_and(|next| next.is_ascii_alphabetic())
        {
            tag = true;
            attr_name.clear();
            attr_name_closed = false;
        } else if c == '>' {
            tag = false;
            attr_name.clear();
            attr_name_closed = false;
        } else if tag && c == '=' {
            attribute = Some((index + 1, script_attribute(&attr_name), Value::Pending));
            attr_name.clear();
            attr_name_closed = false;
        } else if tag {
            if c.is_whitespace() {
                if !attr_name.is_empty() {
                    attr_name_closed = true;
                }
            } else {
                if attr_name_closed {
                    attr_name.clear();
                    attr_name_closed = false;
                }
                attr_name.push(c);
            }
        }
    }
    if let Some((start, true, _)) = attribute {
        ranges.push((start, source.len()));
    }
    ranges
}

/// Extracts the byte offset after `(` and the inner argument slice from a closure directive opener,
/// skipping `@<name>` (including `ns::name`), ASCII whitespace, and any intervening Blade comments.
fn opener_arguments(opener: &str) -> Option<(usize, &str)> {
    let bytes = opener.as_bytes();
    let mut index = usize::from(bytes.first() == Some(&b'@'));
    while let Some(&byte) = bytes.get(index) {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            index += 1;
        } else {
            break;
        }
    }
    if bytes.get(index..index + 2) == Some(b"::")
        && bytes
            .get(index + 2)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        index += 2;
        while let Some(&byte) = bytes.get(index) {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                index += 1;
            } else {
                break;
            }
        }
    }
    loop {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if opener[index..].starts_with("{{--") {
            let end = opener[index + 4..].find("--}}")?;
            index += 4 + end + 4;
            continue;
        }
        break;
    }
    if bytes.get(index) != Some(&b'(') {
        return None;
    }
    let start = index + 1;
    let arguments = opener[start..]
        .strip_suffix(')')
        .unwrap_or(&opener[start..]);
    Some((start, arguments))
}

#[cfg(test)]
mod attribute_tests {
    use super::{script_attribute, script_attribute_ranges};

    fn html_attribute(source: &str, offset: usize) -> Option<String> {
        let prefix = source.get(..offset)?;
        let mut tag = false;
        let mut quote = None;
        let mut attribute = None;
        let mut chars = prefix.char_indices().peekable();
        while let Some((index, c)) = chars.next() {
            let rest = &prefix[index..];
            let skipped = if rest.starts_with("{{--") {
                Some("--}}")
            } else if rest.starts_with("{{") {
                Some("}}")
            } else if rest.starts_with("{!!") {
                Some("!!}")
            } else if rest.starts_with("<!--") {
                Some("-->")
            } else {
                None
            };
            if let Some(end) = skipped
                && let Some(length) = rest.find(end)
            {
                while chars
                    .peek()
                    .is_some_and(|(next, _)| *next < index + length + end.len())
                {
                    chars.next();
                }
                continue;
            }
            if let Some(delimiter) = quote {
                if c == delimiter {
                    quote = None;
                    attribute = None;
                }
                continue;
            }
            if c == '<'
                && chars
                    .peek()
                    .is_some_and(|(_, next)| next.is_ascii_alphabetic())
            {
                tag = true;
            } else if c == '>' {
                tag = false;
                attribute = None;
            } else if tag && c == '=' {
                let name = prefix[..index]
                    .trim_end()
                    .rsplit(|c: char| c.is_whitespace() || c == '<')
                    .next()
                    .unwrap_or_default();
                attribute = Some(name.to_owned());
                while chars.next_if(|(_, next)| next.is_whitespace()).is_some() {}
                if let Some((_, delimiter)) = chars.next_if(|(_, next)| matches!(next, '\'' | '"'))
                {
                    quote = Some(delimiter);
                } else {
                    while chars
                        .next_if(|(_, next)| !next.is_whitespace() && *next != '>')
                        .is_some()
                    {}
                    if chars.peek().is_some() {
                        attribute = None;
                    }
                }
            }
        }
        attribute
    }

    fn assert_reference(source: &str) -> usize {
        let ranges = script_attribute_ranges(source);
        let mut count = 0;
        for (offset, _) in source
            .match_indices("{{ v }}")
            .chain(source.match_indices("{{v}}"))
        {
            let at = ranges.partition_point(|&(_, end)| end < offset);
            let indexed = ranges.get(at).is_some_and(|&(start, _)| start <= offset);
            let reference =
                html_attribute(source, offset).is_some_and(|name| script_attribute(&name));
            assert_eq!(indexed, reference, "echo at {offset} in {source}");
            count += 1;
        }
        count
    }

    #[test]
    fn embedded_comment_opener_does_not_hide_the_next_handler() {
        let source =
            r#"<div title="<!--"></div><button onclick="{{ v }}">go</button><!-- footer -->"#;
        assert_eq!(assert_reference(source), 1);
        assert!(script_attribute_ranges(source).iter().any(|&(start, end)| {
            (start..=end).contains(&source.find("{{ v }}").unwrap_or(source.len()))
        }));
    }

    #[test]
    fn blade_comments_cannot_split_script_attribute_names_or_tag_openers() {
        for source in [
            r#"<a on{{-- c --}}click="{{ v }}">go</a>"#,
            r#"<a onclick{{-- c --}}="{{ v }}">go</a>"#,
            r#"<a onclick {{-- c --}} ="{{ v }}">go</a>"#,
            r#"<div x-{{-- c --}}data="{{ v }}"></div>"#,
            r#"<button @{{-- c --}}click="{{ v }}">go</button>"#,
            r#"<{{-- c --}}a onclick="{{ v }}">go</a>"#,
            r#"<a {{-- > --}} onclick="{{ v }}">go</a>"#,
            r#"<{{-- <a title=" --}}{{-- <button onclick="{{ v }}">go</button>"#,
            r#"<div x-on:{{ event }}="{{ v }}"></div>"#,
            r#"<div x-bind:{{ attr }}="{{ v }}"></div>"#,
            r#"<button @click.{{ mod }}="{{ v }}">go</button>"#,
            r#"<div :{{ attr }}="{{ v }}"></div>"#,
        ] {
            let offset = source.find("{{ v }}").unwrap_or(source.len());
            assert!(
                script_attribute_ranges(source)
                    .iter()
                    .any(|&(start, end)| (start..=end).contains(&offset)),
                "expected script attribute detection in `{source}`"
            );
        }
        // Non-script attributes with embedded comments or dynamic segments stay non-script.
        for safe in [
            r#"<a ti{{-- c --}}tle="{{ v }}">go</a>"#,
            r#"<a data-{{ ns }}:id="{{ v }}">go</a>"#,
            r#"<a data-{{ k }}@x="{{ v }}">go</a>"#,
            r#"<a data-{{ k }}x-foo="{{ v }}">go</a>"#,
            r#"<a data-{{ k }}onclick="{{ v }}">go</a>"#,
            r#"<a onclick {{ x }}="{{ v }}">go</a>"#,
        ] {
            assert!(
                script_attribute_ranges(safe).is_empty(),
                "expected non-script attribute in `{safe}`"
            );
        }
    }

    #[test]
    fn indexed_script_context_matches_v034_on_generated_fragments() {
        let pieces = [
            "",
            "<!--",
            "-->",
            "<",
            ">",
            "<em",
            "<![CDATA[",
            "plain",
            "é",
            "\"",
            "'",
        ];
        let wrappers = [
            ("{{ v }}", "{{ v }}"),
            ("<!-- before {{ v }} -->", "<!-- after {{ v }} -->"),
            (
                "<script>let x = '{{ v }} >';</script>",
                "<script>{{ v }}</script>",
            ),
            (
                "<style>.x { content: '< {{ v }}'; }</style>",
                "<style>{{ v }}</style>",
            ),
        ];
        let mut fragments = 0;
        let mut echoes = 0;
        for (before, after) in wrappers {
            for name in ["title", "onclick", "x-data", "@click", "data-meta"] {
                for quote in ["\"", "'", ""] {
                    for left in pieces {
                        for right in pieces {
                            // Keep quotes in the value (or use the other quoting form).
                            if !quote.is_empty() && (left.contains(quote) || right.contains(quote))
                            {
                                continue;
                            }
                            let source = format!(
                                "{before}<div {{{{v}}}} {name}={quote}a{left}{{{{v}}}}{right}z{quote} data-next=\"{{{{ v }}}}\">{{{{ v }}}}</div>{after}"
                            );
                            echoes += assert_reference(&source);
                            fragments += 1;
                        }
                    }
                }
            }
        }
        assert!(fragments >= 6_000, "{fragments} fragments");
        assert!(echoes >= 30_000, "{echoes} echoes");
    }
}
