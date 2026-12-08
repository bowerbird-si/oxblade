use std::{fmt, sync::Arc};

#[cfg(feature = "check")]
use crate::check::Signature;
use crate::{
    attributes::{AttributeBag, AttributeValue, render_single_entry},
    engine::{EnvironmentBuilder, RenderBudget},
    error::{Error, ErrorKind, Result},
    loader::Loader,
    render::components::is_reserved_attribute_bag_method,
    shape::Html,
    value::Value,
};

type BagMethodCallback = Arc<
    dyn for<'a> Fn(&AttributeBag, &[Value<'a>], &AttributeBagMethodContext<'_>) -> Result<Value<'a>>
        + Send
        + Sync,
>;

/// Registration for a custom method dispatched on the engine's native [`AttributeBag`].
#[derive(Clone)]
pub struct AttributeBagMethod {
    pub(crate) name: String,
    #[cfg(feature = "check")]
    pub(crate) signature: Signature,
    pub(crate) invoke: BagMethodCallback,
}

impl fmt::Debug for AttributeBagMethod {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = formatter.debug_struct("AttributeBagMethod");
        s.field("name", &self.name);
        #[cfg(feature = "check")]
        s.field("signature", &self.signature);
        s.finish_non_exhaustive()
    }
}

impl AttributeBagMethod {
    /// Creates a custom method registration for native attribute bags.
    #[cfg(feature = "check")]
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
    #[cfg(feature = "check")]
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
