//! Laravel formatting and opt-in PHP semantics for template calls.
//!
//! The evaluator supplies the render clock through [function_with_clock] and attaches call-site
//! spans to errors returned here.
//!
mod arguments;
mod dates;
mod numbers;
mod php_strings;
mod php_values;
mod string_patterns;
mod string_search;
mod strings;

use crate::error::{Error, ErrorKind, Result};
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
    mut args: Vec<Arg<'a, '_>>,
) -> Option<Result<Value<'a>>> {
    if let Some(date) = dates::as_date(receiver) {
        return dates::method(name, date, Args::new(name, &args));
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
        return numbers::number(name, Args::new(name, &args));
    }
    let subject = string(receiver)?;
    if name == "transliterate_strict" {
        return Some(strings::transliterate_strict(Some(subject), args));
    }
    if name == "replace_matches" {
        return Some(string_patterns::replace_matches(Some(subject), args));
    }
    strings::method(name, subject, Args::new(name, &args))
}

/// Reads a property of a date. An unrecognized receiver or property returns `None`.
pub fn property<'a>(name: &str, receiver: &Value<'a>) -> Option<Result<Value<'a>>> {
    dates::property(name, dates::as_date(receiver)?)
}

/// Dispatches a formatting function without a render clock.
///
/// Clock-dependent operations return a render error. The evaluator uses [function_with_clock].
pub fn function<'a>(path: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
    call(path, args, None)
}

/// Dispatches a formatting function with the current render's clock.
pub fn function_with_clock<'a>(
    path: &str,
    args: Vec<Arg<'a, '_>>,
    clock: &dyn Fn() -> ZonedDateTime,
) -> Option<Result<Value<'a>>> {
    call(path, args, Some(clock))
}

fn call<'a>(
    path: &str,
    args: Vec<Arg<'a, '_>>,
    clock: Option<&dyn Fn() -> ZonedDateTime>,
) -> Option<Result<Value<'a>>> {
    if path == "str::transliterate_strict" {
        return Some(strings::transliterate_strict(None, args));
    }
    if path == "str::replace_matches" {
        return Some(string_patterns::replace_matches(None, args));
    }
    let args = Args::new(path, &args);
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
