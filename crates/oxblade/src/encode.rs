//! Laravel Blade's HTML, JSON and JavaScript encoders.
//!
//! The JavaScript wrapper follows Laravel's MIT-licensed `Illuminate\Support\Js`.
//!
//! ```
//! use oxblade::encode::{JsonFlags, e, e_with_double_encode, js, json};
//! use serde_json::json as json_value;
//!
//! assert_eq!(e("<a & \"b\">"), "&lt;a &amp; &quot;b&quot;&gt;");
//! assert_eq!(e_with_double_encode("&amp;", false), "&amp;");
//!
//! let payload = json_value!({ "tag": "</script>" });
//! let encoded = json(&payload, None, None)?;
//! assert_eq!(encoded, r#"{"tag":"\u003C\/script\u003E"}"#);
//! assert!(js(&payload, JsonFlags::default(), None)?.starts_with("JSON.parse("));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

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
