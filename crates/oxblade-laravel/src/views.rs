use std::cell::RefCell;

use laravel::{
    context::Context,
    view::{Html, View},
};
use serde::Serialize;
use serde_json::Value;

use crate::{fail, trust::serialization_error};

pub(crate) const VIEW_OPERATION: &str = "__oxblade_view_operation";

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum Operation {
    Fragments(Option<Vec<String>>),
    Sections,
    Each,
}

/// Checks whether the active framework finder can resolve a view.
pub fn exists(name: &str) -> bool {
    Context::current().is_some() && laravel::view::exists(name)
}

/// Builds a view for the first candidate present in the active framework finder.
///
/// Serializes plain view data with oxblade's depth limit. Custom serialization and destruction
/// must be stack-safe. Pass `&data` if you need to dispose of the input yourself.
#[track_caller]
pub fn first(names: &[&str], data: impl Serialize) -> laravel::Result<View> {
    let name = names
        .iter()
        .copied()
        .find(|name| exists(name))
        .ok_or_else(|| fail("no candidate views exist"))?;
    let data = oxblade::data_json::serialize_model(&data, false).map_err(|error| {
        serialization_error(error, || format!("view '{name}': could not serialize data"))
    })?;
    Ok(laravel::view::view(name, data.value))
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

/// What to render when a repeated view receives an empty collection.
pub enum EachFallback<'a> {
    /// Render this named view.
    View(&'a str),
    /// Return already trusted markup, subject to the selected Blade engine's output budget.
    Html(Html),
}

pub(crate) enum EachInput {
    Items { items: Value, binding: String },
    Html(Html),
}

thread_local! {
    static EACH_INPUT: RefCell<Option<EachInput>> = const { RefCell::new(None) };
}

pub(crate) fn take_each_input() -> Option<EachInput> {
    EACH_INPUT.with(|slot| slot.borrow_mut().take())
}

struct RestoreEach(Option<EachInput>);

impl Drop for RestoreEach {
    fn drop(&mut self) {
        EACH_INPUT.with(|slot| slot.replace(self.0.take()));
    }
}

/// Renders a Blade partial with an item and its key for each element of a serialized list or map.
///
/// Pass owned JSON so the collection can reach the renderer without being serialized or copied
/// again. The partial retains shared request data and receives isolated item bindings.
/// For an HTML fallback, `name` selects the Blade engine whose limits apply, even when empty.
pub fn render_each(
    name: &str,
    items: Value,
    binding: &str,
    empty: Option<EachFallback<'_>>,
) -> laravel::Result<Html> {
    let is_empty = match &items {
        Value::Array(values) => values.is_empty(),
        Value::Object(values) => values.is_empty(),
        _ => return Err(fail("render_each expects a list or map")),
    };
    let input = if is_empty {
        match empty {
            Some(EachFallback::View(name)) => return render(&laravel::view::view(name, ())),
            Some(EachFallback::Html(html)) => EachInput::Html(html),
            None => return Ok(Html::raw("")),
        }
    } else {
        let items = crate::input::check_owned(items)?;
        EachInput::Items {
            items,
            binding: binding.into(),
        }
    };
    // Framework views only carry JSON data and markup. Pass the owned payload through this
    // synchronous call and give the framework a small operation marker.
    let _restore = RestoreEach(EACH_INPUT.with(|slot| slot.replace(Some(input))));
    run(&laravel::view::view(name, ()), Operation::Each)
}

/// Renders a Blade view once and returns the section names and captured markup in order.
///
/// The supplied view must have bounded data and attached old input because it is cloned
/// before rendering.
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
/// Pass `None` to select all fragments in capture order. The supplied view must have bounded
/// data and attached old input because it is cloned before rendering the captures.
pub fn fragments(view: &View, names: Option<&[&str]>) -> laravel::Result<Html> {
    fragments_if(true, view, names)
}

/// Renders the selected Blade fragments if the condition holds, or renders the view normally.
///
/// For the input requirements when rendering captures, see [`fragments`].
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
