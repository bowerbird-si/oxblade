//! Runtime value representations. Evaluation lives in the evaluator.

use indexmap::IndexMap;
use std::{borrow::Cow, fmt::Debug, rc::Rc};

/// Insertion-ordered engine map with string keys.
pub type ValueMap<'a> = IndexMap<String, Value<'a>>;

/// A per-render engine object such as a slot, closure, date or attribute bag.
pub trait Object<'a>: Debug {
    /// Stable engine type name used in diagnostics and dispatch.
    fn type_name(&self) -> &'static str;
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
