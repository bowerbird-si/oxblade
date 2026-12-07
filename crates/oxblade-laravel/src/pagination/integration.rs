use oxblade::{
    encode::{ArrayKey, JsonKind, JsonValue},
    engine::Limits,
    error::{Error, ErrorKind, Result},
    implicit::AdapterVariable,
    value::{Arg, Object, Value, ValueMap},
};
use serde_json::Value as Json;
use std::fmt;

use super::{InvalidPaginator, PageElement, PaginatorKind, PaginatorView, urls::QueryArgument};
/// Connects paginator views to the environment rendering the surrounding template.
pub trait PaginationRuntime<'a> {
    /// Renders the selected link view with its paginator and pagination window.
    fn render_links(&self, name: &str, data: ValueMap<'a>) -> Result<String>;

    /// Renders the selected link view as a template value, preserving deferred
    /// structural marker sites when the outer render is marked.
    fn render_links_value(&self, name: &str, data: ValueMap<'a>) -> Result<Value<'a>> {
        self.render_links(name, data).map(Value::html)
    }

    /// Returns the limits used by pagination materialization.
    fn limits(&self) -> Limits {
        Limits::default()
    }

    /// Converts a wire field, preserving the caller's data and trust policy.
    fn value(&'a self, wire: &'a Json) -> Value<'a> {
        Value::Json(wire)
    }
}

/// Wraps a framework paginator payload for method calls and iteration in Blade.
pub fn template_value<'a>(
    wire: &'a Json,
    runtime: &'a dyn PaginationRuntime<'a>,
) -> std::result::Result<Value<'a>, InvalidPaginator> {
    Ok(Value::object(PaginatorObject {
        view: PaginatorView::from_json(wire)?,
        wire,
        runtime,
    }))
}

pub(super) fn fault(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

fn string<'a>(value: &'a Value<'_>) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| fault("expected a pagination view name"))
}

#[derive(Clone)]
struct PaginatorObject<'a> {
    view: PaginatorView<'a>,
    wire: &'a Json,
    runtime: &'a dyn PaginationRuntime<'a>,
}

impl fmt::Debug for PaginatorObject<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Paginator")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a> PaginatorObject<'a> {
    fn links(&self, view: Option<&str>, data: Option<&Value<'a>>) -> Result<Value<'a>> {
        let links = self.view.links();
        let name = view.map_or_else(|| format!("pagination::{}", links.view()), str::to_owned);
        let mut fields = ValueMap::new();
        if let Some(data) = data {
            if data.type_name() != "map" {
                return Err(fault("paginator links data must be a map"));
            }
            for (key, value) in data.entries(self.runtime.limits().expansion)? {
                fields.insert(key.display()?, value);
            }
        }
        AdapterVariable::Paginator.bind(&mut fields, Value::object(self.clone()));
        if self.view.kind() == PaginatorKind::LengthAware {
            let elements = links
                .elements()
                .map(|(key, element)| {
                    (
                        key as i64,
                        Value::object(Element(element, self.runtime.limits())),
                    )
                })
                .collect();
            AdapterVariable::Elements.bind(&mut fields, Value::object(NumberedEntries(elements)));
        }
        self.runtime.render_links_value(&name, fields)
    }
}

impl<'a> Object<'a> for PaginatorObject<'a> {
    fn type_name(&self) -> &'static str {
        "paginator"
    }

    fn field(&self, field: &str) -> Option<Value<'a>> {
        self.wire.get(field).map(|value| self.runtime.value(value))
    }

    fn json_kind(&self) -> JsonKind<'_> {
        self.wire.json_kind()
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.view.count() > limit {
            return Err(fault("paginator exceeds the collection expansion limit"));
        }
        self.view
            .items()
            .iter()
            .enumerate()
            .map(|(index, item)| Ok((number(index as u64)?, self.runtime.value(item))))
            .collect()
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        let view = &self.view;
        Some((|| {
            Ok(match (name, args.as_slice()) {
                ("count" | "len", []) => number(view.count() as u64)?,
                ("is_empty", []) => Value::Bool(view.count() == 0),
                ("is_not_empty", []) => Value::Bool(view.count() != 0),
                ("items", []) => Value::List(
                    self.entries(self.runtime.limits().expansion)?
                        .into_iter()
                        .map(|(_, item)| item)
                        .collect(),
                ),
                ("total", []) => optional_number(view.total())?,
                ("per_page", []) => number(view.per_page())?,
                ("current_page", []) => optional_number(view.current_page())?,
                ("last_page", []) => optional_number(view.last_page())?,
                ("first_item", []) => optional_number(view.first_item())?,
                ("last_item", []) => optional_number(view.last_item())?,
                ("has_pages", []) => Value::Bool(view.has_pages()),
                ("has_more_pages", []) => Value::Bool(view.has_more_pages()),
                ("on_first_page", []) => Value::Bool(view.on_first_page()),
                ("on_last_page", []) => Value::Bool(view.on_last_page()),
                ("previous_page_url", []) => view
                    .previous_url()
                    .map_or(Value::Null, |url| Value::string(url.to_owned())),
                ("next_page_url", []) => view
                    .next_url()
                    .map_or(Value::Null, |url| Value::string(url.to_owned())),
                ("url", [Arg::Value(page)]) => {
                    view.url(integer(page)?).map_or(Value::Null, Value::string)
                }
                ("fragment", []) => view
                    .fragment()
                    .map_or(Value::Null, |value| Value::string(value.to_owned())),
                ("fragment", [Arg::Value(value)]) if value.is_null() => view
                    .fragment()
                    .map_or(Value::Null, |value| Value::string(value.to_owned())),
                ("fragment", [Arg::Value(value)]) => {
                    let fragment = value
                        .as_str()
                        .ok_or_else(|| fault("pagination fragment must be text"))?;
                    if fragment.len() > self.runtime.limits().output {
                        return Err(fault("pagination fragment output limit exceeded"));
                    }
                    let mut paginator = self.clone();
                    paginator.view.set_fragment(fragment);
                    Value::object(paginator)
                }
                ("appends", [Arg::Value(key)] | [Arg::Value(key), Arg::Value(_)])
                    if key.is_null() =>
                {
                    Value::object(self.clone())
                }
                ("appends", [Arg::Value(map)] | [Arg::Value(map), Arg::Value(_)])
                    if matches!(map.type_name(), "map" | "list") =>
                {
                    let mut limits = self.runtime.limits();
                    let arguments = map
                        .entries(limits.expansion)?
                        .into_iter()
                        .map(|(key, value)| {
                            QueryArgument::new(&key.display()?, &value, &mut limits)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let mut paginator = self.clone();
                    paginator.view.append_query(&arguments);
                    Value::object(paginator)
                }
                ("appends", [Arg::Value(key)] | [Arg::Value(key), Arg::Value(_)]) => {
                    let key = key
                        .as_str()
                        .ok_or_else(|| fault("pagination query key must be text"))?;
                    let value = match args.as_slice() {
                        [_, Arg::Value(value)] => value,
                        _ => &Value::Null,
                    };
                    let mut paginator = self.clone();
                    paginator.view.append_query(&[QueryArgument::new(
                        key,
                        value,
                        &mut self.runtime.limits(),
                    )?]);
                    Value::object(paginator)
                }
                ("get_url_range", [Arg::Value(start), Arg::Value(end)]) => {
                    let start = integer(start)?;
                    let end = integer(end)?;
                    let limit = self.runtime.limits().expansion;
                    if (i128::from(end) - i128::from(start)).unsigned_abs() >= limit as u128 {
                        return Err(fault(
                            "pagination URL range exceeds the collection expansion limit",
                        ));
                    }
                    match view.get_url_range(start, end) {
                        Some(range) => page_entries(range, self.runtime.limits())?,
                        None => Value::Null,
                    }
                }
                ("on_each_side", [Arg::Value(side)]) => {
                    let side = u64::try_from(integer(side)?)
                        .map_err(|_| fault("pagination side must be non-negative"))?;
                    if side.saturating_mul(2) >= self.runtime.limits().expansion as u64 {
                        return Err(fault(
                            "pagination window exceeds the collection expansion limit",
                        ));
                    }
                    Value::object(Self {
                        view: view.clone().on_each_side(side),
                        ..self.clone()
                    })
                }
                ("links", []) => self.links(None, None)?,
                ("links", [Arg::Value(name)]) => self.links(Some(string(name)?), None)?,
                ("links", [Arg::Value(name), Arg::Value(data)]) => {
                    self.links(Some(string(name)?), Some(data))?
                }
                _ => {
                    return Err(fault("unknown paginator method or arguments"));
                }
            })
        })())
    }
}

fn number<'a>(value: u64) -> Result<Value<'a>> {
    i64::try_from(value)
        .map(Value::Int)
        .map_err(|_| fault("pagination number exceeds i64"))
}

fn optional_number<'a>(value: Option<u64>) -> Result<Value<'a>> {
    match value {
        Some(value) => Ok(Value::Int(
            i64::try_from(value).map_err(|_| fault("pagination number exceeds i64"))?,
        )),
        None => Ok(Value::Null),
    }
}

fn integer(value: &Value<'_>) -> Result<i64> {
    match value.scalar() {
        Value::Int(value) => Ok(value),
        _ => Err(fault("pagination argument must be an integer")),
    }
}

#[derive(Debug)]
struct Element<'a>(PageElement<'a>, Limits);

impl<'a> Object<'a> for Element<'a> {
    fn type_name(&self) -> &'static str {
        "pagination element"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        match (name, args.as_slice()) {
            ("is_gap", []) => Some(Ok(Value::Bool(self.0.is_gap()))),
            ("pages", []) => Some(page_entries(self.0.pages().into_iter().flatten(), self.1)),
            _ => None,
        }
    }
}

fn page_entries<'a>(
    pages: impl Iterator<Item = (i128, String)>,
    limits: Limits,
) -> Result<Value<'a>> {
    let limit = limits.expansion;
    if pages.size_hint().0 > limit {
        return Err(fault(
            "pagination window exceeds the collection expansion limit",
        ));
    }
    let mut bytes = limits.output;
    let entries = pages
        .take(limit.saturating_add(1))
        .enumerate()
        .map(|(index, (page, url))| {
            if index == limit {
                return Err(fault(
                    "pagination window exceeds the collection expansion limit",
                ));
            }
            bytes = bytes
                .checked_sub(url.len())
                .ok_or_else(|| fault("pagination URL output limit exceeded"))?;
            let page = i64::try_from(page).map_err(|_| fault("pagination page exceeds i64"))?;
            Ok((page, Value::string(url)))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::object(NumberedEntries(entries)))
}

// Page ranges are ordered in either direction and pagination window keys are ascending.
#[derive(Debug)]
struct NumberedEntries<'a>(Vec<(i64, Value<'a>)>);

impl<'a> NumberedEntries<'a> {
    fn lookup(&self, page: i64) -> Option<&Value<'a>> {
        let descending = self.0.first()?.0 > self.0.last()?.0;
        let index = self
            .0
            .binary_search_by(|(key, _)| {
                if descending {
                    page.cmp(key)
                } else {
                    key.cmp(&page)
                }
            })
            .ok()?;
        Some(&self.0[index].1)
    }
}

impl<'a> Object<'a> for NumberedEntries<'a> {
    fn type_name(&self) -> &'static str {
        "map"
    }

    fn field(&self, field: &str) -> Option<Value<'a>> {
        let page = field.parse::<i64>().ok()?;
        if page.to_string() != field {
            return None;
        }
        self.lookup(page).cloned()
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        match (name, args.as_slice()) {
            ("len", []) => Some(number(self.0.len() as u64)),
            ("is_empty", []) => Some(Ok(Value::Bool(self.0.is_empty()))),
            ("is_not_empty", []) => Some(Ok(Value::Bool(!self.0.is_empty()))),
            ("get", [Arg::Value(page)]) => {
                Some(integer(page).map(|page| self.lookup(page).cloned().unwrap_or(Value::Null)))
            }
            ("get", [Arg::Value(page), Arg::Value(default)]) => {
                Some(integer(page).map(|page| self.lookup(page).unwrap_or(default).clone()))
            }
            ("contains_key", [Arg::Value(page)]) => {
                Some(integer(page).map(|page| Value::Bool(self.lookup(page).is_some())))
            }
            ("values", []) => Some(Ok(Value::List(
                self.0.iter().map(|(_, value)| value.clone()).collect(),
            ))),
            ("keys", []) => Some(Ok(Value::List(
                self.0.iter().map(|(key, _)| Value::Int(*key)).collect(),
            ))),
            _ => None,
        }
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(fault(
                "pagination entries exceed the collection expansion limit",
            ));
        }
        Ok(self
            .0
            .iter()
            .map(|(key, value)| (Value::Int(*key), value.clone()))
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Array(Box::new(
            self.0
                .iter()
                .map(|(key, value)| (ArrayKey::Integer(*key), value as &dyn JsonValue)),
        ))
    }
}
