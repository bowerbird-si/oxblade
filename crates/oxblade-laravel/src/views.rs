use laravel::{
    context::Context,
    view::{Html, IntoViewData, View},
};
use serde::Serialize;
use serde_json::Value;

use crate::fail;

pub(crate) const VIEW_OPERATION: &str = "__oxblade_view_operation";

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum Operation {
    Fragments(Option<Vec<String>>),
    Sections,
    Each { binding: String, items: Value },
}

/// Checks whether the active framework finder can resolve a view.
pub fn exists(name: &str) -> bool {
    Context::current().is_some() && laravel::view::exists(name)
}

/// Builds a view for the first candidate present in the active framework finder.
#[track_caller]
pub fn first(names: &[&str], data: impl IntoViewData) -> laravel::Result<View> {
    let name = names
        .iter()
        .copied()
        .find(|name| exists(name))
        .ok_or_else(|| fail(format!("none of these views exists: {}", names.join(", "))))?;
    Ok(laravel::view::view(name, data))
}

/// Renders a child in the current request and attaches its trusted markup to the parent.
pub fn nest(parent: View, key: impl Into<String>, child: &View) -> laravel::Result<View> {
    Ok(parent.with_html(key, render(child)?))
}

/// Renders a view when the condition is true, or returns empty markup.
pub fn render_when(condition: bool, view: &View) -> laravel::Result<Html> {
    if condition {
        render(view)
    } else {
        Ok(Html::raw(""))
    }
}

/// Renders a view when the condition is false, or returns empty markup.
pub fn render_unless(condition: bool, view: &View) -> laravel::Result<Html> {
    render_when(!condition, view)
}

/// Renders a Blade partial with an item and its key for each element of a serialized list or map.
///
/// The repeated view keeps application and request data. Empty input renders a fallback view,
/// trusted text prefixed with `raw|`, or empty markup when no fallback is supplied.
pub fn render_each(
    name: &str,
    items: impl Serialize,
    binding: &str,
    empty: Option<&str>,
) -> laravel::Result<Html> {
    let items = serde_json::to_value(items)?;
    let is_empty = match &items {
        Value::Array(values) => values.is_empty(),
        Value::Object(values) => values.is_empty(),
        _ => return Err(fail("render_each expects a list or map")),
    };
    if is_empty {
        return match empty {
            Some(name) => match name.strip_prefix("raw|") {
                Some(raw) => Ok(Html::raw(raw)),
                None => render(&laravel::view::view(name, ())),
            },
            None => Ok(Html::raw("")),
        };
    }
    run(
        &laravel::view::view(name, ()),
        Operation::Each {
            binding: binding.into(),
            items,
        },
    )
}

/// Renders a Blade view once and returns the section names and captured markup in order.
pub fn render_sections(view: &View) -> laravel::Result<Vec<(String, Html)>> {
    let rendered = run(view, Operation::Sections)?;
    let sections: Vec<(String, String)> = serde_json::from_str(rendered.as_str())?;
    Ok(sections
        .into_iter()
        .map(|(name, markup)| (name, Html::raw(markup)))
        .collect())
}

/// Renders a Blade view once and concatenates the requested fragments in order.
///
/// Pass `None` to select all fragments in capture order.
pub fn fragments(view: &View, names: Option<&[&str]>) -> laravel::Result<Html> {
    fragments_if(true, view, names)
}

/// Renders the selected Blade fragments if the condition holds, or renders the view normally.
pub fn fragments_if(condition: bool, view: &View, names: Option<&[&str]>) -> laravel::Result<Html> {
    if !condition {
        return render(view);
    }
    if names.is_some_and(<[&str]>::is_empty) {
        return Ok(Html::raw(""));
    }
    run(
        view,
        Operation::Fragments(names.map(|names| names.iter().map(|name| (*name).into()).collect())),
    )
}

const OPERATION_RESPONSE: &str = "\0oxblade-view:";

pub(crate) fn operation_response(body: String) -> Html {
    Html::raw(format!("{OPERATION_RESPONSE}{body}"))
}

fn run(view: &View, operation: Operation) -> laravel::Result<Html> {
    let wire = serde_json::to_string(&operation)?;
    let output = render(&view.clone().with_html(VIEW_OPERATION, Html::raw(wire)))?;
    output
        .as_str()
        .strip_prefix(OPERATION_RESPONSE)
        .map(|body| Html::raw(body.to_owned()))
        .ok_or_else(|| fail("the selected view was not rendered by the Blade engine"))
}

fn render(view: &View) -> laravel::Result<Html> {
    Context::current()
        .ok_or_else(|| fail("rendering a view requires a Laravel application context"))?;
    view.render()
}
