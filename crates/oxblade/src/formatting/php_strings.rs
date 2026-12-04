use super::arguments::{Args, formatted};
use super::php_values::{PhpView, from_php};
use super::{dispatch, render_error};
use crate::error::Result;
use crate::value::Value;
use laravel_rust_format_core::php;

pub(super) fn function<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    let view = |index| args.value(index).and_then(PhpView::from_value);
    let flags = |index| {
        args.int_or(
            index,
            php::ENT_QUOTES | php::ENT_SUBSTITUTE | php::ENT_HTML401,
        )
    };
    dispatch!(name, args, {
        "nl2br" | "nl2br_with" => 1..=2, formatted(php::nl2br_with(args.str(0)?, args.bool_or(1, true)?));
        "str_pad" | "str_pad_with" => 2..=4, text_bytes(upstream(php::str_pad_with(
            args.str(0)?, args.int(1)?, args.str_or(2, " ")?, pad(args)?
        ))?);
        "mb_str_pad" | "mb_str_pad_with" => 2..=4, formatted(upstream(php::mb_str_pad_with(
            args.str(0)?, args.int(1)?, args.str_or(2, " ")?, pad(args)?
        ))?);
        "wordwrap" | "wordwrap_with" => 1..=4, text_bytes(upstream(php::wordwrap_with(
            args.str(0)?, args.int_or(1, 75)?, args.str_or(2, "\n")?, args.bool_or(3, false)?
        ))?);
        "trim" | "trim_with" | "ltrim" | "ltrim_with" | "rtrim" | "rtrim_with" => 1..=2,
            trim(name, args.str(0)?, args.opt_str(1)?);
        "str_repeat" => 2..=2, formatted(upstream(php::str_repeat(args.str(0)?, args.int(1)?))?);
        "strrev" => 1..=1, text_bytes(php::strrev(args.str(0)?));
        "substr" => 2..=3, text_bytes(php::substr(args.str(0)?, args.int(1)?, args.opt_int(2)?));
        "strlen" => 1..=1, Ok(Value::Int(upstream(php::strlen(&view(0)?))? as i64));
        "mb_substr" => 2..=3, formatted(upstream(php::mb_substr(args.str(0)?, args.int(1)?, args.opt_int(2)?))?.to_owned());
        "mb_strlen" => 1..=1, Ok(Value::Int(php::mb_strlen(args.str(0)?) as i64));
        "mb_strwidth" => 1..=1, Ok(Value::Int(php::mb_strwidth(args.str(0)?) as i64));
        "mb_strimwidth" => 3..=4, formatted(upstream(php::mb_strimwidth(
            args.str(0)?, args.int(1)?, args.int(2)?, args.str_or(3, "")?
        ))?);
        "mb_str_split" => 1..=2, Ok(strings(upstream(php::mb_str_split(args.str(0)?, args.int_or(1, 1)?))?));
        "str_word_count" => 1..=2, Ok(Value::Int(php::str_word_count(args.str(0)?, args.opt_str(1)?) as i64));
        "implode" => 1..=2, {
            let (separator, parts) = if args.len() == 1 { ("", view(0)?) } else { (args.str(0)?, view(1)?) };
            formatted(upstream(php::implode(separator, &parts))?)
        };
        "explode" => 2..=3, Ok(strings(upstream(php::explode(args.str(0)?, args.str(1)?, args.int_or(2, i64::MAX)?))?));
        "addslashes" => 1..=1, formatted(php::addslashes(args.str(0)?));
        "stripslashes" => 1..=1, formatted(php::stripslashes(args.str(0)?));
        "quotemeta" => 1..=1, formatted(php::quotemeta(args.str(0)?));
        "urlencode" => 1..=1, formatted(php::urlencode(args.str(0)?));
        "rawurlencode" => 1..=1, formatted(php::rawurlencode(args.str(0)?));
        "urldecode" => 1..=1, text_bytes(php::urldecode(args.str(0)?));
        "rawurldecode" => 1..=1, text_bytes(php::rawurldecode(args.str(0)?));
        "http_build_query" | "http_build_query_with" => 1..=4, formatted(upstream(php::http_build_query_with(
            &view(0)?, args.str_or(1, "")?, args.opt_str(2)?.unwrap_or("&"),
            php::QueryEncoding::from_php(args.int_or(3, 1)?)
        ))?);
        "base64_encode" => 1..=1, formatted(php::base64_encode(args.str(0)?));
        "base64_decode" | "base64_decode_with" => 1..=2,
            php::base64_decode_with(args.str(0)?, args.bool_or(1, false)?).map_or(Ok(Value::Bool(false)), text_bytes);
        "bin2hex" => 1..=1, formatted(php::bin2hex(args.str(0)?));
        "crc32" => 1..=1, Ok(Value::Int(php::crc32(args.str(0)?).into()));
        "strtr" => 2..=2, formatted(upstream(php::strtr(args.str(0)?, &view(1)?))?);
        "str_replace" => 3..=3, Ok(from_php(&upstream(php::str_replace(&view(0)?, &view(1)?, &view(2)?))?.0));
        "str_ireplace" => 3..=3, Ok(from_php(&upstream(php::str_ireplace(&view(0)?, &view(1)?, &view(2)?))?.0));
        "strip_tags" => 1..=2, {
            let allowed = if args.len() == 1 { PhpView::from_value(&Value::Null)? } else { view(1)? };
            formatted(php::strip_tags(args.str(0)?, &allowed))
        };
        "htmlspecialchars" | "htmlspecialchars_with" => 1..=3,
            formatted(php::htmlspecialchars_with(args.str(0)?, flags(1)?, args.bool_or(2, true)?));
        "htmlspecialchars_decode" | "htmlspecialchars_decode_with" => 1..=2,
            formatted(php::htmlspecialchars_decode_with(args.str(0)?, flags(1)?));
        "html_entity_decode" | "html_entity_decode_with" => 1..=2,
            formatted(php::html_entity_decode_with(args.str(0)?, flags(1)?));
        "htmlentities" | "htmlentities_with" => 1..=3,
            formatted(php::htmlentities_with(args.str(0)?, flags(1)?, args.bool_or(2, true)?));
        "e" | "e_with" => 1..=2, formatted(upstream(php::e_with(&view(0)?, args.bool_or(1, true)?))?);
    })
}

fn pad(args: Args<'_, '_, '_>) -> Result<php::Pad> {
    php::Pad::from_php(args.int_or(3, 1)?)
        .ok_or_else(|| args.invalid(3, "a PHP padding mode from 0 to 2"))
}

fn trim<'a>(name: &str, value: &str, mask: Option<&str>) -> Result<Value<'a>> {
    if let Some(mask) = mask {
        return text_bytes(match name {
            "ltrim" | "ltrim_with" => php::ltrim_with(value, mask),
            "rtrim" | "rtrim_with" => php::rtrim_with(value, mask),
            _ => php::trim_with(value, mask),
        });
    }
    formatted(
        match name {
            "ltrim" | "ltrim_with" => php::ltrim(value),
            "rtrim" | "rtrim_with" => php::rtrim(value),
            _ => php::trim(value),
        }
        .to_owned(),
    )
}

fn text_bytes<'a>(bytes: impl AsRef<[u8]>) -> Result<Value<'a>> {
    let text =
        std::str::from_utf8(bytes.as_ref()).map_err(|error| render_error(error.to_string()))?;
    formatted(text.to_owned())
}

fn strings<'a>(values: Vec<&str>) -> Value<'a> {
    Value::List(
        values
            .into_iter()
            .map(|value| Value::string(value.to_owned()))
            .collect(),
    )
}

fn upstream<T>(value: laravel_rust_format_core::Result<T>) -> Result<T> {
    value.map_err(|error| render_error(error.to_string()))
}
