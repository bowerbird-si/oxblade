//! Collect migration evidence from the original PHP, including unmapped expressions.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use heck::ToUpperCamelCase;
use mago_span::HasSpan;
use mago_syntax::{cst::*, walker::Walker};

use crate::{
    php::{Config, Ty, bytes, direct, identifier, literal_string, member_name, name},
    report::Todo,
};

#[derive(Default)]
pub(crate) struct Findings {
    pub(crate) calls: Vec<CallSite>,
    fields: BTreeMap<String, Field>,
    aliases: BTreeMap<String, String>,
}

pub(crate) struct CallSite {
    pub(crate) target: Target,
    pub(crate) method: String,
    pub(crate) line: usize,
    pub(crate) php: String,
}

pub(crate) enum Target {
    Class(String),
    Receiver(String),
}

#[derive(Default)]
struct Field {
    types: BTreeSet<Ty>,
    optional: bool,
    todos: Vec<usize>,
}

impl Findings {
    pub(crate) fn read(&mut self, field: String, ty: Ty, optional: bool) {
        let field = self.fields.entry(field).or_default();
        if !matches!(ty, Ty::Unknown | Ty::None) {
            field.types.insert(ty);
        }
        field.optional |= optional;
    }

    pub(crate) fn import(&mut self, class: &str, alias: Option<&str>) {
        let binding = alias.unwrap_or_else(|| class.rsplit('\\').next().unwrap_or(class));
        self.aliases.insert(
            binding.to_ascii_lowercase(),
            class.trim_start_matches('\\').into(),
        );
    }

    pub(crate) fn resolve_class(&self, raw: &str, namespace: &str) -> String {
        if let Some(absolute) = raw.strip_prefix('\\') {
            return absolute.into();
        }
        let (head, suffix) = raw.split_once('\\').map_or((raw, ""), |(h, s)| (h, s));
        self.aliases.get(&head.to_ascii_lowercase()).map_or_else(
            || {
                if namespace.is_empty() {
                    raw.into()
                } else {
                    format!("{namespace}\\{raw}")
                }
            },
            |class| {
                if suffix.is_empty() {
                    class.clone()
                } else {
                    format!("{class}\\{suffix}")
                }
            },
        )
    }

    pub(crate) fn scan_imports(&mut self, source: &str, statements: &[Statement<'_>]) {
        Fragment {
            source,
            line: 1,
            directive: "",
        }
        .scan_imports(statements, self);
    }

    pub(crate) fn skeleton(mut self, path: &str, todos: &[Todo], config: &Config) -> String {
        for todo in todos {
            let assignment =
                crate::php::parse(&format!("<?php\n{}", todo.original), |statements| {
                    Ok(statements.iter().find_map(|statement| {
                        let Statement::Expression(stmt) = statement else {
                            return None;
                        };
                        let Expression::Assignment(a) = stmt.expression else {
                            return None;
                        };
                        a.operator
                            .is_assign()
                            .then(|| direct(a.lhs).map(name))
                            .flatten()
                    }))
                })
                .ok()
                .flatten();
            let field = assignment.unwrap_or_else(|| {
                let mut field = format!("todo_line_{}", todo.line);
                while self.fields.contains_key(&field) {
                    field.push('_');
                }
                field
            });
            self.fields.entry(field).or_default().todos.push(todo.line);
        }
        let view = path
            .strip_suffix(".blade.php")
            .unwrap_or(path)
            .replace(['/', '\\'], ".");
        let struct_name = view.to_upper_camel_case();
        let struct_name = if struct_name.starts_with(char::is_numeric) || struct_name.is_empty() {
            format!("Template{struct_name}")
        } else {
            struct_name
        };
        let mut output = format!(
            "use serde::Serialize;\n\n#[derive(Serialize, oxblade::Shape, oxblade::View)]\n#[view({view:?})]\npub struct {struct_name}View {{\n",
        );
        let mut names: BTreeSet<_> = self.fields.keys().cloned().collect();
        for (field, hints) in self.fields {
            if field.is_empty() {
                continue;
            }
            if !hints.todos.is_empty() {
                let lines = hints
                    .todos
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(output, "    // TODO Replace the PHP at line(s) {lines}.");
            }
            let ty = config
                .types
                .get(&field)
                .copied()
                .unwrap_or_else(|| match hints.types.len() {
                    1 => hints.types.first().copied().unwrap_or(Ty::Unknown),
                    _ if hints.types.len() == 2
                        && hints.types.contains(&Ty::Int)
                        && hints.types.contains(&Ty::Float) =>
                    {
                        Ty::Float
                    }
                    _ => Ty::Unknown,
                });
            let kind = match ty {
                Ty::String => "String",
                Ty::Bool => "bool",
                Ty::Int => "i64",
                Ty::Float => "f64",
                Ty::List => "Vec<serde_json::Value>",
                Ty::Map => "std::collections::BTreeMap<String, serde_json::Value>",
                _ => "serde_json::Value",
            };
            let kind = if hints.optional {
                format!("Option<{kind}>")
            } else {
                kind.into()
            };
            if !identifier(&field) || matches!(field.as_str(), "self" | "super" | "crate" | "_") {
                let mut binding = format!("field_{}", name(&field));
                while !names.insert(binding.clone()) {
                    binding.push('_');
                }
                let _ = writeln!(output, "    #[serde(rename = {field:?})]");
                let _ = writeln!(output, "    pub {binding}: {kind},");
            } else {
                let binding = if rust_keyword(&field) {
                    format!("r#{field}")
                } else {
                    field
                };
                let _ = writeln!(output, "    pub {binding}: {kind},");
            }
        }
        output.push_str("}\n");
        output
    }
}

pub(crate) struct Fragment<'a> {
    pub(crate) source: &'a str,
    pub(crate) line: usize,
    pub(crate) directive: &'a str,
}

impl Fragment<'_> {
    fn raw(&self, node: &impl HasSpan) -> &str {
        let span = node.span();
        self.source
            .get(span.start.offset as usize..span.end.offset as usize)
            .unwrap_or_default()
    }

    fn record(&self, target: Target, method: &str, node: &impl HasSpan, context: &mut Context<'_>) {
        let start = node.span().start.offset as usize;
        let newlines = self
            .source
            .as_bytes()
            .iter()
            .take(start)
            .filter(|b| **b == b'\n')
            .count();
        context.findings.calls.push(CallSite {
            target,
            method: method.into(),
            line: self.line + newlines.saturating_sub(1),
            php: self.raw(node).strip_prefix("__oxblade_args").map_or_else(
                || self.raw(node).into(),
                |args| format!("@{}{args}", self.directive),
            ),
        });
    }

    fn receiver(
        &self,
        receiver: &Expression<'_>,
        method: &ClassLikeMemberSelector<'_>,
        node: &impl HasSpan,
        context: &mut Context<'_>,
    ) {
        if let Ok(method) = member_name(method) {
            if let Some(class) = self.instance_class(receiver, context) {
                self.record(Target::Class(class), method, node, context);
                return;
            }
            let receiver = receiver_path(receiver).unwrap_or_else(|| self.raw(receiver).into());
            let target = context
                .findings
                .aliases
                .get(&format!("${receiver}"))
                .cloned()
                .map_or(Target::Receiver(receiver), Target::Class);
            self.record(target, method, node, context);
        }
    }

    fn instance_class(&self, expr: &Expression<'_>, context: &Context<'_>) -> Option<String> {
        let class = match expr {
            Expression::Instantiation(node) => Some(self.raw(node.class)),
            Expression::Parenthesized(node) => {
                return self.instance_class(node.expression, context);
            }
            Expression::Call(Call::Function(call))
                if self.raw(call.function).eq_ignore_ascii_case("app") =>
            {
                match call.argument_list.arguments.nodes.first() {
                    Some(Argument::Positional(arg)) => class_name(arg.value, self),
                    _ => None,
                }
            }
            _ => None,
        };
        class.map(|class| context.findings.resolve_class(class, ""))
    }

    fn scan_imports(&self, statements: &[Statement<'_>], findings: &mut Findings) {
        let mut context = Context {
            findings,
            locals: BTreeSet::new(),
        };
        for stmt in statements {
            if let Statement::Use(import) = stmt {
                self.walk_in_use(import, &mut context);
            }
        }
    }

    pub(crate) fn scan(
        &self,
        statements: &[Statement<'_>],
        locals: &BTreeSet<String>,
        findings: &mut Findings,
    ) {
        let mut context = Context {
            findings,
            locals: locals.clone(),
        };
        for stmt in statements {
            self.walk_statement(stmt, &mut context);
        }
    }

    fn import_item(&self, prefix: &str, item: &UseItem<'_>, context: &mut Context<'_>) {
        let class = format!("{prefix}{}", self.raw(&item.name));
        let alias = item.alias.as_ref().map(|alias| self.raw(&alias.identifier));
        context.findings.import(&class, alias);
    }
}

struct Context<'a> {
    findings: &'a mut Findings,
    locals: BTreeSet<String>,
}

impl Context<'_> {
    fn hint(&mut self, expr: &Expression<'_>, ty: Ty, optional: bool) {
        if let Some(raw) = direct(expr) {
            self.read(name(raw), ty, optional);
        }
    }

    fn read(&mut self, field: String, ty: Ty, optional: bool) {
        if !self.locals.contains(&field)
            && !matches!(
                field.as_str(),
                "attributes" | "slot" | "loop" | "errors" | "this" | "globals"
            )
        {
            self.findings.read(field, ty, optional);
        }
    }
}

impl<'ast, 'arena> Walker<'ast, 'arena, Context<'_>> for Fragment<'_> {
    fn walk_in_direct_variable(&self, var: &DirectVariable<'_>, context: &mut Context<'_>) {
        if let Ok(var) = bytes(var.name) {
            context.read(name(var), Ty::Unknown, false);
        }
    }

    fn walk_assignment(&self, a: &'ast Assignment<'arena>, context: &mut Context<'_>) {
        self.walk_expression(a.rhs, context);
        if matches!(a.operator, AssignmentOperator::Coalesce(_)) {
            context.hint(a.lhs, literal_type(a.rhs), true);
            if matches!(a.lhs, Expression::Variable(Variable::Direct(_))) {
                BindPattern.walk_expression(a.lhs, &mut context.locals);
            } else {
                self.walk_expression(a.lhs, context);
            }
        } else if a.operator.is_assign()
            && matches!(
                a.lhs,
                Expression::Variable(Variable::Direct(_))
                    | Expression::Array(_)
                    | Expression::List(_)
            )
        {
            BindPattern.walk_expression(a.lhs, &mut context.locals);
        } else {
            self.walk_expression(a.lhs, context);
        }
    }

    fn walk_foreach(&self, node: &'ast Foreach<'arena>, context: &mut Context<'_>) {
        context.hint(
            node.expression,
            if node.target.key().is_some() {
                Ty::Map
            } else {
                Ty::List
            },
            false,
        );
        self.walk_expression(node.expression, context);
        let locals = context.locals.clone();
        let binder = BindPattern;
        binder.walk_expression(node.target.value(), &mut context.locals);
        if let Some(key) = node.target.key() {
            binder.walk_expression(key, &mut context.locals);
        }
        self.walk_foreach_body(&node.body, context);
        context.locals = locals;
    }

    fn walk_arrow_function(&self, node: &'ast ArrowFunction<'arena>, context: &mut Context<'_>) {
        let locals = context.locals.clone();
        bind_parameters(&node.parameter_list, &mut context.locals);
        self.walk_expression(node.expression, context);
        context.locals = locals;
    }

    fn walk_closure(&self, node: &'ast Closure<'arena>, context: &mut Context<'_>) {
        let locals = context.locals.clone();
        if let Some(uses) = &node.use_clause {
            self.walk_closure_use_clause(uses, context);
        }
        bind_parameters(&node.parameter_list, &mut context.locals);
        self.walk_block(&node.body, context);
        context.locals = locals;
    }

    fn walk_in_binary(&self, node: &Binary<'_>, context: &mut Context<'_>) {
        use BinaryOperator::*;
        if node.operator.is_arithmetic() {
            let ty = if matches!(node.operator, Division(_))
                || [node.lhs, node.rhs]
                    .iter()
                    .any(|e| literal_type(e) == Ty::Float)
            {
                Ty::Float
            } else {
                Ty::Int
            };
            context.hint(node.lhs, ty, false);
            context.hint(node.rhs, ty, false);
        } else if matches!(node.operator, NullCoalesce(_)) {
            context.hint(node.lhs, literal_type(node.rhs), true);
        } else if matches!(node.operator, StringConcat(_)) {
            context.hint(node.lhs, Ty::String, false);
            context.hint(node.rhs, Ty::String, false);
        } else if matches!(
            node.operator,
            Identical(_)
                | NotIdentical(_)
                | LessThan(_)
                | LessThanOrEqual(_)
                | GreaterThan(_)
                | GreaterThanOrEqual(_)
        ) {
            context.hint(node.lhs, literal_type(node.rhs), false);
            context.hint(node.rhs, literal_type(node.lhs), false);
        } else if matches!(
            node.operator,
            And(_) | Or(_) | LowAnd(_) | LowOr(_) | LowXor(_)
        ) {
            context.hint(node.lhs, Ty::Bool, false);
            context.hint(node.rhs, Ty::Bool, false);
        }
    }

    fn walk_in_isset_construct(&self, node: &IssetConstruct<'_>, context: &mut Context<'_>) {
        for value in node.values.iter() {
            context.hint(value, Ty::Unknown, true);
        }
    }

    fn walk_in_function_call(&self, node: &FunctionCall<'_>, context: &mut Context<'_>) {
        let function = self.raw(node.function);
        let arg = |i| match node.argument_list.arguments.nodes.get(i) {
            Some(Argument::Positional(p)) => Some(p.value),
            _ => None,
        };
        if function == "__oxblade_args" {
            if let Some(expr) = arg(0) {
                match self.directive {
                    "if" | "elseif" | "unless" | "while" | "checked" | "selected" | "disabled"
                    | "readonly" | "required" | "bool" | "includewhen" | "includeunless" => {
                        context.hint(expr, Ty::Bool, false)
                    }
                    "isset" => {
                        for i in 0..node.argument_list.arguments.len() {
                            if let Some(expr) = arg(i) {
                                context.hint(expr, Ty::Unknown, true);
                            }
                        }
                    }
                    "props" | "aware" => {
                        let fields = match expr {
                            Expression::Array(a) => &a.elements,
                            Expression::LegacyArray(a) => &a.elements,
                            _ => return,
                        };
                        for field in fields.iter() {
                            if let ArrayElement::KeyValue(field) = field
                                && let Some(key) = literal_string(field.key)
                            {
                                context.read(
                                    name(key),
                                    literal_type(field.value),
                                    matches!(field.value, Expression::Literal(Literal::Null(_))),
                                );
                            }
                        }
                    }
                    "each" => {
                        if let Some(iterable) = arg(1) {
                            context.hint(iterable, Ty::List, false);
                        }
                    }
                    "use" | "inject" => {
                        let class_arg = if self.directive == "inject" {
                            arg(1)
                        } else {
                            Some(expr)
                        };
                        if let Some(class) = class_arg.and_then(|e| class_name(e, self)) {
                            if self.directive == "use" {
                                context
                                    .findings
                                    .import(class, arg(1).and_then(literal_string));
                            } else {
                                self.record(
                                    Target::Class(context.findings.resolve_class(class, "")),
                                    "",
                                    node,
                                    context,
                                );
                                if let Some(binding) = literal_string(expr) {
                                    context
                                        .findings
                                        .import(class, Some(&format!("${}", name(binding))));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        } else if function.eq_ignore_ascii_case("app") {
            if let Some(class) = arg(0).and_then(|e| class_name(e, self)) {
                self.record(
                    Target::Class(context.findings.resolve_class(class, "")),
                    "",
                    node,
                    context,
                );
            }
        } else if function.eq_ignore_ascii_case("compact") {
            for i in 0..node.argument_list.arguments.len() {
                if let Some(var) = arg(i).and_then(literal_string) {
                    context.read(name(var), Ty::Unknown, false);
                }
            }
        }
    }

    fn walk_in_static_method_call(&self, node: &StaticMethodCall<'_>, context: &mut Context<'_>) {
        if let Ok(method) = member_name(&node.method) {
            self.record(
                Target::Class(context.findings.resolve_class(self.raw(node.class), "")),
                method,
                node,
                context,
            );
        }
    }

    fn walk_in_method_call(&self, node: &MethodCall<'_>, context: &mut Context<'_>) {
        self.receiver(node.object, &node.method, node, context);
    }

    fn walk_in_null_safe_method_call(
        &self,
        node: &NullSafeMethodCall<'_>,
        context: &mut Context<'_>,
    ) {
        self.receiver(node.object, &node.method, node, context);
        context.hint(node.object, Ty::Unknown, true);
    }

    fn walk_in_instantiation(&self, node: &Instantiation<'_>, context: &mut Context<'_>) {
        self.record(
            Target::Class(context.findings.resolve_class(self.raw(node.class), "")),
            "__construct",
            node,
            context,
        );
    }

    fn walk_in_use(&self, node: &Use<'_>, context: &mut Context<'_>) {
        match &node.items {
            UseItems::Sequence(items) => {
                for item in items.items.iter() {
                    self.import_item("", item, context);
                }
            }
            UseItems::MixedList(items) => {
                let prefix = format!("{}\\", self.raw(&items.namespace));
                for item in items.items.iter().filter(|item| item.r#type.is_none()) {
                    self.import_item(&prefix, &item.item, context);
                }
            }
            _ => {}
        }
    }
}

fn class_name<'a>(expr: &'a Expression<'_>, fragment: &'a Fragment<'_>) -> Option<&'a str> {
    literal_string(expr).or_else(|| {
        if let Expression::Access(Access::ClassConstant(c)) = expr
            && fragment.raw(&c.constant).eq_ignore_ascii_case("class")
        {
            return Some(fragment.raw(c.class));
        }
        None
    })
}

pub(crate) fn receiver_path(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::Variable(_) => direct(expr).map(name),
        Expression::Access(Access::Property(p)) => Some(format!(
            "{}.{}",
            receiver_path(p.object)?,
            name(member_name(&p.property).ok()?)
        )),
        Expression::Access(Access::NullSafeProperty(p)) => Some(format!(
            "{}.{}",
            receiver_path(p.object)?,
            name(member_name(&p.property).ok()?)
        )),
        _ => None,
    }
}

fn literal_type(expr: &Expression<'_>) -> Ty {
    match expr {
        Expression::Literal(Literal::String(_)) | Expression::CompositeString(_) => Ty::String,
        Expression::Literal(Literal::Integer(_)) => Ty::Int,
        Expression::Literal(Literal::Float(_)) => Ty::Float,
        Expression::Literal(Literal::True(_) | Literal::False(_)) => Ty::Bool,
        Expression::Array(a) => {
            if a.elements
                .iter()
                .any(|e| matches!(e, ArrayElement::KeyValue(_)))
            {
                Ty::Map
            } else {
                Ty::List
            }
        }
        _ => Ty::Unknown,
    }
}

struct BindPattern;

impl<'ast, 'arena> Walker<'ast, 'arena, BTreeSet<String>> for BindPattern {
    fn walk_in_direct_variable(&self, var: &DirectVariable<'_>, locals: &mut BTreeSet<String>) {
        if let Ok(raw) = bytes(var.name) {
            locals.insert(name(raw));
        }
    }
}

fn bind_parameters(parameters: &FunctionLikeParameterList<'_>, locals: &mut BTreeSet<String>) {
    locals.extend(
        parameters
            .parameters
            .iter()
            .filter_map(|p| bytes(p.variable.name).ok())
            .map(name),
    );
}

fn rust_keyword(field: &str) -> bool {
    matches!(
        field,
        "as" | "break"
            | "const"
            | "continue"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "static"
            | "struct"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "gen"
            | "macro"
            | "override"
            | "priv"
            | "try"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
    )
}
