use std::{fmt, sync::Arc};

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    data_json::serialize_model,
    engine::RequestContext,
    error::Result,
    eval::Evaluator,
    library::fault,
    shape::{Direction, Shape, TypeDesc, TypeRegistry},
    value::{Arg, Object, Value, ValueMap},
};

/// Read-only access to the view being created or composed.
pub struct ViewData<'r, 'a> {
    pub(crate) name: &'r str,
    pub(crate) request: &'r RequestContext<'a>,
    pub(crate) evaluator: &'r Evaluator<'a>,
}

impl<'a> ViewData<'_, 'a> {
    /// Returns the logical view name.
    pub fn name(&self) -> &str {
        self.name
    }

    /// Returns the request facts and host-set request extensions.
    pub fn request(&self) -> &RequestContext<'a> {
        self.request
    }

    /// Returns an existing field, including values supplied by earlier hooks.
    pub fn get(&self, field: &str) -> Option<Value<'a>> {
        self.evaluator.lookup(field)
    }
}

pub(crate) type DisplayHandler = Arc<dyn Fn(&Value<'_>) -> String + Send + Sync>;
type DisplayHandlers = IndexMap<String, DisplayHandler>;
type ViewCallback =
    Box<dyn for<'a> Fn(ViewData<'_, 'a>, &DisplayHandlers) -> Result<ValueMap<'a>> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ViewEvent {
    pub(crate) pattern: String,
    pub(crate) describe: fn(&mut TypeRegistry) -> TypeDesc,
    run: Arc<ViewCallback>,
}

impl ViewEvent {
    pub(crate) fn register<I, P, F, T>(patterns: I, callback: F) -> Vec<Self>
    where
        I: IntoIterator<Item = P>,
        P: AsRef<str>,
        T: Shape + Serialize,
        F: for<'a> Fn(ViewData<'_, 'a>) -> T + Send + Sync + 'static,
    {
        let run: Arc<ViewCallback> = Arc::new(Box::new(move |view, handlers| {
            display_data(&callback(view), handlers)
        }));
        patterns
            .into_iter()
            .map(|pattern| Self {
                pattern: normalize(pattern.as_ref()),
                describe: T::serialize_shape,
                run: run.clone(),
            })
            .collect()
    }

    pub(crate) fn run<'a>(
        &self,
        name: &str,
        evaluator: &Evaluator<'a>,
        request: &RequestContext<'a>,
        display: &DisplayHandlers,
    ) -> Result<ValueMap<'a>> {
        (self.run)(
            ViewData {
                name,
                evaluator,
                request,
            },
            display,
        )
    }
}

pub(crate) fn normalize(name: &str) -> String {
    name.replace('/', ".")
}

pub(crate) fn matching<'a>(
    events: &'a [ViewEvent],
    name: &'a str,
) -> impl Iterator<Item = &'a ViewEvent> {
    events
        .iter()
        .filter(move |event| event.pattern == name)
        .chain(
            events
                .iter()
                .filter(move |event| event.pattern.contains('*') && wildcard(&event.pattern, name)),
        )
}

fn wildcard(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(mut name) = name.strip_prefix(start) else {
        return false;
    };
    let mut parts = rest.split('*').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return name.ends_with(part);
        }
        let Some((_, rest)) = name.split_once(part) else {
            return false;
        };
        name = rest;
    }
    true
}

pub(crate) fn display_data<'a, T: Shape + Serialize>(
    data: &T,
    handlers: &DisplayHandlers,
) -> Result<ValueMap<'a>> {
    let raw = serialize_model(data, false)
        .map_err(|mut error| {
            error.message = format!("invalid view data: {error}");
            error
        })?
        .value;
    let mut registry = TypeRegistry::default();
    let shape = T::serialize_shape(&mut registry);
    match convert(
        raw,
        Some(&shape),
        &registry,
        handlers,
        0,
        crate::data_json::MAX_DEPTH,
    )? {
        Value::Map(fields) => Ok(fields),
        _ => Err(fault("a view data shape must serialize to an object")),
    }
}

fn convert<'a>(
    raw: serde_json::Value,
    shape: Option<&TypeDesc>,
    registry: &TypeRegistry,
    handlers: &DisplayHandlers,
    depth: usize,
    remaining: usize,
) -> Result<Value<'a>> {
    use serde_json::Value as Json;

    let container_depth = remaining;
    let remaining = if matches!(raw, Json::Array(_) | Json::Object(_)) {
        remaining
            .checked_sub(1)
            .ok_or_else(crate::value::owned_data_depth_error)?
    } else {
        remaining
    };
    let shape = resolve(shape, registry);
    let next_depth = depth + 1;
    if let Some(TypeDesc::Display { name, ty }) = shape
        && let Some(handler) = handlers.get(*name)
        && !raw.is_null()
        && depth < 128
    {
        return Ok(Value::object(DisplayValue {
            value: convert(
                raw,
                Some(ty),
                registry,
                handlers,
                next_depth,
                container_depth,
            )?,
            handler: handler.clone(),
        }));
    }
    Ok(match raw {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(value),
        Json::Number(value) => match value.as_i64() {
            Some(value) => Value::Int(value),
            None => Value::Float(value.as_f64().unwrap_or(f64::INFINITY)),
        },
        Json::String(value) => Value::string(value),
        Json::Array(values) => Value::List(
            values
                .into_iter()
                .enumerate()
                .map(|(index, item)| {
                    let item_shape = match shape {
                        Some(TypeDesc::List { element, .. }) => Some(element.as_ref()),
                        Some(TypeDesc::Tuple(elements)) => elements.get(index).map(|el| &el.ty),
                        _ => None,
                    };
                    convert(item, item_shape, registry, handlers, next_depth, remaining)
                })
                .collect::<Result<_>>()?,
        ),
        Json::Object(fields) => Value::Map(
            fields
                .into_iter()
                .map(|(key, item)| {
                    let item_shape = field_shape(shape, &key, registry, 0);
                    let value =
                        convert(item, item_shape, registry, handlers, next_depth, remaining)?;
                    Ok((key, value))
                })
                .collect::<Result<_>>()?,
        ),
    })
}

fn resolve<'a>(
    mut shape: Option<&'a TypeDesc>,
    registry: &'a TypeRegistry,
) -> Option<&'a TypeDesc> {
    for _ in 0..128 {
        shape = match shape? {
            TypeDesc::Ref(name) => registry
                .get(name, Direction::Serialize)
                .map(|named| &named.ty),
            TypeDesc::Option(inner) => Some(inner),
            _ => return shape,
        }
    }
    None
}

fn field_shape<'a>(
    shape: Option<&'a TypeDesc>,
    key: &str,
    registry: &'a TypeRegistry,
    depth: usize,
) -> Option<&'a TypeDesc> {
    if depth >= 128 {
        return None;
    }
    match resolve(shape, registry)? {
        TypeDesc::Map { value, .. } => Some(value),
        TypeDesc::Struct(fields) => fields
            .iter()
            .find(|field| !field.flatten && field.name == key)
            .map(|field| &field.ty)
            .or_else(|| {
                fields
                    .iter()
                    .filter(|field| field.flatten)
                    .find_map(|field| field_shape(Some(&field.ty), key, registry, depth + 1))
            }),
        _ => None,
    }
}

struct DisplayValue<'a> {
    value: Value<'a>,
    handler: DisplayHandler,
}

impl fmt::Debug for DisplayValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(formatter)
    }
}

impl<'a> Object<'a> for DisplayValue<'a> {
    fn type_name(&self) -> &'static str {
        self.value.type_name()
    }

    fn underlying(&self) -> Option<&Value<'a>> {
        Some(&self.value)
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.value.field(name)
    }

    fn display(&self) -> Result<String> {
        Ok((self.handler)(&self.value))
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        self.value.entries(limit)
    }

    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        crate::encode::JsonValue::json_kind(&self.value)
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        crate::library::method(name, &self.value, args)
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        crate::library::method_with_limits(name, &self.value, args, limits.work_only())
    }
}
