//! Laravel Blade's HTML, JSON and JavaScript encoders.
//!
//! The JavaScript wrapper follows Laravel's MIT-licensed `Illuminate\Support\Js`.

mod html;
mod json;

pub use html::{e, e_with_double_encode, escape_html_bytes};
pub use json::{ArrayKey, EncodeError, Entries, JsonFlags, JsonKind, JsonValue, js, json};
