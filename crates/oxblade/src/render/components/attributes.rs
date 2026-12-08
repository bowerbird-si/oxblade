use crate::{
    attributes::{
        AttributeBag, AttributeValue, Attributes, sanitize_component_attribute, validate_name,
    },
    encode::{JsonKind, JsonValue},
    engine::RenderBudget,
    error::{LimitDiagnostic, Result},
    eval::Eval,
    library::{boolean, fault, key, string},
    value::{Arg, Object, Value, expansion_error},
};

use super::super::directives::css_value;

#[cfg(feature = "check")]
pub(crate) const NATIVE_ATTRIBUTE_BAG_METHODS: &[&str] = &[
    "all",
    "class",
    "except",
    "except_props",
    "filter",
    "first",
    "get",
    "get_attributes",
    "get_iterator",
    "has",
    "has_any",
    "is_empty",
    "is_not_empty",
    "json_serialize",
    "merge",
    "missing",
    "offset_exists",
    "offset_get",
    "offset_set",
    "offset_unset",
    "only",
    "only_props",
    "prepends",
    "set_attributes",
    "style",
    "that_start_with",
    "to_array",
    "to_html",
    "unless",
    "when",
    "where_doesnt_start_with",
    "where_starts_with",
];

#[cfg(feature = "check")]
pub(crate) const UNIVERSAL_EVALUATOR_METHODS: &[&str] =
    &["is_none", "is_some", "parse", "to_string", "unwrap_or"];

#[cfg(feature = "check")]
pub(crate) fn is_native_attribute_bag_method(name: &str) -> bool {
    NATIVE_ATTRIBUTE_BAG_METHODS.binary_search(&name).is_ok()
}

#[cfg(feature = "check")]
pub(crate) fn is_reserved_attribute_bag_method(name: &str) -> bool {
    is_native_attribute_bag_method(name) || UNIVERSAL_EVALUATOR_METHODS.binary_search(&name).is_ok()
}

#[derive(Clone, Debug)]
pub(crate) struct Bag(pub(crate) AttributeBag, pub(crate) BagLimits);

impl Bag {
    pub(crate) fn extract<'b>(value: &'b Value<'_>) -> Option<&'b AttributeBag> {
        let Value::Object(object) = value else {
            return None;
        };
        let any = object.as_any()?;
        any.downcast_ref::<Self>()
            .map(|bag| &bag.0)
            .or_else(|| any.downcast_ref::<AttributeBag>())
    }
}

pub(crate) fn is_unbound_attribute_bag(value: &Value<'_>) -> bool {
    matches!(
        value,
        Value::Object(object)
            if object
                .as_any()
                .is_some_and(|any| any.is::<AttributeBag>())
    )
}

pub(crate) fn bag_entry_len(value: &Value<'_>) -> Option<usize> {
    Bag::extract(value).map(|bag| bag.all().len())
}

pub(crate) fn check_bag_budget(
    bag: &AttributeBag,
    limits: &BagLimits,
    remaining: usize,
) -> Result<()> {
    let mut expansion = limits.expansion_limit();
    bag.meter(remaining, &mut expansion, None, Some(&limits.budget), true)
}

pub(crate) fn bind_attribute_bag<'a>(
    bag: &AttributeBag,
    limits: &BagLimits,
    remaining: usize,
) -> Result<Value<'a>> {
    let limits = limits.clone().with_work_metering();
    check_bag_budget(bag, &limits, remaining)?;
    Ok(Value::object(Bag(bag.clone(), limits)))
}

pub(crate) fn bind_attribute_bags_checked<'a>(
    value: &mut Value<'a>,
    limits: &BagLimits,
) -> Result<()> {
    bind_attribute_bags_checked_depth(value, limits, crate::value::MAX_OWNED_DATA_DEPTH)
}

fn bind_attribute_bags_checked_depth<'a>(
    value: &mut Value<'a>,
    limits: &BagLimits,
    remaining: usize,
) -> Result<()> {
    match value {
        Value::Object(object) => {
            if let Some(any) = object.as_any() {
                if let Some(bag) = any.downcast_ref::<AttributeBag>() {
                    *value = bind_attribute_bag(bag, limits, remaining)?;
                    return Ok(());
                }
                if let Some(bag) = any.downcast_ref::<Bag>() {
                    *value = bind_attribute_bag(&bag.0, limits, remaining)?;
                    return Ok(());
                }
            }
            if let Some(rebound) = crate::value::bind_static_object(object, limits) {
                *value = rebound;
            }
        }
        Value::List(items) => {
            let next = remaining
                .checked_sub(1)
                .ok_or_else(crate::value::owned_data_depth_error)?;
            for item in items {
                bind_attribute_bags_checked_depth(item, limits, next)?;
            }
        }
        Value::Map(fields) => {
            let next = remaining
                .checked_sub(1)
                .ok_or_else(crate::value::owned_data_depth_error)?;
            for item in fields.values_mut() {
                bind_attribute_bags_checked_depth(item, limits, next)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn bind_attribute_bags_infallible<'a>(value: &mut Value<'a>, limits: &BagLimits) {
    bind_attribute_bags_infallible_depth(value, limits, crate::value::MAX_OWNED_DATA_DEPTH);
}

fn bind_attribute_bags_infallible_depth<'a>(
    value: &mut Value<'a>,
    limits: &BagLimits,
    remaining: usize,
) {
    match value {
        Value::Object(object) => {
            if let Some(any) = object.as_any() {
                if let Some(bag) = any.downcast_ref::<AttributeBag>() {
                    *value = match bind_attribute_bag(bag, limits, remaining) {
                        Ok(bound) => bound,
                        Err(error) => Value::rejected_value(error),
                    };
                    return;
                }
                if let Some(bag) = any.downcast_ref::<Bag>() {
                    *value = match bind_attribute_bag(&bag.0, limits, remaining) {
                        Ok(bound) => bound,
                        Err(error) => Value::rejected_value(error),
                    };
                    return;
                }
            }
            if let Some(rebound) = crate::value::bind_static_object(object, limits) {
                *value = rebound;
            }
        }
        Value::List(items) => {
            let Some(next) = remaining.checked_sub(1) else {
                std::mem::replace(
                    value,
                    Value::rejected_value(crate::value::owned_data_depth_error()),
                )
                .discard_deep_owned();
                return;
            };
            for item in items {
                bind_attribute_bags_infallible_depth(item, limits, next);
            }
        }
        Value::Map(fields) => {
            let Some(next) = remaining.checked_sub(1) else {
                std::mem::replace(
                    value,
                    Value::rejected_value(crate::value::owned_data_depth_error()),
                )
                .discard_deep_owned();
                return;
            };
            for item in fields.values_mut() {
                bind_attribute_bags_infallible_depth(item, limits, next);
            }
        }
        _ => {}
    }
}

fn bag_html(bag: &AttributeBag, limits: &BagLimits) -> Result<String> {
    let html = bag.to_html_metered(
        limits.output_limit(),
        limits.expansion_limit(),
        limits.work_budget(),
    )?;
    limits.charge_expansion(bag.all().len())?;
    Ok(html)
}

fn bag_field<'a>(bag: &AttributeBag, limits: &BagLimits, name: &str) -> Option<Value<'a>> {
    let value = bag.get(name)?;
    let mut remaining = limits.expansion_limit();
    Some(
        match value_from_attribute_metered(
            value,
            limits,
            crate::value::MAX_OWNED_DATA_DEPTH,
            &mut remaining,
        ) {
            Ok(value) => value,
            Err(error) => Value::rejected_value(error),
        },
    )
}

fn dispatch_bag_call<'a>(
    bag: &AttributeBag,
    limits: &BagLimits,
    args: &[Value<'a>],
) -> Option<Result<Value<'a>>> {
    Some((|| {
        limits.charge_work(bag.all().len())?;
        let defaults = match args {
            [] => Attributes::new(),
            [value] => limits.converter().map(value, None)?,
            _ => return Err(fault("attribute bag invocation accepts an optional map")),
        };
        let bag = bag
            .merge(&defaults, true)
            .map_err(|error| fault(error.to_string()))?;
        bag_html(&bag, limits).map(Value::html)
    })())
}

// Single method dispatcher shared by `Bag` and `AttributeBag` so future custom bag methods
// extend one path without diverging behavior between component bags and injected top-level bags.
fn dispatch_bag_method<'a>(
    bag: &AttributeBag,
    limits: &BagLimits,
    name: &str,
    mut args: Vec<Arg<'a, '_>>,
) -> Option<Result<Value<'a>>> {
    let with_bag = |bag: AttributeBag| Value::object(Bag(bag, limits.clone()));
    let mut method = || {
        Ok(match (name, args.as_mut_slice()) {
            ("class" | "style", [Arg::Value(items)]) => {
                limits.charge_work(bag.all().len())?;
                let css = css_value(items, name == "class", limits.call_limits(), |value| {
                    limits.entries(value)
                })?;
                let defaults = [(name.to_owned(), AttributeValue::Text(css))].into();
                with_bag(
                    bag.merge(&defaults, true)
                        .map_err(|err| fault(err.to_string()))?,
                )
            }
            ("merge", []) => {
                limits.charge_work(bag.all().len())?;
                with_bag(
                    bag.merge(&Attributes::new(), true)
                        .map_err(|error| fault(error.to_string()))?,
                )
            }
            ("merge", [Arg::Value(defaults), rest @ ..]) => {
                limits.charge_work(bag.all().len())?;
                let defaults = limits.converter().map(defaults, None)?;
                let escape = match rest {
                    [] => true,
                    [Arg::Value(value)] => boolean(value)?,
                    _ => return Err(fault("merge accepts a map and an optional escape flag")),
                };
                with_bag(
                    bag.merge(&defaults, escape)
                        .map_err(|err| fault(err.to_string()))?,
                )
            }
            (
                "only"
                | "except"
                | "only_props"
                | "except_props"
                | "where_starts_with"
                | "where_doesnt_start_with"
                | "that_start_with",
                [Arg::Value(names)],
            ) => {
                if names.is_null() {
                    if matches!(name, "only" | "except" | "where_doesnt_start_with") {
                        limits.charge_work(bag.all().len())?;
                        return Ok(with_bag(bag.clone()));
                    }
                    if matches!(name, "where_starts_with" | "that_start_with") {
                        limits.charge_work(bag.all().len())?;
                        return Ok(with_bag(AttributeBag::default()));
                    }
                }
                let keys = if matches!(name, "only_props" | "except_props")
                    && (names.type_name() == "map"
                        || matches!(names, Value::Object(object) if object.is_native_map()))
                {
                    limits
                        .entries(names)?
                        .into_iter()
                        .map(|(k, v)| {
                            let k = string(&k)?;
                            limits.charge_work(1usize.saturating_add(k.len()))?;
                            if crate::attributes::is_numeric_css_key(k) {
                                let prop = string(&v)?;
                                limits.charge_work(prop.len())?;
                                Ok(prop.to_owned())
                            } else {
                                Ok(k.to_owned())
                            }
                        })
                        .collect::<Result<Vec<_>>>()?
                } else {
                    limits.keys(names)?
                };
                limits.charge_work(bag.all().len())?;
                let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
                let filtered = match name {
                    "only" => bag.only(&keys),
                    "except" => bag.except(&keys),
                    "only_props" => bag.only_props(&keys),
                    "except_props" => bag.except_props(&keys),
                    "where_starts_with" | "that_start_with" => bag.where_starts_with(&keys),
                    _ => bag.where_doesnt_start_with(&keys),
                };
                with_bag(filtered)
            }
            ("has" | "has_any" | "missing", [Arg::Value(first), rest @ ..]) => {
                if rest.is_empty() {
                    let keys = limits.keys(first)?;
                    limits.charge_work(bag.all().len())?;
                    let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
                    return Ok(Value::Bool(match name {
                        "has" => bag.has(&keys),
                        "has_any" => bag.has_any(&keys),
                        _ => bag.missing(&keys),
                    }));
                }
                let mut keys = Vec::with_capacity(1 + rest.len());
                let first = string(first)?;
                limits.charge_work(1usize.saturating_add(first.len()))?;
                keys.push(first);
                for arg in rest {
                    let Arg::Value(value) = arg else {
                        return Err(fault("expected string attribute key"));
                    };
                    let key = string(value)?;
                    limits.charge_work(1usize.saturating_add(key.len()))?;
                    keys.push(key);
                }
                limits.charge_work(bag.all().len())?;
                return Ok(Value::Bool(match name {
                    "has" => bag.has(&keys),
                    "has_any" => bag.has_any(&keys),
                    _ => bag.missing(&keys),
                }));
            }
            ("get", [Arg::Value(field), rest @ ..]) => {
                read_metered(bag.get(string(field)?), rest, limits)?
            }
            ("first", rest) => read_metered(bag.first(), rest, limits)?,
            ("offset_exists", [Arg::Value(field)]) => {
                Value::Bool(bag.offset_exists(string(field)?))
            }
            ("offset_get", [Arg::Value(field)]) => {
                read_metered(bag.offset_get(string(field)?), &mut [], limits)?
            }
            ("set_attributes", [Arg::Value(value)]) => with_bag(limits.replacement_bag(value)?),
            ("offset_set", [Arg::Value(field), Arg::Value(value)]) => {
                limits.charge_work(bag.all().len())?;
                let mut next = bag.clone();
                next.offset_set(
                    attribute_name(string(field)?)?,
                    sanitize_component_attribute(limits.converter().value(value, limits.depth)?),
                );
                with_bag(next)
            }
            ("offset_unset", [Arg::Value(field)]) => {
                limits.charge_work(bag.all().len())?;
                let mut next = bag.clone();
                next.offset_unset(string(field)?);
                with_bag(next)
            }
            ("prepends", [Arg::Value(value)]) => {
                let value = bag.prepends(limits.converter().value(value, limits.depth)?);
                if !value.depth_within(crate::value::MAX_OWNED_DATA_DEPTH) {
                    return Err(crate::library::data_depth_error());
                }
                Value::object(Prepend(value))
            }
            ("is_empty" | "is_not_empty", []) => {
                let empty = bag_html(bag, limits)?.is_empty();
                Value::Bool(empty == (name == "is_empty"))
            }
            ("to_html", []) => Value::html(bag_html(bag, limits)?),
            ("get_attributes" | "all" | "to_array" | "json_serialize" | "get_iterator", []) => {
                attributes_map_bounded(bag.all(), limits)?
            }
            ("all", [Arg::Value(keys)]) => {
                if keys.is_null() {
                    return attributes_map_bounded(bag.all(), limits);
                }
                let keys = limits.keys(keys)?;
                limits.charge_work(bag.all().len())?;
                let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
                attributes_map_bounded(&bag.all_for(&keys), limits)?
            }
            ("when" | "unless", [condition, Arg::Closure(yes), rest @ ..]) => {
                let bound = with_bag(bag.clone());
                let test = match condition {
                    Arg::Value(value) => value.clone(),
                    Arg::Closure(predicate) => predicate.call(std::slice::from_ref(&bound))?,
                };
                let callback = match (boolean(&test)? == (name == "when"), rest) {
                    (true, [] | [Arg::Closure(_)]) => Some(yes),
                    (false, [Arg::Closure(no)]) => Some(no),
                    (false, []) => None,
                    _ => {
                        return Err(fault("when and unless accept an optional fallback closure"));
                    }
                };
                if let Some(callback) = callback {
                    let value = callback.call(&[bound.clone(), test])?;
                    if !value.is_null() {
                        return Ok(value);
                    }
                }
                bound
            }
            ("filter", [Arg::Closure(callback)]) => {
                limits.charge_work(bag.all().len())?;
                if bag.all().len() > limits.expansion_limit() {
                    return Err(expansion_error());
                }
                let mut filtered = Attributes::new();
                for (field, value) in bag {
                    limits.charge_work(1 + field.len())?;
                    let mut remaining = limits.expansion_limit();
                    let arg = value_from_attribute_metered(
                        value,
                        limits,
                        crate::value::MAX_OWNED_DATA_DEPTH,
                        &mut remaining,
                    )?;
                    if boolean(&callback.call(&[arg, Value::string(field.clone())])?)? {
                        filtered.insert(field.clone(), value.clone());
                    }
                }
                with_bag(AttributeBag::new(filtered))
            }
            _ => return Err(fault(format!("invalid attribute bag method `{name}`"))),
        })
    };
    Some(method())
}

impl<'a> Object<'a> for AttributeBag {
    fn type_name(&self) -> &'static str {
        "attribute bag"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn display(&self) -> Result<String> {
        bag_html(self, &BagLimits::default())
    }

    fn is_trusted_html(&self) -> bool {
        true
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonValue::json_kind(self)
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        bag_field(self, &BagLimits::default(), name)
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        let limits = BagLimits::default();
        if let Err(error) = check_bag_budget(self, &limits, crate::value::MAX_OWNED_DATA_DEPTH) {
            return Some(Err(error));
        }
        dispatch_bag_call(self, &limits, args)
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        let limits = BagLimits::default();
        if let Err(error) = check_bag_budget(self, &limits, crate::value::MAX_OWNED_DATA_DEPTH) {
            return Some(Err(error));
        }
        dispatch_bag_method(self, &limits, name, args)
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        let bag_limits = BagLimits::from_call_limits(limits);
        if let Err(error) = check_bag_budget(self, &bag_limits, crate::value::MAX_OWNED_DATA_DEPTH)
        {
            return Some(Err(error));
        }
        dispatch_bag_method(self, &bag_limits, name, args)
    }
}

#[derive(Debug)]
struct Prepend(AttributeValue);

impl Object<'_> for Prepend {
    fn type_name(&self) -> &'static str {
        "prepended attribute"
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

impl<'a> Object<'a> for Bag {
    fn type_name(&self) -> &'static str {
        "attribute bag"
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn display(&self) -> Result<String> {
        bag_html(&self.0, &self.1)
    }
    fn is_trusted_html(&self) -> bool {
        true
    }
    fn json_kind(&self) -> JsonKind<'_> {
        JsonValue::json_kind(&self.0)
    }
    fn field(&self, name: &str) -> Option<Value<'a>> {
        bag_field(&self.0, &self.1, name)
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        dispatch_bag_call(&self.0, &self.1, args)
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        dispatch_bag_method(&self.0, &self.1, name, args)
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        _limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        dispatch_bag_method(&self.0, &self.1, name, args)
    }
}

fn read_metered<'a>(
    value: Option<&AttributeValue>,
    args: &mut [Arg<'a, '_>],
    limits: &BagLimits,
) -> Result<Value<'a>> {
    match (value, args) {
        (Some(value), [] | [_]) => {
            let mut remaining = limits.expansion_limit();
            value_from_attribute_metered(
                value,
                limits,
                crate::value::MAX_OWNED_DATA_DEPTH,
                &mut remaining,
            )
        }
        (None, []) => Ok(Value::Null),
        (None, [Arg::Value(value)]) => Ok(value.clone()),
        (None, [Arg::Closure(fallback)]) => fallback.call(&[]),
        _ => Err(fault("expected an optional default value")),
    }
}

fn attributes_map_bounded<'a>(values: &Attributes, limits: &BagLimits) -> Result<Value<'a>> {
    let mut remaining = limits.expansion_limit();
    attributes_map_depth(
        values,
        limits,
        crate::value::MAX_OWNED_DATA_DEPTH,
        &mut remaining,
    )
}

fn attributes_map_depth<'a>(
    values: &Attributes,
    limits: &BagLimits,
    depth: usize,
    remaining: &mut usize,
) -> Result<Value<'a>> {
    *remaining = remaining
        .checked_sub(values.len())
        .ok_or_else(expansion_error)?;
    limits.charge_expansion(values.len())?;
    let mut map = crate::value::ValueMap::with_capacity(values.len());
    for (key, value) in values {
        limits.charge_work(1 + key.len())?;
        map.insert(
            key.clone(),
            value_from_attribute_metered(value, limits, depth, remaining)?,
        );
    }
    Ok(Value::Map(map))
}

fn value_from_attribute_metered<'a>(
    value: &AttributeValue,
    limits: &BagLimits,
    depth: usize,
    remaining: &mut usize,
) -> Result<Value<'a>> {
    Ok(match value {
        AttributeValue::Null => Value::Null,
        AttributeValue::Bool(value) => Value::Bool(*value),
        AttributeValue::Integer(value) => Value::Int(*value),
        AttributeValue::Float(value) => Value::Float(*value),
        AttributeValue::Text(value)
        | AttributeValue::Stringable(value)
        | AttributeValue::Escapable { text: value, .. } => {
            limits.charge_work(value.len())?;
            Value::string(value.clone())
        }
        AttributeValue::Html(value) => {
            limits.charge_work(value.len())?;
            Value::html(value.clone())
        }
        AttributeValue::Prepended(_) => {
            if !value.depth_within(depth) {
                return Err(crate::value::owned_data_depth_error());
            }
            crate::attributes::meter_attribute_value(
                value,
                depth,
                remaining,
                None,
                limits.work_budget(),
                true,
            )?;
            Value::object(Prepend(value.clone()))
        }
        AttributeValue::Array(values) => {
            let next_depth = depth
                .checked_sub(1)
                .ok_or_else(crate::value::owned_data_depth_error)?;
            attributes_map_depth(values, limits, next_depth, remaining)?
        }
    })
}

pub(super) fn attribute_name(name: &str) -> Result<&str> {
    validate_name(name).map_err(|error| fault(error.to_string()))?;
    Ok(name)
}

#[derive(Clone, Debug)]
pub(crate) struct BagLimits {
    expansion: usize,
    depth: usize,
    budget: RenderBudget,
    shared_budget: bool,
    meter_work: bool,
}

impl Default for BagLimits {
    fn default() -> Self {
        let limits = crate::engine::Limits::default();
        Self {
            expansion: limits.expansion,
            depth: limits.depth.min(crate::value::MAX_OWNED_DATA_DEPTH),
            budget: RenderBudget::new(limits),
            shared_budget: false,
            meter_work: true,
        }
    }
}

impl BagLimits {
    pub(crate) fn new(eval: &Eval<'_, '_>) -> Self {
        let limits = eval.call_limits();
        Self {
            expansion: limits.expansion,
            depth: limits.depth.min(crate::value::MAX_OWNED_DATA_DEPTH),
            budget: eval.budget().clone(),
            shared_budget: eval.has_shared_budget(),
            meter_work: false,
        }
    }

    pub(crate) fn call_limits(&self) -> crate::library::CallLimits<'_> {
        crate::library::CallLimits {
            output: self.budget.remaining_output(),
            expansion: self.expansion,
            depth: self.depth,
            work: self.meter_work.then_some(&self.budget),
            shared_budget: self.shared_budget,
        }
    }

    pub(crate) fn with_work_metering(mut self) -> Self {
        self.meter_work = true;
        self
    }

    pub(crate) fn from_budget(budget: &RenderBudget, shared_budget: bool) -> Self {
        let limits = budget.limits();
        Self {
            expansion: limits.expansion,
            depth: limits.depth.min(crate::value::MAX_OWNED_DATA_DEPTH),
            budget: budget.clone(),
            shared_budget,
            meter_work: true,
        }
    }

    pub(crate) fn from_call_limits(limits: crate::library::CallLimits<'_>) -> Self {
        let (budget, shared_budget) = match limits.work {
            Some(budget) => (budget.clone(), limits.shared_budget),
            None => (
                RenderBudget::new(crate::engine::Limits {
                    output: limits.output,
                    expansion: limits.expansion,
                    depth: limits.depth,
                    ..crate::engine::Limits::default()
                }),
                false,
            ),
        };
        Self {
            expansion: limits.expansion,
            depth: limits.depth.min(crate::value::MAX_OWNED_DATA_DEPTH),
            budget,
            shared_budget,
            meter_work: true,
        }
    }

    fn charge_work(&self, amount: usize) -> Result<()> {
        if self.meter_work {
            self.budget.charge_work(amount)?;
        }
        Ok(())
    }

    fn work_budget(&self) -> Option<&RenderBudget> {
        self.meter_work.then_some(&self.budget)
    }

    pub(crate) fn as_call_limits(&self) -> crate::library::CallLimits<'_> {
        crate::library::CallLimits {
            output: self.output_limit(),
            expansion: self.expansion_limit(),
            depth: self.depth,
            work: Some(&self.budget),
            shared_budget: self.shared_budget,
        }
    }

    fn expansion_limit(&self) -> usize {
        if self.shared_budget {
            self.budget.remaining_expansion()
        } else {
            self.expansion
        }
    }

    fn charge_expansion(&self, entries: usize) -> Result<()> {
        if self.shared_budget {
            self.budget.charge_expansion(entries)?;
        }
        Ok(())
    }

    fn entries<'a>(&self, value: &Value<'a>) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        let entries = value.entries(self.expansion_limit())?;
        self.charge_expansion(entries.len())?;
        Ok(entries)
    }

    fn output_limit(&self) -> usize {
        self.budget.remaining_output()
    }

    fn keys(&self, value: &Value<'_>) -> Result<Vec<String>> {
        if let Some(key) = value.as_str() {
            return Ok(vec![key.to_owned()]);
        }
        self.entries(value)?
            .into_iter()
            .map(|(_, key)| string(&key).map(str::to_owned))
            .collect()
    }

    pub(super) fn converter(&self) -> AttributeConverter<'_> {
        AttributeConverter {
            limits: self,
            remaining: self.expansion_limit(),
            bytes: self.output_limit(),
        }
    }

    pub(super) fn value(&self, value: &Value<'_>) -> Result<AttributeValue> {
        self.converter().value(value, self.depth)
    }

    pub(super) fn replacement_bag(&self, value: &Value<'_>) -> Result<AttributeBag> {
        if let Some(bag) = Bag::extract(value) {
            return Ok(bag.clone());
        }
        let parent = value.field("attributes");
        if let Some(error) = parent.as_ref().and_then(Value::rejected_owned_error) {
            return Err(error);
        }
        let parent = parent.as_ref().and_then(Bag::extract);
        let attributes = self
            .converter()
            .map(value, parent.map(|_| "attributes"))?
            .into_iter()
            .map(|(name, value)| (name, sanitize_component_attribute(value)))
            .collect();
        if let Some(parent) = parent {
            parent
                .merge(&attributes, false)
                .map_err(|error| fault(error.to_string()))
        } else {
            Ok(AttributeBag::new(attributes))
        }
    }
}

pub(super) struct AttributeConverter<'l> {
    limits: &'l BagLimits,
    remaining: usize,
    bytes: usize,
}

impl AttributeConverter<'_> {
    fn map(&mut self, value: &Value<'_>, skip: Option<&str>) -> Result<Attributes> {
        let is_attr_map = matches!(value.type_name(), "map" | "list")
            || matches!(
                value,
                Value::Object(object)
                    if object.is_native_map() || object.native_seq_len().is_some()
            );
        if !is_attr_map {
            return Err(fault("expected an attribute map"));
        }
        self.array(value, self.limits.depth, true, skip)
    }

    fn value(&mut self, value: &Value<'_>, depth: usize) -> Result<AttributeValue> {
        if let Some(text) = value.as_str() {
            self.charge_bytes(text.len())?;
            return Ok(AttributeValue::Text(text.to_owned()));
        }
        if let Value::Html(text) = value {
            self.charge_bytes(text.len())?;
            return Ok(AttributeValue::Html(text.to_string()));
        }
        if matches!(
            value,
            Value::List(_)
                | Value::Map(_)
                | Value::Json(serde_json::Value::Object(_) | serde_json::Value::Array(_))
        ) {
            return Ok(AttributeValue::Array(
                self.array(value, depth, false, None)?,
            ));
        }
        Ok(match value.scalar() {
            Value::Null => AttributeValue::Null,
            Value::Bool(value) => AttributeValue::Bool(value),
            Value::Int(value) => AttributeValue::Integer(value),
            Value::Float(value) => AttributeValue::Float(value),
            Value::Str(value) => {
                self.charge_bytes(value.len())?;
                AttributeValue::Text(value.into_owned())
            }
            Value::Html(value) => {
                self.charge_bytes(value.len())?;
                AttributeValue::Html(value.into_owned())
            }
            Value::Object(ref object) => {
                if let Some(value) = object
                    .as_any()
                    .and_then(|obj| obj.downcast_ref::<Prepend>())
                {
                    if !value.0.depth_within(depth) {
                        return Err(crate::library::data_depth_error());
                    }
                    value.0.clone()
                } else if !object.is_trusted_html()
                    && matches!(object.json_kind(), JsonKind::Object(_) | JsonKind::Array(_))
                {
                    AttributeValue::Array(self.array(value, depth, false, None)?)
                } else {
                    #[cfg(feature = "format")]
                    let text = if value.php_collection().is_some() {
                        value.display_with_limits(self.limits.call_limits())?
                    } else {
                        object.display()?
                    };
                    #[cfg(not(feature = "format"))]
                    let text = object.display()?;
                    self.charge_bytes(text.len())?;
                    if object.is_trusted_html() {
                        AttributeValue::Html(text)
                    } else {
                        AttributeValue::Stringable(text)
                    }
                }
            }
            _ => AttributeValue::Array(self.array(value, depth, false, None)?),
        })
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or_else(|| LimitDiagnostic::AttributeConversion.error(None))?;
        Ok(())
    }

    fn array(
        &mut self,
        value: &Value<'_>,
        depth: usize,
        validate_names: bool,
        skip: Option<&str>,
    ) -> Result<Attributes> {
        let depth = depth
            .checked_sub(1)
            .ok_or_else(crate::library::data_depth_error)?;
        let entries = value.entries(self.remaining.min(self.limits.expansion_limit()))?;
        self.remaining = self
            .remaining
            .checked_sub(entries.len())
            .ok_or_else(expansion_error)?;
        self.limits.charge_expansion(entries.len())?;
        let mut attributes = Attributes::with_capacity(entries.len());
        for (name, value) in entries {
            let name = key(&name)?;
            self.charge_bytes(name.len())?;
            if skip == Some(&name) {
                continue;
            }
            if validate_names {
                attribute_name(&name)?;
            }
            attributes.insert(name, self.value(&value, depth)?);
        }
        Ok(attributes)
    }
}

pub(super) fn value_from_attribute<'a>(value: &AttributeValue) -> Value<'a> {
    match value {
        AttributeValue::Null => Value::Null,
        AttributeValue::Bool(value) => Value::Bool(*value),
        AttributeValue::Integer(value) => Value::Int(*value),
        AttributeValue::Float(value) => Value::Float(*value),
        AttributeValue::Text(value)
        | AttributeValue::Stringable(value)
        | AttributeValue::Escapable { text: value, .. } => Value::string(value.clone()),
        AttributeValue::Html(value) => Value::html(value.clone()),
        AttributeValue::Prepended(_) => Value::object(Prepend(value.clone())),
        AttributeValue::Array(values) => Value::Map(
            values
                .iter()
                .map(|(key, value)| (key.clone(), value_from_attribute(value)))
                .collect(),
        ),
    }
}
