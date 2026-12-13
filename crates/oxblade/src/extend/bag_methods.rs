use std::{fmt, sync::Arc};

use crate::{
    attributes::{AttributeBag, AttributeValue, render_single_entry},
    engine::{EnvironmentBuilder, RenderBudget},
    error::{Error, ErrorKind, Result},
    loader::Loader,
    render::components::is_reserved_attribute_bag_method,
    shape::{Html, TypeDesc},
    value::Value,
};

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

type BagMethodCallback = Arc<
    dyn for<'a> Fn(&AttributeBag, &[Value<'a>], &AttributeBagMethodContext<'_>) -> Result<Value<'a>>
        + Send
        + Sync,
>;

/// Registration for a custom method dispatched on the engine's native [`AttributeBag`].
#[derive(Clone)]
pub struct AttributeBagMethod {
    pub(crate) name: String,
    pub(crate) signature: Signature,
    pub(crate) invoke: BagMethodCallback,
}

impl fmt::Debug for AttributeBagMethod {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AttributeBagMethod")
            .field("name", &self.name)
            .field("signature", &self.signature)
            .finish_non_exhaustive()
    }
}

impl AttributeBagMethod {
    /// Creates a custom method registration for native attribute bags.
    pub fn new<F>(name: impl Into<String>, signature: Signature, invoke: F) -> Self
    where
        F: for<'a> Fn(
                &AttributeBag,
                &[Value<'a>],
                &AttributeBagMethodContext<'_>,
            ) -> Result<Value<'a>>
            + Send
            + Sync
            + 'static,
    {
        Self {
            name: name.into(),
            signature,
            invoke: Arc::new(invoke),
        }
    }

    /// Returns the registered method name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the static signature registered for this method.
    pub fn signature(&self) -> &Signature {
        &self.signature
    }
}

/// Active render context passed to a registered [`AttributeBagMethod`].
pub struct AttributeBagMethodContext<'r> {
    budget: &'r RenderBudget,
}

impl<'r> AttributeBagMethodContext<'r> {
    pub(crate) fn new(budget: &'r RenderBudget) -> Self {
        Self { budget }
    }

    /// Renders a single validated, escaped, bounded HTML attribute entry using the
    /// engine's native attribute-bag serializer.
    ///
    /// Null and `false` values produce an empty [`Html`] string, matching
    /// [`AttributeBag::to_html`]. Invalid names, arrays, deep nested wrappers,
    /// and budget or output limit violations return an error.
    pub fn render_entry(&self, name: &str, value: &AttributeValue) -> Result<Html> {
        let html = render_single_entry(name, value, self.budget.remaining_output(), self.budget)?;
        Ok(Html::new(html))
    }
}

fn valid_method_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

impl<L: Loader> EnvironmentBuilder<L> {
    /// Registers a custom method on the engine's native [`AttributeBag`] receiver.
    ///
    /// ```
    /// use oxblade::{
    ///     engine::Environment,
    ///     extend::{AttributeBagMethod, Signature},
    ///     loader::MemoryLoader,
    ///     shape::TypeDesc,
    ///     value::Value,
    /// };
    /// use serde_json::json;
    ///
    /// let views = MemoryLoader::new()
    ///     .view("components.field", "{{ attributes.wire_id() }}")
    ///     .view("page", r#"<x-field wire:id="counter-1" />"#);
    ///
    /// let method = AttributeBagMethod::new(
    ///     "wire_id",
    ///     Signature::new(vec![], TypeDesc::Option(Box::new(TypeDesc::String))),
    ///     |bag, _args, _cx| {
    ///         let id = bag
    ///             .get("wire:id")
    ///             .and_then(|v| match v {
    ///                 oxblade::attributes::AttributeValue::Text(s) => Some(s.clone()),
    ///                 _ => None,
    ///             });
    ///         Ok(id.map(Value::string).unwrap_or(Value::Null))
    ///     },
    /// );
    ///
    /// let env = Environment::builder(views)
    ///     .attribute_bag_method(method)?
    ///     .build();
    /// assert_eq!(env.render_json("page", &json!({}))?, "counter-1");
    /// # Ok::<(), oxblade::error::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an [`ErrorKind::Compile`] error if the name is not a valid method
    /// identifier, collides with a reserved native bag or universal evaluator method,
    /// or was already registered on this builder.
    pub fn attribute_bag_method(mut self, registration: AttributeBagMethod) -> Result<Self> {
        let name = registration.name.as_str();
        if !valid_method_name(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("invalid attribute bag method name `{name}`"),
                None,
            ));
        }
        if is_reserved_attribute_bag_method(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("attribute bag method `{name}` is reserved"),
                None,
            ));
        }
        if self.0.extensions.attribute_bag_methods.contains_key(name) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!("duplicate attribute bag method `{name}`"),
                None,
            ));
        }
        let extensions = Arc::make_mut(&mut self.0.extensions);
        Arc::make_mut(&mut extensions.attribute_bag_methods)
            .insert(registration.name.clone(), registration);
        Ok(self)
    }
}
