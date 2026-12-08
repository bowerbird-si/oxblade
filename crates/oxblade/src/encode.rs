//! Laravel Blade's HTML, JSON and JavaScript encoders.
//!
//! The JavaScript wrapper follows Laravel's MIT-licensed `Illuminate\Support\Js`.

mod html;
mod json;

pub use html::{e, e_with_double_encode, escape_html_bytes};
pub(crate) use html::{escape_attribute_parts, escape_parts};
pub use json::{
    ArrayKey, EncodeError, Entries, JsonFlags, JsonKind, JsonValue, js, json, json_with_work,
};
#[doc(hidden)]
pub use json::{OwnedArrayKey, OwnedJsonContainer, OwnedJsonNode, OwnedJsonStep};

pub(crate) use json::{EncodingLimits, encode_js, encode_json};
