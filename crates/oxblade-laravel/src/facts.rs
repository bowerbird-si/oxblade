use laravel::context::{self, Context};
use laravel::view::Template;
use oxblade::Html;
use serde_json::{Map, Value};

use crate::{fail, route_is, routing::ROUTE_ALIAS_KEY, trust::data_field};

/// Synchronous request facts available to a Blade render.
pub struct RequestFacts<'a, 'template> {
    template: &'a Template<'template>,
}

impl<'a, 'template> RequestFacts<'a, 'template> {
    /// Reads facts from the given template and its data layers.
    pub fn new(template: &'a Template<'template>) -> Self {
        Self { template }
    }

    /// The template's session token. Fails when rendering without a session.
    pub fn csrf_token(&self) -> laravel::Result<String> {
        self.template
            .session()
            .map(|session| session.token())
            .ok_or_else(|| fail("this template has no session for csrf_token()"))
    }

    /// A trusted hidden input carrying the template's session token.
    pub fn csrf_field(&self) -> laravel::Result<Html> {
        let token = escape_form_value(&self.csrf_token()?);
        Ok(Html::new(format!(
            r#"<input type="hidden" name="_token" value="{token}" autocomplete="off">"#
        )))
    }

    /// Returns old input from the view first, then from the session's flashed input.
    ///
    /// This clones the selected value. Custom engines must supply bounded old input.
    pub fn old(&self, path: &str) -> Option<Value> {
        self.template
            .old_input()
            .and_then(|input| input_at(input, path))
            .cloned()
            .or_else(|| self.template.session()?.old(path))
    }

    /// The first validation message for a field in the default or a named bag.
    pub fn error(&self, field: &str, bag: Option<&str>) -> Option<&str> {
        let layers = self.template.data_layers();
        let errors = match bag {
            None => data_field(layers, "errors"),
            Some(bag) => data_field(layers, "form_errors")?.get(bag),
        }?;
        errors.get(field)?.as_array()?.first()?.as_str()
    }

    /// Returns a non-null value from the template's session for the session directive.
    pub fn session(&self, key: &str) -> Option<Value> {
        self.template
            .session()?
            .get(key)
            .filter(|value: &Value| !value.is_null())
    }

    /// Returns a visible framework context value for the context directive.
    pub fn context(&self, key: &str) -> Option<Value> {
        Context::current()?;
        context::get(key)
    }

    /// Whether the shared user, or the selected entry in a guard map, is non-null.
    pub fn authenticated(&self, user_field: Option<&str>, guard: Option<&str>) -> bool {
        let user = data_field(
            self.template.data_layers(),
            user_field.unwrap_or("auth_user"),
        );
        let selected = match guard {
            Some(guard) => user.and_then(|users| users.get(guard)),
            None => user,
        };
        selected.is_some_and(|user| !user.is_null())
    }

    /// Whether the application shared this feature as enabled.
    pub fn feature(&self, name: &str) -> bool {
        self.template
            .data_layers()
            .request
            .get("features")
            .and_then(|features| features.get(name))
            .and_then(Value::as_bool)
            .unwrap_or_default()
    }

    /// The configured application environment.
    pub fn environment(&self) -> &str {
        self.template.config().app.env.as_str()
    }

    /// Whether the template runs in the configured production environment.
    pub fn production(&self) -> bool {
        self.template.config().app.env.is_production()
    }

    /// Whether the request's shared route alias matches a pattern.
    pub fn route_is(&self, pattern: &str) -> bool {
        let alias = self
            .template
            .data_layers()
            .request
            .get(ROUTE_ALIAS_KEY)
            .and_then(Value::as_str);
        route_is(alias, pattern)
    }
}

/// Builds the trusted hidden input for Blade's method directive.
///
/// ```
/// use oxblade_laravel::method_field;
///
/// assert_eq!(
///     method_field("DELETE").as_str(),
///     r#"<input type="hidden" name="_method" value="DELETE">"#
/// );
/// ```
pub fn method_field(method: &str) -> Html {
    let escaped = escape_form_value(method);
    Html::new(format!(
        r#"<input type="hidden" name="_method" value="{escaped}">"#
    ))
}

pub(crate) fn input_at<'a>(input: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    if let Some(value) = input.get(path) {
        return Some(value);
    }
    let mut parts = path.split('.');
    let mut node = input.get(parts.next()?)?;
    for part in parts {
        node = match node {
            Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
            Value::Object(object) => object.get(part)?,
            _ => return None,
        };
    }
    Some(node)
}

fn escape_form_value(value: &str) -> String {
    oxblade::encode::e(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_input_prefers_an_exact_dotted_key_even_when_null() {
        let input =
            serde_json::json!({"prefs.city": null, "prefs": {"city": "nested", "ids": [42]}});
        let input = input.as_object().unwrap();
        assert_eq!(input_at(input, "prefs.city"), Some(&Value::Null));
        assert_eq!(input_at(input, "prefs.ids.0"), Some(&Value::from(42)));
        assert_eq!(input_at(input, "prefs.ids.1"), None);
    }
}
