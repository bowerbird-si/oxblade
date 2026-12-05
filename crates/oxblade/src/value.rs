//! Runtime value representations. Evaluation lives in the evaluator.

use indexmap::IndexMap;
use std::{borrow::Cow, fmt::Debug, rc::Rc};

/// Insertion-ordered engine map with string keys.
pub type ValueMap<'a> = IndexMap<String, Value<'a>>;

/// A per-render engine object such as a slot, closure, date or attribute bag.
pub trait Object<'a>: Debug {
    /// Stable engine type name used in diagnostics and dispatch.
    fn type_name(&self) -> &'static str;

    /// Exposes a static object for native downcasting when supported.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// Borrows the value represented by a transparent display wrapper, if present.
    fn underlying(&self) -> Option<&Value<'a>> {
        None
    }

    /// Reads an exposed named field.
    fn field(&self, _name: &str) -> Option<Value<'a>> {
        None
    }

    /// Calls an exposed method.
    fn method(
        &self,
        _name: &str,
        _args: Vec<Arg<'a, '_>>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        None
    }

    /// Dispatches a method with the active limits available to delegating engine objects.
    #[doc(hidden)]
    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        _limits: crate::library::CallLimits<'_>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        self.method(name, args)
    }

    /// Calls a callable object, if applicable.
    fn call(&self, _args: &[Value<'a>]) -> Option<crate::error::Result<Value<'a>>> {
        None
    }

    /// Indicates whether this object can be passed as a closure.
    fn is_callable(&self) -> bool {
        false
    }

    /// Returns the printable representation, if supported.
    fn display(&self) -> crate::error::Result<String> {
        Err(crate::error::Error::new(
            crate::error::ErrorKind::Render,
            format!("{} cannot be printed", self.type_name()),
            None,
        ))
    }

    /// Borrows the printable representation when it is already stored as text.
    ///
    /// If supplied, this must match the text returned by `display`.
    fn display_text(&self) -> Option<&str> {
        None
    }

    /// Indicates that the object's printable representation is trusted HTML.
    fn is_trusted_html(&self) -> bool {
        false
    }

    /// Expands an iterable object up to the supplied element limit.
    fn entries(&self, _limit: usize) -> crate::error::Result<Vec<(Value<'a>, Value<'a>)>> {
        Err(crate::error::Error::new(
            crate::error::ErrorKind::Render,
            format!("cannot iterate {}", self.type_name()),
            None,
        ))
    }

    /// Borrows the object's JSON representation.
    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        crate::encode::JsonKind::Null
    }
}

/// A value in one render. JSON inputs and strings may borrow the caller's data.
#[derive(Clone, Debug)]
pub enum Value<'a> {
    /// Missing or null.
    Null,
    /// Boolean.
    Bool(bool),
    /// Signed 64-bit integer.
    Int(i64),
    /// 64-bit float.
    Float(f64),
    /// A plain string requiring escaping in an escaped echo.
    Str(Cow<'a, str>),
    /// Trusted HTML.
    Html(Cow<'a, str>),
    /// Borrowed view data.
    Json(&'a serde_json::Value),
    /// A sequence of values.
    List(Vec<Value<'a>>),
    /// An insertion-ordered map.
    Map(ValueMap<'a>),
    /// A render-local engine object.
    Object(Rc<dyn Object<'a> + 'a>),
}

impl<'a> Value<'a> {
    /// Constructs a plain string.
    pub fn string(text: impl Into<Cow<'a, str>>) -> Self {
        Self::Str(text.into())
    }

    /// Constructs explicitly trusted HTML.
    pub fn html(text: impl Into<Cow<'a, str>>) -> Self {
        Self::Html(text.into())
    }

    /// Wraps an engine object for shared ownership during the render.
    pub fn object(object: impl Object<'a> + 'a) -> Self {
        Self::Object(Rc::new(object))
    }
}

pub(crate) fn owned_data_depth_error() -> crate::error::Error {
    crate::error::Error::new(
        crate::error::ErrorKind::Limit,
        "owned render data depth limit exceeded",
        None,
    )
}

impl Value<'_> {
    pub(crate) fn owned_depth_within(&self, remaining: usize) -> bool {
        match self {
            Self::List(items) => {
                remaining > 0
                    && items
                        .iter()
                        .all(|value| value.owned_depth_within(remaining - 1))
            }
            Self::Map(fields) => {
                remaining > 0
                    && fields
                        .values()
                        .all(|value| value.owned_depth_within(remaining - 1))
            }
            _ => true,
        }
    }

    pub(crate) fn charge_copy(
        &self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<()> {
        self.charge_owned_walk(budget, MAX_OWNED_DATA_DEPTH, true)
    }

    pub(crate) fn check_owned_work(
        &self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<()> {
        self.charge_owned_walk(budget, MAX_OWNED_DATA_DEPTH, false)
    }

    fn charge_owned_walk(
        &self,
        budget: &crate::engine::RenderBudget,
        remaining: usize,
        copying: bool,
    ) -> crate::error::Result<()> {
        use std::borrow::Cow::Owned;

        budget.charge_work(1)?;
        match self {
            Self::List(items) => {
                let depth = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for value in items {
                    value.charge_owned_walk(budget, depth, copying)?;
                }
            }
            Self::Map(fields) => {
                let depth = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for (key, value) in fields {
                    if copying {
                        budget.charge_work(key.len())?;
                    }
                    value.charge_owned_walk(budget, depth, copying)?;
                }
            }
            Self::Str(Owned(text)) | Self::Html(Owned(text)) if copying => {
                budget.charge_work(text.len())?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn charge_entries_work(
        &self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<()> {
        match self {
            Self::List(_) | Self::Map(_) => self.charge_copy(budget),
            Self::Json(serde_json::Value::Object(fields)) => {
                budget.charge_work(fields.len())?;
                for key in fields.keys() {
                    budget.charge_work(key.len())?;
                }
                Ok(())
            }
            Self::Json(serde_json::Value::Array(items)) => budget.charge_work(items.len()),
            _ => Ok(()),
        }
    }

    pub(crate) fn discard_deep_owned(self) {
        let mut pending = vec![self];
        while let Some(value) = pending.pop() {
            match value {
                Self::List(items) => pending.extend(items),
                Self::Map(fields) => pending.extend(fields.into_values()),
                _ => {}
            }
        }
    }
}

pub(crate) const MAX_OWNED_DATA_DEPTH: usize = 128;

#[derive(Debug)]
struct RejectedOwnedData;

impl Object<'_> for RejectedOwnedData {
    fn type_name(&self) -> &'static str {
        "rejected owned render data"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn display(&self) -> crate::error::Result<String> {
        Err(owned_data_depth_error())
    }
}

impl<'a> Value<'a> {
    pub(crate) fn is_rejected_owned_data(&self) -> bool {
        matches!(self, Self::Object(object) if object.as_any().is_some_and(|object| object.is::<RejectedOwnedData>()))
    }

    pub(crate) fn reject_if_too_deep(&mut self) {
        if !self.owned_depth_within(MAX_OWNED_DATA_DEPTH) {
            std::mem::replace(self, Self::object(RejectedOwnedData)).discard_deep_owned();
        }
    }

    pub(crate) fn clone_with_depth_bound(&self) -> Self {
        if self.owned_depth_within(MAX_OWNED_DATA_DEPTH) {
            self.clone()
        } else {
            Self::object(RejectedOwnedData)
        }
    }
}

pub(crate) fn check_owned_layer(layer: ValueMap<'_>) -> crate::error::Result<ValueMap<'_>> {
    if layer
        .values()
        .all(|value| value.owned_depth_within(MAX_OWNED_DATA_DEPTH))
    {
        return Ok(layer);
    }
    Value::Map(layer).discard_deep_owned();
    Err(owned_data_depth_error())
}

pub(crate) fn bound_owned_layer(layer: &mut ValueMap<'_>) {
    layer.values_mut().for_each(Value::reject_if_too_deep);
}

pub(crate) fn bounded_owned_layers<'a>(
    layers: impl IntoIterator<Item = ValueMap<'a>>,
) -> impl Iterator<Item = ValueMap<'a>> {
    let mut layers = layers.into_iter();
    let mut first = layers.next();
    if let Some(first) = &mut first {
        bound_owned_layer(first);
    }
    let rest = layers
        .map(|mut layer| {
            bound_owned_layer(&mut layer);
            layer
        })
        .collect::<Vec<_>>();
    first.into_iter().chain(rest)
}

/// A render-local callable accepted by library functions and methods.
pub trait Callable<'a> {
    /// Invokes this callable with positional values.
    fn call(&mut self, args: &[Value<'a>]) -> crate::error::Result<Value<'a>>;
}

/// One operand supplied to library dispatch.
pub enum Arg<'a, 'c> {
    /// An ordinary runtime value.
    Value(Value<'a>),
    /// A callable borrowed for the duration of dispatch.
    Closure(&'c mut dyn Callable<'a>),
}

impl<'a> Value<'a> {
    /// Borrows JSON scalars in their native runtime representation.
    pub fn scalar(&self) -> Self {
        match self {
            Self::Json(serde_json::Value::Null) => Self::Null,
            Self::Json(serde_json::Value::Bool(value)) => Self::Bool(*value),
            Self::Json(serde_json::Value::Number(value)) => value.as_i64().map_or_else(
                || Self::Float(value.as_f64().unwrap_or(f64::INFINITY)),
                Self::Int,
            ),
            Self::Json(serde_json::Value::String(value)) => Self::string(value.as_str()),
            Self::Object(object) => object
                .underlying()
                .map_or_else(|| self.clone(), Self::scalar),
            value => value.clone(),
        }
    }

    /// Reports the runtime type used by diagnostics.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null | Self::Json(serde_json::Value::Null) => "None",
            Self::Bool(_) | Self::Json(serde_json::Value::Bool(_)) => "bool",
            Self::Int(_) => "i64",
            Self::Float(_) => "f64",
            Self::Str(_) | Self::Json(serde_json::Value::String(_)) => "string",
            Self::Html(_) => "HTML",
            Self::List(_) | Self::Json(serde_json::Value::Array(_)) => "list",
            Self::Map(_) | Self::Json(serde_json::Value::Object(_)) => "map",
            Self::Object(object) => object.type_name(),
            Self::Json(serde_json::Value::Number(number)) if number.is_i64() => "i64",
            Self::Json(serde_json::Value::Number(_)) => "f64",
        }
    }

    /// Returns whether this value represents an absent value.
    pub fn is_null(&self) -> bool {
        match self {
            Self::Object(object) => object.underlying().is_some_and(Self::is_null),
            value => matches!(value, Self::Null | Self::Json(serde_json::Value::Null)),
        }
    }

    /// Returns a string slice only for plain strings.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(value) => Some(value),
            Self::Json(value) => value.as_str(),
            Self::Object(object) => object.underlying()?.as_str(),
            _ => None,
        }
    }

    /// Looks up a named field while preserving borrowed JSON.
    pub fn field(&self, name: &str) -> Option<Self> {
        match self {
            Self::Map(fields) => fields.get(name).cloned(),
            Self::Json(serde_json::Value::Object(fields)) => fields.get(name).map(Self::Json),
            Self::Object(object) => object.field(name),
            _ => None,
        }
    }

    /// Formats a scalar or printable object without escaping it.
    pub fn display(&self) -> crate::error::Result<String> {
        Ok(match self {
            Self::Str(value) | Self::Html(value) => value.to_string(),
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::Null => String::new(),
            Self::Json(value) if !value.is_array() && !value.is_object() => {
                return self.scalar().display();
            }
            Self::Object(object) => return object.display(),
            _ => {
                return Err(crate::error::Error::new(
                    crate::error::ErrorKind::Render,
                    format!("{} cannot be printed", self.type_name()),
                    None,
                ));
            }
        })
    }

    /// Returns whether echoing the value bypasses escaping.
    pub fn is_trusted_html(&self) -> bool {
        match self {
            Self::Html(_) => true,
            Self::Object(object) => object.is_trusted_html(),
            _ => false,
        }
    }

    /// Iterates a list, map or iterable object as key-value pairs.
    pub fn entries(&self, limit: usize) -> crate::error::Result<Vec<(Self, Self)>> {
        let size = match self {
            Self::List(values) => values.len(),
            Self::Map(values) => values.len(),
            Self::Json(serde_json::Value::Array(values)) => values.len(),
            Self::Json(serde_json::Value::Object(values)) => values.len(),
            Self::Object(object) => return object.entries(limit),
            _ => {
                return Err(crate::error::Error::new(
                    crate::error::ErrorKind::Render,
                    format!("cannot iterate {}", self.type_name()),
                    None,
                ));
            }
        };
        if size > limit {
            return Err(expansion_error());
        }
        let indexed = |(index, value)| (Self::Int(index as i64), value);
        Ok(match self {
            Self::List(values) => values.iter().cloned().enumerate().map(indexed).collect(),
            Self::Map(values) => values
                .iter()
                .map(|(key, value)| (Self::string(key.clone()), value.clone()))
                .collect(),
            Self::Json(serde_json::Value::Array(values)) => values
                .iter()
                .map(Self::Json)
                .enumerate()
                .map(indexed)
                .collect(),
            Self::Json(serde_json::Value::Object(values)) => values
                .iter()
                .map(|(key, value)| (Self::string(key.as_str()), Self::Json(value)))
                .collect(),
            _ => Vec::new(),
        })
    }
}

pub(crate) fn expansion_error() -> crate::error::Error {
    crate::error::Error::new(
        crate::error::ErrorKind::Limit,
        "collection expansion limit exceeded",
        None,
    )
}

impl crate::encode::JsonValue for Value<'_> {
    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        use crate::encode::{ArrayKey, JsonKind, JsonValue};
        match self {
            Self::Null => JsonKind::Null,
            Self::Bool(value) => JsonKind::Bool(*value),
            Self::Int(value) => JsonKind::Integer(*value),
            Self::Float(value) => JsonKind::Float(*value),
            Self::Str(value) | Self::Html(value) => JsonKind::String(value.as_bytes()),
            Self::Json(value) => value.json_kind(),
            Self::List(values) => {
                JsonKind::Array(Box::new(values.iter().zip(0..).map(|(value, index)| {
                    (ArrayKey::Integer(index), value as &dyn JsonValue)
                })))
            }
            Self::Map(values) => {
                JsonKind::Array(Box::new(values.iter().map(|(key, value)| {
                    (ArrayKey::from(key.as_str()), value as &dyn JsonValue)
                })))
            }
            Self::Object(object) => object.json_kind(),
        }
    }
}
