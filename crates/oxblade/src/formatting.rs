//! Laravel formatting and opt-in PHP semantics for template calls.
//!
//! The evaluator supplies the render clock through [function_with_clock] and attaches call-site
//! spans to errors returned here.
//!
//! ```
//! use oxblade::{engine::Environment, loader::MemoryLoader};
//! use serde_json::json;
//!
//! let views = MemoryLoader::new().view(
//!     "fmt",
//!     "{{ str::slug(title) }}|{{ number::abbreviate(views) }}|{{ php::number_format(price, 2) }}",
//! );
//! let env = Environment::builder(views).build();
//! let html = env.render_json(
//!     "fmt",
//!     &json!({ "title": "Hello World!", "views": 12000, "price": 19.5 }),
//! )?;
//! assert_eq!(html, "hello-world|12K|19.50");
//! # Ok::<(), oxblade::error::Error>(())
//! ```
mod arguments;
mod character_offsets;
mod dates;
mod json_predicate;
mod numbers;
#[doc(hidden)]
pub mod php_migration;
mod php_replacement;
mod php_strings;
mod php_values;
mod sprintf;
mod string_patterns;
mod string_prefix;
mod string_search;
mod strings;
mod wordwrap;

use crate::error::{Error, ErrorKind, Result};
use crate::library::CallLimits;
use crate::value::{Arg, Value};
use arguments::{Args, string};
use jiff::ZonedDateTime;

macro_rules! dispatch {
    ($name:expr, $args:ident, { $($pattern:pat => $min:tt ..= $max:tt, $body:expr;)+ }) => {
        match $name {
            $($pattern => Some((|| {
                $args.check($min, $max)?;
                $body
            })()),)+
            _ => None,
        }
    };
}

use dispatch;

/// Dispatches a Laravel string, number, or date method. An unknown method returns `None`.
pub fn method<'a>(
    name: &str,
    receiver: &Value<'a>,
    args: Vec<Arg<'a, '_>>,
) -> Option<Result<Value<'a>>> {
    method_with_limits(name, receiver, args, CallLimits::default())
}

pub(crate) fn method_with_limits<'a>(
    name: &str,
    receiver: &Value<'a>,
    mut args: Vec<Arg<'a, '_>>,
    limits: CallLimits<'_>,
) -> Option<Result<Value<'a>>> {
    if let Some(date) = dates::as_date(receiver) {
        return dates::method(name, date, Args::new(name, &args).with_limits(limits));
    }
    if let Some(receiver) = match receiver {
        Value::Int(number) => Some(Value::Int(*number)),
        Value::Float(number) => Some(Value::Float(*number)),
        Value::Json(value) if value.is_number() => Some(Value::Json(value)),
        _ => None,
    } && matches!(
        name,
        "format"
            | "format_with"
            | "file_size"
            | "file_size_with"
            | "percentage"
            | "percentage_with"
            | "currency"
            | "currency_with"
            | "abbreviate"
            | "abbreviate_with"
            | "for_humans"
            | "for_humans_with"
            | "ordinal"
            | "spell"
            | "spell_with"
            | "spell_ordinal"
    ) {
        args.insert(0, Arg::Value(receiver));
        return numbers::number(name, Args::new(name, &args).with_limits(limits));
    }
    let subject = string(receiver)?;
    if name == "transliterate_strict" {
        return Some(strings::transliterate_strict(Some(subject), args, limits));
    }
    if name == "replace_matches" {
        return Some(string_patterns::replace_matches(
            Some(subject),
            args,
            limits,
        ));
    }
    strings::method(name, subject, Args::new(name, &args).with_limits(limits))
}

#[cfg(feature = "check")]
pub(crate) fn date_unit_signature(name: &str) -> Option<(&str, bool, bool)> {
    let (operation, unit, overflow) = dates::describe_unit_method(name)?;
    Some((operation, unit.is_none(), overflow.is_some()))
}

/// Reads a property of a date. An unrecognized receiver or property returns `None`.
pub fn property<'a>(name: &str, receiver: &Value<'a>) -> Option<Result<Value<'a>>> {
    dates::property(name, dates::as_date(receiver)?)
}

/// Dispatches a formatting function without a render clock.
///
/// Clock-dependent operations return a render error. The evaluator uses [function_with_clock].
pub fn function<'a>(path: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
    call(path, args, None, CallLimits::default())
}

/// Dispatches a formatting function with the current render's clock.
pub fn function_with_clock<'a>(
    path: &str,
    args: Vec<Arg<'a, '_>>,
    clock: &dyn Fn() -> ZonedDateTime,
) -> Option<Result<Value<'a>>> {
    call(path, args, Some(clock), CallLimits::default())
}

pub(crate) fn call<'a>(
    path: &str,
    args: Vec<Arg<'a, '_>>,
    clock: Option<&dyn Fn() -> ZonedDateTime>,
    limits: CallLimits<'_>,
) -> Option<Result<Value<'a>>> {
    if path == "str::transliterate_strict" {
        return Some(strings::transliterate_strict(None, args, limits));
    }
    if path == "str::replace_matches" {
        return Some(string_patterns::replace_matches(None, args, limits));
    }
    let args = Args::new(path, &args).with_limits(limits);
    match path.split_once("::") {
        Some(("str", name)) => string_patterns::static_only(name, args, clock)
            .or_else(|| strings::function(name, args)),
        Some(("number", name)) => numbers::number(name, args),
        Some(("php", name)) => php_values::function(name, args),
        None => match path {
            "number_format" | "round" => numbers::php(path, args),
            "date" | "now" => dates::function(path, args, clock),
            _ => None,
        },
        _ => None,
    }
}

fn render_error(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message, None)
}

fn upstream<T>(value: laravel_rust_format_core::Result<T>) -> Result<T> {
    value.map_err(|error| render_error(error.to_string()))
}
