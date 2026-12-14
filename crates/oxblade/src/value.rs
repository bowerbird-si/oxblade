//! Runtime value representations. Evaluation lives in the evaluator.
//!
//! ```
//! use oxblade::{
//!     engine::Environment,
//!     loader::MemoryLoader,
//!     value::{Value, ValueMap},
//! };
//!
//! let views = MemoryLoader::new().view("card", "{{ title }} ({{ count }})");
//! let env = Environment::builder(views).build();
//!
//! let title = String::from("Guides");
//! let mut data = ValueMap::new();
//! data.insert("title".into(), Value::borrowed(&title));
//! data.insert("count".into(), Value::Int(12));
//!
//! assert_eq!(env.render("card", data)?, "Guides (12)");
//! # Ok::<(), oxblade::error::Error>(())
//! ```

use crate::error::LimitDiagnostic;
use indexmap::IndexMap;
use std::{borrow::Cow, fmt::Debug, rc::Rc};

/// Insertion-ordered engine map with string keys.
pub type ValueMap<'a> = IndexMap<String, Value<'a>>;

/// Materialized entries for JSON encoding of borrowed native containers.
#[doc(hidden)]
pub type NativeJsonEntries<'a> = (bool, Vec<(crate::encode::OwnedArrayKey, Value<'a>)>);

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

    /// Calls a callable object, handing over the render an engine closure needs.
    ///
    /// Only closures written in a template use the host: they keep none of their own and take
    /// the one of the call they run in. Other objects get [`Self::call`].
    #[doc(hidden)]
    fn call_in(
        &self,
        args: &[Value<'a>],
        _host: Option<&Rc<dyn crate::closures::ClosureHost<'a> + '_>>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        self.call(args)
    }

    /// The template closure this object is, when the engine created it.
    #[doc(hidden)]
    fn template_closure(&self) -> Option<&crate::closures::TemplateClosure<'a>> {
        None
    }

    /// The render-local PHP collection handle this object is, when created by `php::collect`.
    #[cfg(feature = "format")]
    #[doc(hidden)]
    fn php_collection(&self) -> Option<&crate::formatting::php_migration::PhpCollection<'a>> {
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

    /// Reports a deferred serialization or limit failure when projecting this object to JSON.
    #[doc(hidden)]
    fn json_error(&self) -> Option<crate::error::Error> {
        None
    }

    /// Length of a borrowed native sequence when this object behaves like a list.
    #[doc(hidden)]
    fn native_seq_len(&self) -> Option<usize> {
        None
    }

    /// Borrows element `index` of a native sequence without materializing all elements.
    #[doc(hidden)]
    fn native_seq_get(&self, _index: usize) -> Option<Value<'a>> {
        None
    }

    /// Direct field read on element `index` of a native sequence of structs, avoiding
    /// intermediate object wrappers in hot loops.
    #[doc(hidden)]
    fn native_seq_field(&self, _index: usize, _field: &str) -> Option<Value<'a>> {
        None
    }

    /// Visible entry count of element `index` in a native sequence, if known in O(1).
    #[doc(hidden)]
    fn native_seq_item_len(&self, _index: usize) -> Option<usize> {
        None
    }

    /// Returns whether this object behaves as a borrowed native map or struct in O(1).
    #[doc(hidden)]
    fn is_native_map(&self) -> bool {
        false
    }

    /// Length of a borrowed native map or struct when this object behaves like a map.
    #[doc(hidden)]
    fn native_map_len(&self) -> Option<usize> {
        None
    }

    /// Borrows the first or last value of a native map in O(1) when supported.
    #[doc(hidden)]
    fn native_map_endpoint(&self, _last: bool) -> Option<Value<'a>> {
        None
    }

    /// Available field names for missing-field diagnostics on native structs and maps.
    #[doc(hidden)]
    fn native_field_names(&self) -> Option<Vec<Cow<'_, str>>> {
        None
    }

    /// Materializes entries for JSON encoding when this object represents a borrowed
    /// native sequence, struct, or map.
    #[doc(hidden)]
    fn native_json_entries(
        &self,
        _max_entries: usize,
        _max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, crate::encode::EncodeError>> {
        None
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

    /// Constructs trusted HTML that replays deferred structural markers when
    /// echoed directly into a marked response.
    ///
    /// In clean value renders, expressions, string operations, JSON encoding,
    /// and diagnostics, this behaves like [`Value::html`] over the clean HTML;
    /// marker sites never enter template-visible strings.
    pub fn marked_html(html: crate::extend::MarkedHtml) -> Self {
        crate::render::marked::marked_html_value(html)
    }

    /// Wraps an engine object for shared ownership during the render.
    pub fn object(object: impl Object<'a> + 'a) -> Self {
        Self::Object(Rc::new(object))
    }

    /// Borrows a [`crate::TemplateData`] Rust value directly without `serde_json` materialization.
    #[inline]
    pub fn borrowed<T: crate::TemplateData + ?Sized>(value: &'a T) -> Self {
        value.to_template_value()
    }

    /// Builds a top-level [`ValueMap`] from a [`crate::TemplateData`] struct or map without
    /// serializing nested fields.
    #[inline]
    pub fn borrowed_map<T: crate::TemplateData + ?Sized>(
        value: &'a T,
    ) -> crate::error::Result<ValueMap<'a>> {
        crate::native::to_value_map(value)
    }
}

pub(crate) fn owned_data_depth_error() -> crate::error::Error {
    LimitDiagnostic::OwnedDataDepth.error(None)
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
            Self::Object(object) => {
                if let Some(any) = object.as_any() {
                    if let Some(bag) = any.downcast_ref::<crate::attributes::AttributeBag>() {
                        return bag.depth_within(remaining);
                    }
                    if let Some(bag) = any.downcast_ref::<crate::render::components::Bag>() {
                        return bag.0.depth_within(remaining);
                    }
                }
                true
            }
            _ => true,
        }
    }

    fn check_owned_untracked(&self, remaining: usize) -> crate::error::Result<()> {
        match self {
            Self::List(items) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for item in items {
                    item.check_owned_untracked(next)?;
                }
                Ok(())
            }
            Self::Map(fields) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for value in fields.values() {
                    value.check_owned_untracked(next)?;
                }
                Ok(())
            }
            Self::Object(object) => {
                if let Some(any) = object.as_any() {
                    if let Some(rejected) = any.downcast_ref::<RejectedOwnedData>() {
                        return Err(rejected.0.clone());
                    }
                    if let Some(bag) = any.downcast_ref::<crate::attributes::AttributeBag>()
                        && !bag.depth_within(remaining)
                    {
                        return Err(owned_data_depth_error());
                    }
                    if let Some(bag) = any.downcast_ref::<crate::render::components::Bag>()
                        && !bag.0.depth_within(remaining)
                    {
                        return Err(owned_data_depth_error());
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn charge_copy(
        &self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<()> {
        if !budget.has_work_limit() {
            return self.check_owned_untracked(MAX_OWNED_DATA_DEPTH);
        }
        self.charge_owned_walk(budget, MAX_OWNED_DATA_DEPTH, true)
    }

    pub(crate) fn check_owned_work(
        &self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<()> {
        if !budget.has_work_limit() {
            return self.check_owned_untracked(MAX_OWNED_DATA_DEPTH);
        }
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
            Self::Object(object) => {
                if let Some(any) = object.as_any() {
                    if let Some(rejected) = any.downcast_ref::<RejectedOwnedData>() {
                        return Err(rejected.0.clone());
                    }
                    if copying
                        && let Some(marked) =
                            any.downcast_ref::<crate::render::marked::MarkedHtmlObject>()
                    {
                        budget.charge_work(marked.clean_str().len())?;
                    }
                    let bag = any
                        .downcast_ref::<crate::attributes::AttributeBag>()
                        .or_else(|| {
                            any.downcast_ref::<crate::render::components::Bag>()
                                .map(|bag| &bag.0)
                        });
                    if let Some(bag) = bag
                        && !bag.depth_within(remaining)
                    {
                        return Err(owned_data_depth_error());
                    }
                }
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
                if !budget.has_work_limit() {
                    return Ok(());
                }
                budget.charge_work(fields.len())?;
                for key in fields.keys() {
                    budget.charge_work(key.len())?;
                }
                Ok(())
            }
            Self::Json(serde_json::Value::Array(items)) => budget.charge_work(items.len()),
            #[cfg(feature = "format")]
            Self::Object(object) if object.php_collection().is_some() => {
                if let Some(handle) = object.php_collection() {
                    handle.charge_entries_work(budget)?;
                }
                Ok(())
            }
            Self::Object(object) => {
                if let Some(len) = object.native_seq_len() {
                    return budget.charge_work(len);
                }
                if let Some(len) = object.native_map_len() {
                    if !budget.has_work_limit() {
                        return Ok(());
                    }
                    budget.charge_work(len)?;
                    if let Some(names) = object.native_field_names() {
                        for name in names {
                            budget.charge_work(name.len())?;
                        }
                    }
                }
                Ok(())
            }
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
struct RejectedOwnedData(crate::error::Error);

impl<'a> Object<'a> for RejectedOwnedData {
    fn type_name(&self) -> &'static str {
        "rejected owned render data"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn field(&self, _name: &str) -> Option<Value<'a>> {
        Some(Value::rejected_value(self.0.clone()))
    }

    fn display(&self) -> crate::error::Result<String> {
        Err(self.0.clone())
    }

    fn method(
        &self,
        _name: &str,
        _args: Vec<Arg<'a, '_>>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        Some(Err(self.0.clone()))
    }

    fn call(&self, _args: &[Value<'a>]) -> Option<crate::error::Result<Value<'a>>> {
        Some(Err(self.0.clone()))
    }

    fn entries(&self, _limit: usize) -> crate::error::Result<Vec<(Value<'a>, Value<'a>)>> {
        Err(self.0.clone())
    }
}

impl<'a> Value<'a> {
    pub(crate) fn rejected_value(error: crate::error::Error) -> Self {
        Self::object(RejectedOwnedData(error))
    }

    pub(crate) fn rejected_owned_error(&self) -> Option<crate::error::Error> {
        match self {
            Self::Object(object) => object
                .as_any()
                .and_then(|any| any.downcast_ref::<RejectedOwnedData>())
                .map(|rejected| rejected.0.clone()),
            _ => None,
        }
    }

    pub(crate) fn check_rejected_owned(&self) -> crate::error::Result<()> {
        self.check_rejected_owned_depth(MAX_OWNED_DATA_DEPTH)
    }

    fn check_rejected_owned_depth(&self, remaining: usize) -> crate::error::Result<()> {
        match self {
            Self::Object(object) => {
                if let Some(rejected) = object
                    .as_any()
                    .and_then(|any| any.downcast_ref::<RejectedOwnedData>())
                {
                    return Err(rejected.0.clone());
                }
                Ok(())
            }
            Self::List(items) => {
                let depth = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for item in items {
                    item.check_rejected_owned_depth(depth)?;
                }
                Ok(())
            }
            Self::Map(fields) => {
                let depth = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                for item in fields.values() {
                    item.check_rejected_owned_depth(depth)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn reject_if_too_deep(&mut self) {
        if !self.owned_depth_within(MAX_OWNED_DATA_DEPTH) {
            std::mem::replace(self, Self::rejected_value(owned_data_depth_error()))
                .discard_deep_owned();
        }
    }

    pub(crate) fn clone_with_depth_bound(&self) -> Self {
        if self.owned_depth_within(MAX_OWNED_DATA_DEPTH) {
            self.clone()
        } else {
            Self::rejected_value(owned_data_depth_error())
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
            Self::Object(object) => {
                if let Some(inner) = object.underlying() {
                    return inner.scalar();
                }
                if let Some(marked) = object
                    .as_any()
                    .and_then(|any| any.downcast_ref::<crate::render::marked::MarkedHtmlObject>())
                {
                    return Self::html(marked.clean_str().to_owned());
                }
                self.clone()
            }
            value => value.clone(),
        }
    }

    /// Consumes a value and normalizes JSON scalars and underlying objects without cloning owned values.
    pub(crate) fn into_scalar(self) -> Self {
        match self {
            Self::Json(serde_json::Value::Null) => Self::Null,
            Self::Json(serde_json::Value::Bool(value)) => Self::Bool(*value),
            Self::Json(serde_json::Value::Number(value)) => value.as_i64().map_or_else(
                || Self::Float(value.as_f64().unwrap_or(f64::INFINITY)),
                Self::Int,
            ),
            Self::Json(serde_json::Value::String(value)) => Self::string(value.as_str()),
            Self::Object(object) => {
                if let Some(inner) = object.underlying() {
                    inner.scalar()
                } else if let Some(marked) = object
                    .as_any()
                    .and_then(|any| any.downcast_ref::<crate::render::marked::MarkedHtmlObject>())
                {
                    Self::html(marked.clean_str().to_owned())
                } else {
                    Self::Object(object)
                }
            }
            value => value,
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

    pub(crate) fn html_str(&self) -> Option<&str> {
        match self {
            Self::Html(value) => Some(value.as_ref()),
            Self::Object(object) => object
                .as_any()
                .and_then(|any| any.downcast_ref::<crate::render::marked::MarkedHtmlObject>())
                .map(crate::render::marked::MarkedHtmlObject::clean_str),
            _ => None,
        }
    }

    pub(crate) fn is_marked_html(&self) -> bool {
        matches!(self, Self::Object(object) if object
            .as_any()
            .is_some_and(|any| any.is::<crate::render::marked::MarkedHtmlObject>()))
    }

    #[cfg(feature = "format")]
    pub(crate) fn php_collection(
        &self,
    ) -> Option<&crate::formatting::php_migration::PhpCollection<'a>> {
        match self {
            Self::Object(object) => object.php_collection(),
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

    /// Formats a scalar or printable object without escaping it, enforcing active limits on
    /// interior-mutable PHP collection handles.
    pub(crate) fn display_with_limits(
        &self,
        limits: crate::library::CallLimits<'_>,
    ) -> crate::error::Result<String> {
        #[cfg(feature = "format")]
        if self.php_collection().is_some() {
            return crate::formatting::php_migration::PhpCollection::display_with_limits(
                self,
                crate::encode::JsonFlags::default(),
                limits,
            );
        }
        #[cfg(not(feature = "format"))]
        let _ = limits;
        self.display()
    }

    /// Formats a scalar or printable object without escaping it.
    pub fn display(&self) -> crate::error::Result<String> {
        Ok(match self {
            Self::Str(value) | Self::Html(value) => value.to_string(),
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::Null => String::new(),
            Self::Json(serde_json::Value::Number(number)) => {
                if let Some(value) = number.as_i64() {
                    value.to_string()
                } else if let Some(value) = number.as_u64() {
                    value.to_string()
                } else {
                    number.as_f64().unwrap_or(f64::INFINITY).to_string()
                }
            }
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
    LimitDiagnostic::Expansion.error(None)
}

/// Rebinds a `'static` value into a render-scoped lifetime for adapter handoff.
#[doc(hidden)]
pub fn __rebind_static_value<'a>(value: Value<'static>) -> crate::error::Result<Value<'a>> {
    rebind_static_with_limits(value, None)
}

/// Rebinds a `'static` value map into a render-scoped lifetime for adapter handoff.
#[doc(hidden)]
pub fn __rebind_static_layer<'a>(values: ValueMap<'static>) -> crate::error::Result<ValueMap<'a>> {
    if !values
        .values()
        .all(|value| value.owned_depth_within(MAX_OWNED_DATA_DEPTH))
    {
        Value::Map(values).discard_deep_owned();
        return Err(owned_data_depth_error());
    }
    values
        .into_iter()
        .map(|(key, value)| Ok((key, rebind_static_depth(value, MAX_OWNED_DATA_DEPTH, None)?)))
        .collect()
}

/// Validates owned-data depth on a layer, iteratively discarding deep values on rejection.
#[doc(hidden)]
pub fn __check_owned_layer<'a>(values: ValueMap<'a>) -> crate::error::Result<ValueMap<'a>> {
    check_owned_layer(values)
}

fn rebind_static_with_limits<'a>(
    value: Value<'static>,
    limits: Option<&crate::render::components::BagLimits>,
) -> crate::error::Result<Value<'a>> {
    if !value.owned_depth_within(MAX_OWNED_DATA_DEPTH) {
        value.discard_deep_owned();
        return Err(owned_data_depth_error());
    }
    rebind_static_depth(value, MAX_OWNED_DATA_DEPTH, limits)
}

fn rebind_static_depth<'a>(
    value: Value<'static>,
    remaining: usize,
    limits: Option<&crate::render::components::BagLimits>,
) -> crate::error::Result<Value<'a>> {
    Ok(match value {
        Value::Null => Value::Null,
        Value::Bool(value) => Value::Bool(value),
        Value::Int(value) => Value::Int(value),
        Value::Float(value) => Value::Float(value),
        Value::Str(value) => Value::Str(value),
        Value::Html(value) => Value::Html(value),
        Value::Json(value) => Value::Json(value),
        Value::List(items) => {
            if remaining == 0 {
                return Err(owned_data_depth_error());
            }
            Value::List(
                items
                    .into_iter()
                    .map(|item| rebind_static_depth(item, remaining - 1, limits))
                    .collect::<crate::error::Result<_>>()?,
            )
        }
        Value::Map(fields) => {
            if remaining == 0 {
                return Err(owned_data_depth_error());
            }
            Value::Map(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        Ok((key, rebind_static_depth(value, remaining - 1, limits)?))
                    })
                    .collect::<crate::error::Result<_>>()?,
            )
        }
        Value::Object(object) => {
            if let Some(any) = object.as_any() {
                if let Some(bag) = any.downcast_ref::<crate::attributes::AttributeBag>() {
                    if !bag.depth_within(remaining) {
                        return Err(owned_data_depth_error());
                    }
                    return match limits {
                        Some(limits) => {
                            crate::render::components::bind_attribute_bag(bag, limits, remaining)
                        }
                        None => Ok(Value::object(bag.clone())),
                    };
                }
                if let Some(bag) = any.downcast_ref::<crate::render::components::Bag>() {
                    if !bag.0.depth_within(remaining) {
                        return Err(owned_data_depth_error());
                    }
                    return match limits {
                        Some(limits) => {
                            crate::render::components::bind_attribute_bag(&bag.0, limits, remaining)
                        }
                        None => Ok(Value::object(bag.0.clone())),
                    };
                }
                if let Some(marked) = any.downcast_ref::<crate::render::marked::MarkedHtmlObject>()
                {
                    return Ok(Value::object(marked.clone()));
                }
                if let Some(wrapped) = any.downcast_ref::<StaticObject>() {
                    return Ok(Value::object(StaticObject {
                        inner: Rc::clone(&wrapped.inner),
                        limits: limits.cloned().or_else(|| wrapped.limits.clone()),
                    }));
                }
                if let Some(rejected) = any.downcast_ref::<RejectedOwnedData>() {
                    return Err(rejected.0.clone());
                }
            }
            Value::object(StaticObject {
                inner: object,
                limits: limits.cloned(),
            })
        }
    })
}

pub(crate) fn is_static_object<'a>(object: &Rc<dyn Object<'a> + 'a>) -> bool {
    object.as_any().is_some_and(|any| any.is::<StaticObject>())
}

pub(crate) fn bind_static_object<'a>(
    object: &Rc<dyn Object<'a> + 'a>,
    limits: &crate::render::components::BagLimits,
) -> Option<Value<'a>> {
    let wrapped = object.as_any()?.downcast_ref::<StaticObject>()?;
    Some(Value::object(StaticObject {
        inner: Rc::clone(&wrapped.inner),
        limits: Some(limits.clone()),
    }))
}

struct StaticDetacher<'l> {
    remaining_expansion: usize,
    remaining_bytes: usize,
    limits: crate::library::CallLimits<'l>,
}

impl<'l> StaticDetacher<'l> {
    fn new(limits: crate::library::CallLimits<'l>) -> Self {
        Self {
            remaining_expansion: limits.expansion,
            remaining_bytes: limits.output,
            limits,
        }
    }

    fn depth(&self) -> usize {
        self.limits.depth.min(MAX_OWNED_DATA_DEPTH)
    }

    fn charge_bytes(&mut self, bytes: usize) -> crate::error::Result<()> {
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(bytes)
            .ok_or_else(|| LimitDiagnostic::TextOutput.error(None))?;
        Ok(())
    }

    fn charge_entries(&mut self, count: usize) -> crate::error::Result<()> {
        self.remaining_expansion = self
            .remaining_expansion
            .checked_sub(count)
            .ok_or_else(expansion_error)?;
        if self.limits.shared_budget
            && let Some(budget) = self.limits.work
        {
            budget.charge_expansion(count)?;
        }
        self.limits.charge_work(count)?;
        Ok(())
    }

    fn meter_bag(
        &mut self,
        bag: &crate::attributes::AttributeBag,
        remaining: usize,
    ) -> crate::error::Result<()> {
        let before = self.remaining_expansion;
        bag.meter(
            remaining,
            &mut self.remaining_expansion,
            Some(&mut self.remaining_bytes),
            self.limits.work,
            true,
        )?;
        let consumed = before - self.remaining_expansion;
        if self.limits.shared_budget
            && let Some(budget) = self.limits.work
        {
            budget.charge_expansion(consumed)?;
        }
        Ok(())
    }

    fn detach(
        &mut self,
        value: &Value<'_>,
        remaining: usize,
    ) -> crate::error::Result<Value<'static>> {
        self.limits.charge_work(1)?;
        Ok(match value {
            Value::Null => Value::Null,
            Value::Bool(value) => Value::Bool(*value),
            Value::Int(value) => Value::Int(*value),
            Value::Float(value) => Value::Float(*value),
            Value::Str(value) => {
                self.charge_bytes(value.len())?;
                self.limits.charge_work(value.len())?;
                Value::string(value.as_ref().to_owned())
            }
            Value::Html(value) => {
                self.charge_bytes(value.len())?;
                self.limits.charge_work(value.len())?;
                Value::html(value.as_ref().to_owned())
            }
            Value::Json(value) => self.detach_json(value, remaining)?,
            Value::List(items) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                self.charge_entries(items.len())?;
                Value::List(
                    items
                        .iter()
                        .map(|item| self.detach(item, next))
                        .collect::<crate::error::Result<_>>()?,
                )
            }
            Value::Map(fields) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                self.charge_entries(fields.len())?;
                Value::Map(
                    fields
                        .iter()
                        .map(|(key, value)| {
                            self.charge_bytes(key.len())?;
                            self.limits.charge_work(key.len())?;
                            Ok((key.clone(), self.detach(value, next)?))
                        })
                        .collect::<crate::error::Result<_>>()?,
                )
            }
            Value::Object(object) => {
                if let Some(any) = object.as_any() {
                    if let Some(marked) =
                        any.downcast_ref::<crate::render::marked::MarkedHtmlObject>()
                    {
                        let text = marked.clean_str();
                        self.charge_bytes(text.len())?;
                        self.limits.charge_work(text.len())?;
                        return Ok(Value::html(text.to_owned()));
                    }
                    if let Some(bag) = any.downcast_ref::<crate::attributes::AttributeBag>() {
                        self.meter_bag(bag, remaining)?;
                        return Ok(Value::object(bag.clone()));
                    }
                    if let Some(bag) = any.downcast_ref::<crate::render::components::Bag>() {
                        self.meter_bag(&bag.0, remaining)?;
                        return Ok(Value::object(bag.0.clone()));
                    }
                    if let Some(wrapped) = any.downcast_ref::<StaticObject>() {
                        return Ok(Value::Object(Rc::clone(&wrapped.inner)));
                    }
                    if let Some(rejected) = any.downcast_ref::<RejectedOwnedData>() {
                        return Err(rejected.0.clone());
                    }
                }
                if let Some(len) = object.native_seq_len() {
                    let next = remaining
                        .checked_sub(1)
                        .ok_or_else(owned_data_depth_error)?;
                    self.charge_entries(len)?;
                    let mut list = Vec::with_capacity(len);
                    for index in 0..len {
                        let Some(item) = object.native_seq_get(index) else {
                            break;
                        };
                        list.push(self.detach(&item, next)?);
                    }
                    return Ok(Value::List(list));
                }
                if object.is_native_map() {
                    let next = remaining
                        .checked_sub(1)
                        .ok_or_else(owned_data_depth_error)?;
                    let entries = object.entries(self.remaining_expansion)?;
                    self.charge_entries(entries.len())?;
                    let mut map = ValueMap::with_capacity(entries.len());
                    for (key, value) in entries {
                        let key = key.as_str().map(str::to_owned).ok_or_else(|| {
                            crate::error::Error::new(
                                crate::error::ErrorKind::Render,
                                "a map key must be a string",
                                None,
                            )
                        })?;
                        self.charge_bytes(key.len())?;
                        self.limits.charge_work(key.len())?;
                        map.insert(key, self.detach(&value, next)?);
                    }
                    return Ok(Value::Map(map));
                }
                return Err(crate::error::Error::new(
                    crate::error::ErrorKind::Render,
                    format!(
                        "cannot pass render-scoped {} to a static native object",
                        object.type_name()
                    ),
                    None,
                ));
            }
        })
    }

    fn detach_json(
        &mut self,
        value: &serde_json::Value,
        remaining: usize,
    ) -> crate::error::Result<Value<'static>> {
        Ok(match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(value) => Value::Bool(*value),
            serde_json::Value::Number(value) => value.as_i64().map_or_else(
                || value.as_f64().map_or(Value::Null, Value::Float),
                Value::Int,
            ),
            serde_json::Value::String(text) => {
                self.charge_bytes(text.len())?;
                self.limits.charge_work(text.len())?;
                Value::string(text.clone())
            }
            serde_json::Value::Array(items) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                self.charge_entries(items.len())?;
                Value::List(
                    items
                        .iter()
                        .map(|item| {
                            self.limits.charge_work(1)?;
                            self.detach_json(item, next)
                        })
                        .collect::<crate::error::Result<_>>()?,
                )
            }
            serde_json::Value::Object(fields) => {
                let next = remaining
                    .checked_sub(1)
                    .ok_or_else(owned_data_depth_error)?;
                self.charge_entries(fields.len())?;
                Value::Map(
                    fields
                        .iter()
                        .map(|(key, value)| {
                            self.charge_bytes(key.len())?;
                            self.limits.charge_work(1 + key.len())?;
                            Ok((key.clone(), self.detach_json(value, next)?))
                        })
                        .collect::<crate::error::Result<_>>()?,
                )
            }
        })
    }
}

fn detach_args<'a, 'c>(
    inner: &Rc<dyn Object<'static> + 'static>,
    name: &str,
    args: Vec<Arg<'a, '_>>,
    limits: crate::library::CallLimits<'_>,
) -> crate::error::Result<Vec<Arg<'static, 'c>>> {
    let mut detacher = StaticDetacher::new(limits);
    let depth = detacher.depth();
    let mut static_args = Vec::with_capacity(args.len());
    for arg in args {
        match arg {
            Arg::Value(value) => static_args.push(Arg::Value(detacher.detach(&value, depth)?)),
            Arg::Closure(_) => {
                return Err(crate::error::Error::new(
                    crate::error::ErrorKind::Render,
                    format!(
                        "cannot pass closure argument to static {} method `{name}`",
                        inner.type_name()
                    ),
                    None,
                ));
            }
        }
    }
    Ok(static_args)
}

#[derive(Debug)]
struct StaticObject {
    inner: Rc<dyn Object<'static> + 'static>,
    limits: Option<crate::render::components::BagLimits>,
}

impl<'a> Object<'a> for StaticObject {
    fn type_name(&self) -> &'static str {
        self.inner.type_name()
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        let value = self.inner.field(name)?;
        match rebind_static_with_limits(value, self.limits.as_ref()) {
            Ok(value) => Some(value),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }

    fn method(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        let bag_limits = self.limits.clone().unwrap_or_default();
        let static_args = match detach_args(&self.inner, name, args, bag_limits.as_call_limits()) {
            Ok(args) => args,
            Err(error) => return Some(Err(error)),
        };
        self.inner.method(name, static_args).map(|result| {
            result.and_then(|value| rebind_static_with_limits(value, self.limits.as_ref()))
        })
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<crate::error::Result<Value<'a>>> {
        let static_args = match detach_args(&self.inner, name, args, limits) {
            Ok(args) => args,
            Err(error) => return Some(Err(error)),
        };
        let bag_limits = if limits.work.is_some() {
            crate::render::components::BagLimits::from_call_limits(limits)
        } else {
            self.limits
                .clone()
                .unwrap_or_else(|| crate::render::components::BagLimits::from_call_limits(limits))
        };
        self.inner
            .method_with_limits(name, static_args, limits)
            .map(|result| {
                result.and_then(|value| rebind_static_with_limits(value, Some(&bag_limits)))
            })
    }

    fn call(&self, args: &[Value<'a>]) -> Option<crate::error::Result<Value<'a>>> {
        let bag_limits = self.limits.clone().unwrap_or_default();
        let mut detacher = StaticDetacher::new(bag_limits.as_call_limits());
        let depth = detacher.depth();
        let mut static_args = Vec::with_capacity(args.len());
        for arg in args {
            match detacher.detach(arg, depth) {
                Ok(value) => static_args.push(value),
                Err(error) => return Some(Err(error)),
            }
        }
        self.inner.call(&static_args).map(|result| {
            result.and_then(|value| rebind_static_with_limits(value, self.limits.as_ref()))
        })
    }

    fn is_callable(&self) -> bool {
        self.inner.is_callable()
    }

    fn display(&self) -> crate::error::Result<String> {
        self.inner.display()
    }

    fn display_text(&self) -> Option<&str> {
        self.inner.display_text()
    }

    fn is_trusted_html(&self) -> bool {
        self.inner.is_trusted_html()
    }

    fn entries(&self, limit: usize) -> crate::error::Result<Vec<(Value<'a>, Value<'a>)>> {
        let raw = self.inner.entries(limit)?;
        if !raw.iter().all(|(k, v)| {
            k.owned_depth_within(MAX_OWNED_DATA_DEPTH) && v.owned_depth_within(MAX_OWNED_DATA_DEPTH)
        }) {
            for (k, v) in raw {
                k.discard_deep_owned();
                v.discard_deep_owned();
            }
            return Err(owned_data_depth_error());
        }
        raw.into_iter()
            .map(|(k, v)| {
                Ok((
                    rebind_static_depth(k, MAX_OWNED_DATA_DEPTH, self.limits.as_ref())?,
                    rebind_static_depth(v, MAX_OWNED_DATA_DEPTH, self.limits.as_ref())?,
                ))
            })
            .collect()
    }

    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        self.inner.json_kind()
    }

    fn json_error(&self) -> Option<crate::error::Error> {
        self.inner.json_error()
    }

    fn native_seq_len(&self) -> Option<usize> {
        self.inner.native_seq_len()
    }

    fn native_seq_get(&self, index: usize) -> Option<Value<'a>> {
        let value = self.inner.native_seq_get(index)?;
        match rebind_static_with_limits(value, self.limits.as_ref()) {
            Ok(value) => Some(value),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }

    fn native_seq_field(&self, index: usize, field: &str) -> Option<Value<'a>> {
        let value = self.inner.native_seq_field(index, field)?;
        match rebind_static_with_limits(value, self.limits.as_ref()) {
            Ok(value) => Some(value),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }

    fn native_seq_item_len(&self, index: usize) -> Option<usize> {
        self.inner.native_seq_item_len(index)
    }

    fn is_native_map(&self) -> bool {
        self.inner.is_native_map()
    }

    fn native_map_len(&self) -> Option<usize> {
        self.inner.native_map_len()
    }

    fn native_map_endpoint(&self, last: bool) -> Option<Value<'a>> {
        let value = self.inner.native_map_endpoint(last)?;
        match rebind_static_with_limits(value, self.limits.as_ref()) {
            Ok(value) => Some(value),
            Err(error) => Some(Value::rejected_value(error)),
        }
    }

    fn native_field_names(&self) -> Option<Vec<Cow<'_, str>>> {
        self.inner.native_field_names()
    }

    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, crate::encode::EncodeError>> {
        let (force_object, raw) = match self.inner.native_json_entries(max_entries, max_output)? {
            Ok(entries) => entries,
            Err(error) => return Some(Err(error)),
        };
        if !raw
            .iter()
            .all(|(_, value)| value.owned_depth_within(MAX_OWNED_DATA_DEPTH))
        {
            for (_, value) in raw {
                value.discard_deep_owned();
            }
            return Some(Err(crate::encode::EncodeError::Depth));
        }
        let mut out = Vec::with_capacity(raw.len());
        for (key, value) in raw {
            match rebind_static_depth(value, MAX_OWNED_DATA_DEPTH, self.limits.as_ref()) {
                Ok(rebound) => out.push((key, rebound)),
                Err(error) => return Some(Err(map_json_error(&error))),
            }
        }
        Some(Ok((force_object, out)))
    }
}

pub(crate) fn downcast_object<'a, T: 'static>(object: &'a (dyn Object<'_> + '_)) -> Option<&'a T> {
    let mut any = object.as_any()?;
    loop {
        if let Some(found) = any.downcast_ref::<T>() {
            return Some(found);
        }
        if let Some(wrapped) = any.downcast_ref::<StaticObject>() {
            any = wrapped.inner.as_any()?;
            continue;
        }
        return None;
    }
}

impl<'v, 'a> crate::encode::OwnedJsonNode<'a> for Value<'v>
where
    'v: 'a,
{
    fn identity(&self) -> Option<usize> {
        #[cfg(feature = "format")]
        {
            self.php_collection()
                .map(crate::formatting::php_migration::PhpCollection::identity)
        }
        #[cfg(not(feature = "format"))]
        {
            None
        }
    }

    fn into_step(
        self: Box<Self>,
        max_entries: usize,
        max_output: usize,
        at_max_depth: bool,
    ) -> std::result::Result<crate::encode::OwnedJsonStep<'a>, crate::encode::EncodeError> {
        use crate::encode::{EncodeError, JsonKind, OwnedArrayKey, OwnedJsonNode, OwnedJsonStep};
        let check_container = |len: usize| -> std::result::Result<(), EncodeError> {
            if at_max_depth {
                return Err(EncodeError::Depth);
            }
            if len > max_entries {
                return Err(EncodeError::ExpansionLimit);
            }
            if len > max_output {
                return Err(EncodeError::OutputLimit);
            }
            Ok(())
        };
        Ok(match *self {
            Self::Null | Self::Json(serde_json::Value::Null) => OwnedJsonStep::Null,
            Self::Bool(v) => OwnedJsonStep::Bool(v),
            Self::Json(serde_json::Value::Bool(v)) => OwnedJsonStep::Bool(*v),
            Self::Int(v) => OwnedJsonStep::Integer(v),
            Self::Float(v) => OwnedJsonStep::Float(v),
            Self::Str(s) | Self::Html(s) => match s {
                Cow::Borrowed(text) => OwnedJsonStep::String(Cow::Borrowed(text.as_bytes())),
                Cow::Owned(text) => OwnedJsonStep::String(Cow::Owned(text.into_bytes())),
            },
            Self::Json(serde_json::Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    OwnedJsonStep::Integer(i)
                } else if let Some(u) = n.as_u64() {
                    OwnedJsonStep::Unsigned(u)
                } else {
                    OwnedJsonStep::Float(n.as_f64().unwrap_or(f64::INFINITY))
                }
            }
            Self::Json(serde_json::Value::String(s)) => {
                OwnedJsonStep::String(Cow::Borrowed(s.as_bytes()))
            }
            Self::List(values) => {
                check_container(values.len())?;
                let entries = values
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        (
                            OwnedArrayKey::Integer(i as i64),
                            Box::new(v) as Box<dyn OwnedJsonNode<'a> + 'a>,
                        )
                    })
                    .collect();
                OwnedJsonStep::Container {
                    force_object: false,
                    entries,
                }
            }
            Self::Map(fields) => {
                check_container(fields.len())?;
                let entries = fields
                    .into_iter()
                    .map(|(k, v)| {
                        let key = match crate::php_compat::php::PhpKeyRef::from_string(&k) {
                            crate::php_compat::php::PhpKeyRef::Int(n) => OwnedArrayKey::Integer(n),
                            crate::php_compat::php::PhpKeyRef::String(s) => {
                                OwnedArrayKey::String(s.as_bytes().to_vec())
                            }
                        };
                        (key, Box::new(v) as Box<dyn OwnedJsonNode<'a> + 'a>)
                    })
                    .collect();
                OwnedJsonStep::Container {
                    force_object: false,
                    entries,
                }
            }
            Self::Json(serde_json::Value::Array(values)) => {
                check_container(values.len())?;
                let entries = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        (
                            OwnedArrayKey::Integer(i as i64),
                            Box::new(Value::Json(v)) as Box<dyn OwnedJsonNode<'a> + 'a>,
                        )
                    })
                    .collect();
                OwnedJsonStep::Container {
                    force_object: false,
                    entries,
                }
            }
            Self::Json(serde_json::Value::Object(fields)) => {
                check_container(fields.len())?;
                let entries = fields
                    .iter()
                    .map(|(k, v)| {
                        (
                            OwnedArrayKey::String(k.as_bytes().to_vec()),
                            Box::new(Value::Json(v)) as Box<dyn OwnedJsonNode<'a> + 'a>,
                        )
                    })
                    .collect();
                OwnedJsonStep::Container {
                    force_object: true,
                    entries,
                }
            }
            Self::Object(object) => {
                if let Some(error) = object.json_error() {
                    return Err(map_json_error(&error));
                }
                #[cfg(feature = "format")]
                if let Some(handle) = object.php_collection() {
                    if at_max_depth {
                        return Err(EncodeError::Depth);
                    }
                    let entries = handle
                        .snapshot_for_json(max_entries, max_output)?
                        .into_iter()
                        .map(|(k, v)| (k, Box::new(v) as Box<dyn OwnedJsonNode<'a> + 'a>))
                        .collect();
                    return Ok(OwnedJsonStep::Container {
                        force_object: false,
                        entries,
                    });
                }
                if object.native_seq_len().is_some() || object.is_native_map() {
                    if at_max_depth {
                        return Err(EncodeError::Depth);
                    }
                    if let Some(native) = object.native_json_entries(max_entries, max_output) {
                        let (force_object, items) = native?;
                        let entries = items
                            .into_iter()
                            .map(|(k, v)| (k, Box::new(v) as Box<dyn OwnedJsonNode<'a> + 'a>))
                            .collect();
                        return Ok(OwnedJsonStep::Container {
                            force_object,
                            entries,
                        });
                    }
                }
                match object.json_kind() {
                    JsonKind::Null => OwnedJsonStep::Null,
                    JsonKind::Bool(v) => OwnedJsonStep::Bool(v),
                    JsonKind::Integer(v) => OwnedJsonStep::Integer(v),
                    JsonKind::Unsigned(v) => OwnedJsonStep::Unsigned(v),
                    JsonKind::Float(v) => OwnedJsonStep::Float(v),
                    JsonKind::String(bytes) => {
                        if bytes.len() > max_output {
                            return Err(EncodeError::OutputLimit);
                        }
                        OwnedJsonStep::String(Cow::Owned(bytes.to_vec()))
                    }
                    JsonKind::Array(entries) => {
                        if at_max_depth {
                            return Err(EncodeError::Depth);
                        }
                        OwnedJsonStep::Container {
                            force_object: false,
                            entries: snapshot_json_entries(entries, max_entries, max_output)?,
                        }
                    }
                    JsonKind::Object(entries) => {
                        if at_max_depth {
                            return Err(EncodeError::Depth);
                        }
                        OwnedJsonStep::Container {
                            force_object: true,
                            entries: snapshot_json_entries(entries, max_entries, max_output)?,
                        }
                    }
                }
            }
        })
    }
}

struct OwnedJsonSnapshot<'a>(crate::encode::OwnedJsonStep<'a>);

impl<'a> crate::encode::OwnedJsonNode<'a> for OwnedJsonSnapshot<'a> {
    fn identity(&self) -> Option<usize> {
        None
    }

    fn into_step(
        self: Box<Self>,
        _max_entries: usize,
        _max_output: usize,
        at_max_depth: bool,
    ) -> std::result::Result<crate::encode::OwnedJsonStep<'a>, crate::encode::EncodeError> {
        if at_max_depth && matches!(self.0, crate::encode::OwnedJsonStep::Container { .. }) {
            return Err(crate::encode::EncodeError::Depth);
        }
        Ok(self.0)
    }
}

type OwnedJsonEntries<'a> = Vec<(
    crate::encode::OwnedArrayKey,
    Box<dyn crate::encode::OwnedJsonNode<'a> + 'a>,
)>;

struct SnapshotBudget {
    entries: usize,
    output: usize,
    ancestors: std::collections::HashSet<usize>,
}

impl SnapshotBudget {
    fn charge_entry(&mut self) -> std::result::Result<(), crate::encode::EncodeError> {
        self.entries = self
            .entries
            .checked_sub(1)
            .ok_or(crate::encode::EncodeError::ExpansionLimit)?;
        Ok(())
    }

    fn charge_output(
        &mut self,
        bytes: usize,
    ) -> std::result::Result<(), crate::encode::EncodeError> {
        self.output = self
            .output
            .checked_sub(bytes)
            .ok_or(crate::encode::EncodeError::OutputLimit)?;
        Ok(())
    }
}

fn snapshot_json_entries<'a>(
    entries: crate::encode::Entries<'_>,
    max_entries: usize,
    max_output: usize,
) -> std::result::Result<OwnedJsonEntries<'a>, crate::encode::EncodeError> {
    let mut budget = SnapshotBudget {
        entries: max_entries,
        output: max_output,
        ancestors: std::collections::HashSet::new(),
    };
    snapshot_json_entries_bounded(entries, MAX_OWNED_DATA_DEPTH, &mut budget)
}

pub(crate) fn map_json_error(error: &crate::error::Error) -> crate::encode::EncodeError {
    use crate::error::LimitKind;
    match error.limit_kind() {
        Some(LimitKind::Depth | LimitKind::NestingDepth) => crate::encode::EncodeError::Depth,
        Some(LimitKind::Output) => crate::encode::EncodeError::OutputLimit,
        Some(LimitKind::Expansion) => crate::encode::EncodeError::ExpansionLimit,
        Some(LimitKind::Work) => crate::encode::EncodeError::WorkLimit,
        _ => crate::encode::EncodeError::Serialize,
    }
}

fn snapshot_owned_entries<'a>(
    entries: Vec<(
        crate::encode::OwnedArrayKey,
        Box<dyn crate::encode::OwnedJsonNode<'_> + '_>,
    )>,
    next_depth: usize,
    budget: &mut SnapshotBudget,
) -> std::result::Result<OwnedJsonEntries<'a>, crate::encode::EncodeError> {
    use crate::encode::{OwnedArrayKey, OwnedJsonNode};
    let mut out = Vec::with_capacity(entries.len().min(budget.entries));
    for (key, child) in entries {
        budget.charge_entry()?;
        budget.charge_output(1)?;
        if let OwnedArrayKey::String(bytes) = &key {
            budget.charge_output(bytes.len())?;
        }
        let step = snapshot_owned_node(child, next_depth, budget)?;
        out.push((
            key,
            Box::new(OwnedJsonSnapshot(step)) as Box<dyn OwnedJsonNode<'a> + 'a>,
        ));
    }
    Ok(out)
}

fn snapshot_owned_node<'a>(
    node: Box<dyn crate::encode::OwnedJsonNode<'_> + '_>,
    remaining_depth: usize,
    budget: &mut SnapshotBudget,
) -> std::result::Result<crate::encode::OwnedJsonStep<'a>, crate::encode::EncodeError> {
    use crate::encode::{EncodeError, OwnedJsonStep};
    let origin = node.identity();
    if let Some(id) = origin
        && !budget.ancestors.insert(id)
    {
        return Err(EncodeError::Recursion);
    }
    let at_max_depth = remaining_depth == 0;
    let result = (|| match node.into_step(budget.entries, budget.output, at_max_depth)? {
        OwnedJsonStep::Null => Ok(OwnedJsonStep::Null),
        OwnedJsonStep::Bool(v) => Ok(OwnedJsonStep::Bool(v)),
        OwnedJsonStep::Integer(v) => Ok(OwnedJsonStep::Integer(v)),
        OwnedJsonStep::Unsigned(v) => Ok(OwnedJsonStep::Unsigned(v)),
        OwnedJsonStep::Float(v) => Ok(OwnedJsonStep::Float(v)),
        OwnedJsonStep::String(bytes) => {
            budget.charge_output(bytes.len())?;
            Ok(OwnedJsonStep::String(Cow::Owned(bytes.into_owned())))
        }
        OwnedJsonStep::Container {
            force_object,
            entries,
        } => {
            let next_depth = remaining_depth.checked_sub(1).ok_or(EncodeError::Depth)?;
            let out = snapshot_owned_entries(entries, next_depth, budget)?;
            Ok(OwnedJsonStep::Container {
                force_object,
                entries: out,
            })
        }
    })();
    if let Some(id) = origin {
        budget.ancestors.remove(&id);
    }
    result
}

fn snapshot_json_value<'a>(
    value: &dyn crate::encode::JsonValue,
    remaining_depth: usize,
    budget: &mut SnapshotBudget,
) -> std::result::Result<crate::encode::OwnedJsonStep<'a>, crate::encode::EncodeError> {
    use crate::encode::{EncodeError, JsonKind, OwnedJsonStep};
    if let Some(error) = value.json_error() {
        return Err(error);
    }
    if remaining_depth == 0 {
        if value.json_owned_container(0, 0).is_some() {
            return Err(EncodeError::Depth);
        }
    } else if let Some(owned) = value.json_owned_container(budget.entries, budget.output) {
        let origin = value.json_identity();
        if !budget.ancestors.insert(origin) {
            return Err(EncodeError::Recursion);
        }
        let next_depth = remaining_depth - 1;
        let result = (|| {
            let (force_object, entries) = owned?;
            let out = snapshot_owned_entries(entries, next_depth, budget)?;
            Ok(OwnedJsonStep::Container {
                force_object,
                entries: out,
            })
        })();
        budget.ancestors.remove(&origin);
        return result;
    }
    Ok(match value.json_kind() {
        JsonKind::Null => OwnedJsonStep::Null,
        JsonKind::Bool(v) => OwnedJsonStep::Bool(v),
        JsonKind::Integer(v) => OwnedJsonStep::Integer(v),
        JsonKind::Unsigned(v) => OwnedJsonStep::Unsigned(v),
        JsonKind::Float(v) => OwnedJsonStep::Float(v),
        JsonKind::String(bytes) => {
            budget.charge_output(bytes.len())?;
            OwnedJsonStep::String(Cow::Owned(bytes.to_vec()))
        }
        JsonKind::Array(entries) => {
            let next_depth = remaining_depth.checked_sub(1).ok_or(EncodeError::Depth)?;
            let origin = value.json_identity();
            if !budget.ancestors.insert(origin) {
                return Err(EncodeError::Recursion);
            }
            let result = snapshot_json_entries_bounded(entries, next_depth, budget);
            budget.ancestors.remove(&origin);
            OwnedJsonStep::Container {
                force_object: false,
                entries: result?,
            }
        }
        JsonKind::Object(entries) => {
            let next_depth = remaining_depth.checked_sub(1).ok_or(EncodeError::Depth)?;
            let origin = value.json_identity();
            if !budget.ancestors.insert(origin) {
                return Err(EncodeError::Recursion);
            }
            let result = snapshot_json_entries_bounded(entries, next_depth, budget);
            budget.ancestors.remove(&origin);
            OwnedJsonStep::Container {
                force_object: true,
                entries: result?,
            }
        }
    })
}

fn snapshot_json_entries_bounded<'a>(
    entries: crate::encode::Entries<'_>,
    remaining_depth: usize,
    budget: &mut SnapshotBudget,
) -> std::result::Result<OwnedJsonEntries<'a>, crate::encode::EncodeError> {
    use crate::encode::{ArrayKey, OwnedArrayKey, OwnedJsonNode};
    let mut out = Vec::new();
    for (key, value) in entries {
        budget.charge_entry()?;
        budget.charge_output(1)?;
        let owned_key = match key {
            ArrayKey::Integer(n) => OwnedArrayKey::Integer(n),
            ArrayKey::String(bytes) => {
                budget.charge_output(bytes.len())?;
                OwnedArrayKey::String(bytes.to_vec())
            }
        };
        let step = snapshot_json_value(value, remaining_depth, budget)?;
        out.push((
            owned_key,
            Box::new(OwnedJsonSnapshot(step)) as Box<dyn OwnedJsonNode<'a> + 'a>,
        ));
    }
    Ok(out)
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

    fn json_identity(&self) -> usize {
        #[cfg(feature = "format")]
        if let Some(handle) = self.php_collection() {
            return handle.identity();
        }
        std::ptr::from_ref(self) as usize
    }

    fn json_error(&self) -> Option<crate::encode::EncodeError> {
        if let Self::Object(object) = self {
            return object.json_error().as_ref().map(map_json_error);
        }
        None
    }

    fn json_owned_container<'a>(
        &'a self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<
        std::result::Result<crate::encode::OwnedJsonContainer<'a>, crate::encode::EncodeError>,
    > {
        if let Self::Object(object) = self
            && let Some(native) = object.native_json_entries(max_entries, max_output)
        {
            return Some(native.map(|(force_object, items)| {
                let boxed = items
                    .into_iter()
                    .map(|(k, v)| {
                        (
                            k,
                            Box::new(v) as Box<dyn crate::encode::OwnedJsonNode<'a> + 'a>,
                        )
                    })
                    .collect();
                (force_object, boxed)
            }));
        }
        #[cfg(feature = "format")]
        {
            let handle = self.php_collection()?;
            Some(
                handle
                    .snapshot_for_json(max_entries, max_output)
                    .map(|items| {
                        let boxed = items
                            .into_iter()
                            .map(|(k, v)| {
                                (
                                    k,
                                    Box::new(v) as Box<dyn crate::encode::OwnedJsonNode<'a> + 'a>,
                                )
                            })
                            .collect();
                        (false, boxed)
                    }),
            )
        }
        #[cfg(not(feature = "format"))]
        {
            None
        }
    }
}
