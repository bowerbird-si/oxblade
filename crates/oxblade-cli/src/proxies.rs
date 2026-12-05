//! Translate Laravel's higher-order collection property and method syntax.

use mago_syntax::cst::*;

use crate::php::{Issue, Result, Translator, Ty, Value, identifier, member_name, name, string};

const RECEIVER: Issue = Issue(
    "collection-proxy",
    "declare the receiver as collection, list, or map in [types] (or use collect) if this is a Laravel collection. Otherwise map the ordinary property access in [shared]",
);
const EACH: Issue = Issue(
    "collection-proxy",
    "move each callback into application code and pass the resulting collection to the template. Each can perform side effects and stop early on false",
);
const UNSUPPORTED_PROXY: Issue = Issue(
    "collection-proxy",
    "port this operation in the view model and pass its result to the template. The equivalent collection method has different PHP semantics",
);
const METHOD: Issue = Issue(
    "collection-proxy",
    "map a pure item method in [helpers] (for example 'items[]->label'). Move methods with side effects or PHP static dispatch to the view model",
);
const ARGUMENTS: Issue = Issue(
    "collection-proxy",
    "evaluate higher-order method arguments before building the view. PHP evaluates them once even when the collection is empty",
);
const NULL_SAFE: Issue = Issue(
    "collection-proxy",
    "preserve the nullable collection branch explicitly before invoking this proxy. PHP skips it for a null receiver",
);

#[derive(Clone, Copy)]
enum Operation {
    Map,
    Filter,
    Reject,
    Predicate(&'static str, Ty),
}

fn operation(member: &str) -> Option<Result<Operation>> {
    Some(Ok(match member {
        "map" => Operation::Map,
        "filter" => Operation::Filter,
        "reject" => Operation::Reject,
        "contains" => Operation::Predicate("contains", Ty::Bool),
        "doesntContain" => Operation::Predicate("doesnt_contain", Ty::Bool),
        "every" => Operation::Predicate("every", Ty::Bool),
        "first" => Operation::Predicate("first", Ty::Unknown),
        "last" => Operation::Predicate("last", Ty::Unknown),
        "some" => Operation::Predicate("some", Ty::Bool),
        "sole" => Operation::Predicate("sole", Ty::Unknown),
        "each" => return Some(Err(EACH)),
        "average" | "avg" | "flatMap" | "groupBy" | "hasMany" | "hasSole" | "keyBy" | "max"
        | "min" | "partition" | "percentage" | "skipUntil" | "skipWhile" | "sortBy"
        | "sortByDesc" | "sum" | "takeUntil" | "takeWhile" | "unique" | "unless" | "when" => {
            return Some(Err(UNSUPPORTED_PROXY));
        }
        _ => return None,
    }))
}

enum Message<'a, 'php> {
    Property(&'a ClassLikeMemberSelector<'php>),
    Method(&'a ClassLikeMemberSelector<'php>, &'a ArgumentList<'php>),
}

impl Translator<'_> {
    /// Translate a terminal property read on a higher-order proxy, if present.
    pub(crate) fn proxy_property(
        &mut self,
        object: &Expression<'_>,
        member: &ClassLikeMemberSelector<'_>,
        nullable: bool,
    ) -> Result<Option<Value>> {
        self.proxy(object, Message::Property(member), nullable)
    }

    /// Translate a terminal method call on a higher-order proxy, if present.
    pub(crate) fn proxy_method(
        &mut self,
        object: &Expression<'_>,
        member: &ClassLikeMemberSelector<'_>,
        args: &ArgumentList<'_>,
        nullable: bool,
    ) -> Result<Option<Value>> {
        self.proxy(object, Message::Method(member, args), nullable)
    }

    /// A proxy object is only meaningful when immediately followed by a message.
    pub(crate) fn reject_bare_proxy(&self, receiver: &Value, member: &str) -> Result<()> {
        let ordinary_path = format!("{}.{}", receiver.code, name(member));
        if receiver.ty.is_collection()
            && operation(member).is_some()
            && !self.variables.contains_key(&ordinary_path)
        {
            return Err(Issue(
                "collection-proxy",
                "replace this first-class collection proxy with an explicit closure at its call site. Oxblade has no proxy objects",
            ));
        }
        Ok(())
    }

    fn proxy(
        &mut self,
        mut object: &Expression<'_>,
        message: Message<'_, '_>,
        nullable: bool,
    ) -> Result<Option<Value>> {
        while let Expression::Parenthesized(p) = object {
            object = p.expression;
        }
        let (base, selector, null_safe_receiver) = match object {
            Expression::Access(Access::Property(p)) => (p.object, &p.property, false),
            Expression::Access(Access::NullSafeProperty(p)) => (p.object, &p.property, true),
            _ => return Ok(None),
        };
        let Ok(member) = member_name(selector) else {
            return Ok(None);
        };
        let Some(operation) = operation(member) else {
            return Ok(None);
        };
        if Self::mapped(&self.config.shared, self.raw(object)).is_some() {
            return Ok(None);
        }
        let receiver = self.expr(base)?;
        let ordinary_path = format!("{}.{}", receiver.code, name(member));
        let built_in_collection = receiver.ty.is_collection();
        let explicit_collection = self.is_explicit_collection(base);
        if !explicit_collection && self.variables.contains_key(&ordinary_path) {
            return Ok(None);
        }
        if nullable || null_safe_receiver {
            return Err(NULL_SAFE);
        }
        let operation = operation?;
        if receiver.ty.group_item().is_some() {
            return Err(Issue(
                "collection-proxy",
                "perform this higher-order operation in the view model to preserve the nested collections",
            ));
        }
        if !built_in_collection && !explicit_collection {
            return Err(RECEIVER);
        }
        let input = if built_in_collection {
            receiver.wrap(90)
        } else {
            format!("collect({})", receiver.code)
        };
        let binding = self.fresh_binding("_oxblade_item");
        let body = match message {
            Message::Property(selector) => {
                let key = member_name(selector)?;
                let ty = self.item_type(&receiver, key);
                if identifier(key) {
                    Value::new(format!("{binding}.{key}"), ty)
                } else {
                    Value::new(format!("{binding}[{}]", string(key, '\'')), ty)
                }
            }
            Message::Method(selector, list) => {
                let method = member_name(selector)?;
                let path = format!("{}[]->{method}", receiver.collection_path());
                let helper = Self::mapped(&self.config.helpers, &path).ok_or(METHOD)?;
                if !list.arguments.iter().all(|arg| {
                    matches!(arg, Argument::Positional(p)
                        if p.ellipsis.is_none() && matches!(p.value, Expression::Literal(_)))
                }) {
                    return Err(ARGUMENTS);
                }
                let mut args = vec![Value::new(&binding, Ty::Unknown)];
                args.extend(self.arguments(list)?);
                let ty = self
                    .variables
                    .get(&format!("{path}()"))
                    .copied()
                    .unwrap_or(Ty::Unknown);
                Value::new(format!("{helper}({})", crate::calls::join(&args)), ty)
            }
        };
        let value = match operation {
            Operation::Map => Value::new(
                format!("{input}.map(|{binding}| {})", body.code),
                Ty::Collection,
            )
            .with_collection_items(body.ty),
            Operation::Filter | Operation::Reject => {
                let truth = self.truth(body);
                let predicate = if matches!(operation, Operation::Reject) {
                    format!("!({truth})")
                } else {
                    truth
                };
                Value::new(
                    format!("php::array_filter({input}, |{binding}| {predicate})"),
                    Ty::Collection,
                )
                .with_collection_path(&receiver)
                .with_collection_items(receiver.collection_items)
            }
            Operation::Predicate(method, ty) => {
                let truth = self.truth(body);
                Value::new(format!("{input}.{method}(|{binding}| {truth})"), ty)
            }
        };
        Ok(Some(value))
    }

    fn is_explicit_collection(&self, mut source: &Expression<'_>) -> bool {
        while let Expression::Parenthesized(p) = source {
            source = p.expression;
        }
        matches!(source, Expression::Call(Call::Function(f))
            if self.raw(f.function).trim_start_matches('\\').eq_ignore_ascii_case("collect")
                && Self::mapped(&self.config.helpers, self.raw(f.function)).is_none())
    }
}
