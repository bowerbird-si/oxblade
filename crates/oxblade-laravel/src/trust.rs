use std::collections::HashSet;
use std::marker::PhantomData;

use crate::fail;
use laravel::view::{DataLayers, Html, View};
use serde::Serialize;
use serde_json::{Map, Value};

use oxblade::data_json::{Provenance, pointer_segment, serialize_model, serialize_override};
use oxblade::error::{Error, ErrorKind};

/// The reserved markup entry carrying provenance. Engines must omit it from template locals.
pub const TRUST_KEY: &str = "__oxblade_trust";

/// Builds the framework view named by the model, recording provenance for its trusted HTML.
///
/// Returns an error when the model cannot serialize to a bounded JSON object.
/// For the stack-safety requirements on the model, see [`prepare_view`].
///
/// ```
/// # #[cfg(feature = "derive")]
/// # {
/// use oxblade::{Html, Shape, View};
/// use oxblade_laravel::view;
/// use serde::Serialize;
///
/// #[derive(Serialize, Shape, View)]
/// #[view("banners.notice")]
/// struct Notice {
///     title: String,
///     body: Html,
/// }
///
/// let built = view(Notice {
///     title: "Maintenance".into(),
///     body: Html::new("<strong>Tonight at 22:00</strong>"),
/// })?;
/// assert_eq!(built.name(), "banners.notice");
/// # }
/// # Ok::<(), laravel::Error>(())
/// ```
#[track_caller]
pub fn view(model: impl oxblade::View) -> laravel::Result<View> {
    prepare_view(model)?.build()
}

/// Serializes the typed model before applying any plain-data overrides.
///
/// The serializer accepts up to 128 nested levels, including the root object and
/// transparent Serde wrappers. Custom serializers and JSON map-key serializers
/// must use bounded stack space in the work they do before calling oxblade's
/// serializer methods. An owned model must also be safe to drop after success or
/// error. Pass `&model` to keep responsibility for disposal with the caller.
pub fn prepare_view<T: oxblade::View>(model: T) -> laravel::Result<ViewBuilder> {
    let tree = serialize_model(&model, true).map_err(|error| {
        serialization_error(error, || {
            format!("view '{}': could not serialize model", T::NAME)
        })
    })?;
    let Value::Object(data) = tree.value else {
        return Err(fail(format!(
            "view '{}': model must serialize to an object",
            T::NAME
        )));
    };
    if data.contains_key(TRUST_KEY) {
        return Err(fail(format!(
            "view '{}': '{TRUST_KEY}' is reserved",
            T::NAME
        )));
    }
    Ok(ViewBuilder {
        name: T::NAME,
        data,
        provenance: tree.provenance,
    })
}

pub(crate) fn serialization_error(
    mut error: Error,
    context: impl FnOnce() -> String,
) -> laravel::Error {
    let message = format!("{}: {error}", context());
    if error.kind == ErrorKind::Limit {
        error.message = message;
        error.into()
    } else {
        fail(message)
    }
}

/// A typed view and its model data before conversion into a framework view.
pub struct ViewBuilder {
    name: &'static str,
    data: Map<String, Value>,
    provenance: Provenance,
}

impl ViewBuilder {
    /// Replaces a field with plain JSON data, discarding the field's trust records.
    ///
    /// The depth limit includes the containing view object. Custom serializers
    /// and map-key serializers must meet the stack-safety requirements described
    /// in [`prepare_view`]. Pass `&value` when the caller must handle destruction.
    pub fn with(mut self, name: &str, value: impl Serialize) -> laravel::Result<Self> {
        if name == TRUST_KEY {
            return Err(fail(format!("'{TRUST_KEY}' is reserved")));
        }
        let value = serialize_override(&value).map_err(|error| {
            serialization_error(error, || {
                format!(
                    "view '{}': could not serialize override '{name}'",
                    self.name
                )
            })
        })?;
        let root = format!("/{}", pointer_segment(name));
        self.provenance.retain(|(pointer, _)| {
            pointer != &root
                && !pointer
                    .strip_prefix(&root)
                    .is_some_and(|tail| tail.starts_with('/'))
        });
        self.data.insert(name.to_owned(), value);
        Ok(self)
    }

    /// Converts the data into a Laravel view and attaches the private markup entry.
    #[track_caller]
    pub fn build(self) -> laravel::Result<View> {
        let view = laravel::view::view(self.name, self.data);
        if self.provenance.is_empty() {
            return Ok(view);
        }
        let record = serde_json::to_string(&self.provenance)
            .map_err(|error| fail(format!("could not serialize view provenance: {error}")))?;
        Ok(view.with_html(TRUST_KEY, Html::raw(record)))
    }
}

// A constructible counterpart to Laravel's non-exhaustive DataLayers.
#[derive(Clone, Copy)]
pub(crate) struct Layers<'a> {
    pub(crate) shared: &'a Map<String, Value>,
    pub(crate) request: &'a Map<String, Value>,
    pub(crate) view: &'a Map<String, Value>,
    pub(crate) markup: &'a [(String, Html)],
}

impl<'a> From<DataLayers<'a>> for Layers<'a> {
    fn from(layers: DataLayers<'a>) -> Self {
        Self {
            shared: layers.shared,
            request: layers.request,
            view: layers.view,
            markup: layers.markup,
        }
    }
}

/// The JSON nodes whose current value matches the view's recorded trusted HTML.
///
/// Membership is by node identity. Reusing an original node retains its trust and copying it
/// into a new JSON value yields plain data.
#[derive(Debug, Default)]
pub struct TrustedNodes<'a> {
    nodes: HashSet<*const Value>,
    lifetime: PhantomData<&'a Value>,
}

impl<'a> TrustedNodes<'a> {
    /// Resolves recorded JSON pointers through the final framework data layers.
    ///
    /// Call before exposing template locals, and exclude [`TRUST_KEY`] from all locals.
    /// Explicit HTML passed through the framework's markup layer is handled separately.
    pub fn from_layers(layers: DataLayers<'a>) -> Self {
        Self::resolve(layers.into())
    }

    pub(crate) fn resolve(layers: Layers<'a>) -> Self {
        let Some(record) = layers.markup.iter().find(|(name, _)| name == TRUST_KEY) else {
            return Self::default();
        };
        let Ok(provenance) = serde_json::from_str::<Provenance>(record.1.as_str()) else {
            return Self::default();
        };
        let nodes = provenance
            .iter()
            .filter_map(|(pointer, expected)| {
                let path = pointer.strip_prefix('/')?;
                let (key, tail) = path
                    .split_once('/')
                    .map_or((path, ""), |(key, _)| (key, &path[key.len()..]));
                let name = key.replace("~1", "/").replace("~0", "~");
                let field = layers.view.get(&name)?;
                let final_field = data_field(layers, &name)?;
                if !std::ptr::eq(field, final_field) {
                    return None;
                }
                let node = final_field.pointer(tail)?;
                (node.as_str() == Some(expected)).then_some(std::ptr::from_ref(node))
            })
            .collect();
        Self {
            nodes,
            lifetime: PhantomData,
        }
    }

    /// Whether this exact JSON value is a trusted node.
    pub fn contains(&self, value: &Value) -> bool {
        self.nodes.contains(&std::ptr::from_ref(value))
    }
}

pub(crate) fn data_field<'a>(layers: impl Into<Layers<'a>>, name: &str) -> Option<&'a Value> {
    let layers = layers.into();
    if name == TRUST_KEY || layers.markup.iter().any(|(key, _)| key == name) {
        return None;
    }
    layers
        .view
        .get(name)
        .or_else(|| layers.request.get(name))
        .or_else(|| layers.shared.get(name))
}
