use oxblade::{
    encode::{ArrayKey, JsonKind, JsonValue},
    error::{Error, ErrorKind, Result},
    value::{Arg, Object, Value, ValueMap},
};
use serde_json::Value as Json;
use std::fmt;

use super::{InvalidPaginator, PageElement, PaginatorKind, PaginatorView};
/// Connects paginator views to the environment rendering the surrounding template.
pub trait PaginationRuntime<'a> {
    /// Renders the selected link view with its paginator and pagination window.
    fn render_links(&self, name: &str, data: ValueMap<'a>) -> Result<String>;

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

fn fault(message: impl Into<String>) -> Error {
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
            for (key, value) in data.entries(100_000)? {
                fields.insert(key.display()?, value);
            }
        }
        fields.insert("paginator".to_owned(), Value::object(self.clone()));
        if self.view.kind() == PaginatorKind::LengthAware {
            let elements = links
                .elements()
                .map(|(key, element)| (key as i64, Value::object(Element(element))))
                .collect();
            fields.insert(
                "elements".to_owned(),
                Value::object(NumberedEntries(elements)),
            );
        }
        self.runtime.render_links(&name, fields).map(Value::html)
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
                ("count", []) => number(view.count() as u64)?,
                ("is_empty", []) => Value::Bool(view.count() == 0),
                ("is_not_empty", []) => Value::Bool(view.count() != 0),
                ("items", []) => Value::List(
                    self.entries(100_000)?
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
                ("previous_page_url", []) => {
                    view.previous_page_url().map_or(Value::Null, Value::string)
                }
                ("next_page_url", []) => view.next_page_url().map_or(Value::Null, Value::string),
                ("url", [Arg::Value(page)]) => {
                    view.url(integer(page)?).map_or(Value::Null, Value::string)
                }
                ("get_url_range", [Arg::Value(start), Arg::Value(end)]) => {
                    let start = integer(start)?;
                    let end = integer(end)?;
                    if i128::from(end) - i128::from(start) >= 100_000 {
                        return Err(fault(
                            "pagination URL range exceeds the collection expansion limit",
                        ));
                    }
                    match view.get_url_range(start, end) {
                        Some(range) => page_entries(range)?,
                        None => Value::Null,
                    }
                }
                ("on_each_side", [Arg::Value(side)]) => {
                    let side = u64::try_from(integer(side)?)
                        .map_err(|_| fault("pagination side must be non-negative"))?;
                    if side >= 50_000 {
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
                    return Err(fault(format!(
                        "unknown paginator method or arguments for '{name}'"
                    )));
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
struct Element<'a>(PageElement<'a>);

impl<'a> Object<'a> for Element<'a> {
    fn type_name(&self) -> &'static str {
        "pagination element"
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        match (name, args.as_slice()) {
            ("is_gap", []) => Some(Ok(Value::Bool(self.0.is_gap()))),
            ("pages", []) => Some(page_entries(self.0.pages().into_iter().flatten())),
            _ => None,
        }
    }
}

fn page_entries<'a>(pages: impl Iterator<Item = (i128, String)>) -> Result<Value<'a>> {
    let entries = pages
        .take(100_001)
        .enumerate()
        .map(|(index, (page, url))| {
            if index == 100_000 {
                return Err(fault(
                    "pagination window exceeds the collection expansion limit",
                ));
            }
            let page = i64::try_from(page).map_err(|_| fault("pagination page exceeds i64"))?;
            Ok((page, Value::string(url)))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::object(NumberedEntries(entries)))
}

#[derive(Debug)]
struct NumberedEntries<'a>(Vec<(i64, Value<'a>)>);

impl<'a> Object<'a> for NumberedEntries<'a> {
    fn type_name(&self) -> &'static str {
        "map"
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
