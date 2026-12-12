use super::arguments::{Args, formatted, metered_fields, slice_bytes, text_bytes};
use super::php_values::{PhpView, from_php};
use super::{character_offsets, dispatch, php_replacement, string_prefix, string_search, upstream};
use crate::error::Result;
use crate::value::Value;
use laravel_rust_format_core::php::{self, AsPhpValue, PhpKind};

pub(super) fn function<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    let mut limits = args.limits;
    let mut view = |index| PhpView::bounded(args.value(index)?, &mut limits);
    let flags = |index| {
        args.int_or(
            index,
            php::ENT_QUOTES | php::ENT_SUBSTITUTE | php::ENT_HTML401,
        )
    };
    dispatch!(name, args, {
        "nl2br" | "nl2br_with" => 1..=2, formatted(php::nl2br_with(args.scan(0)?, args.bool_or(1, true)?));
        "str_pad" | "str_pad_with" | "mb_str_pad" | "mb_str_pad_with" => 2..=4,
            bounded_pad(args.str(0)?, args.int(1)?, args.str_or(2, " ")?, pad(args)?, args.limits, name.starts_with("mb_"));
        "wordwrap" | "wordwrap_with" => 1..=4, {
            let text = args.str(0)?;
            let width = args.int_or(1, 75)?;
            let br = args.str_or(2, "\n")?;
            let cut = args.bool_or(3, false)?;
            super::wordwrap::charge(text, width, br, cut, false, args.limits)?;
            text_bytes(upstream(php::wordwrap_with(text, width, br, cut))?)
        };
        "trim" | "trim_with" | "ltrim" | "ltrim_with" | "rtrim" | "rtrim_with" => 1..=2,
            trim(name, args.scan(0)?, args.opt_str(1)?);
        "str_repeat" => 2..=2, { let text = args.str(0)?; let count = args.int(1)?; charge_repeat(text, count, args.limits)?; formatted(upstream(php::str_repeat(text, count))?) };
        "strrev" => 1..=1, text_bytes(php::strrev(args.scan(0)?));
        "substr" => 2..=3, slice_bytes(php::substr(args.str(0)?, args.int(1)?, args.opt_int(2)?), args.limits);
        "strlen" => 1..=1, Ok(Value::Int(upstream(php::strlen(&view(0)?))? as i64));
        "mb_substr" => 2..=3, {
            let text = args.str(0)?;
            let start = args.int(1)?;
            let count = args.opt_int(2)?;
            // Preserve upstream's argument checks without scanning the subject.
            upstream(php::mb_substr("", start, count))?;
            slice_bytes(character_offsets::substring(text, start, count, args.limits)?, args.limits)
        };
        "mb_strlen" => 1..=2, string_search::length(args.str(0)?, args.opt_str(1)?, args.limits);
        "mb_strpos" => 2..=4, string_search::position(args.str(0)?, args.str(1)?, args.int_or(2, 0)?, args.opt_str(3)?, args.limits);
        "substr_count" => 2..=4, string_search::count(args.str(0)?, args.str(1)?, args.int_or(2, 0)?, args.opt_int(3)?, args.limits);
        "mb_strtoupper" => 1..=1, formatted(laravel_rust_format_core::str::upper(args.scan(0)?));
        "mb_strtolower" => 1..=1, formatted(laravel_rust_format_core::str::lower(args.scan(0)?));
        "mb_strwidth" => 1..=1, Ok(Value::Int(php::mb_strwidth(args.scan(0)?) as i64));
        "mb_strimwidth" => 3..=4, {
            let output = character_offsets::trim_width(
                args.str(0)?, args.int(1)?, args.int(2)?, args.str_or(3, "")?, args.limits
            )?;
            args.limits.charge_work(output.len().saturating_add(1))?;
            formatted(output)
        };
        "mb_str_split" => 1..=2, {
            let subject = args.str(0)?;
            let length = args.int_or(1, 1)?;
            // All scalars participate in the split, including those in the last field.
            upstream(php::mb_str_split("", length))?;
            args.limits.charge_work(subject.len())?;
            let fields = upstream(php::mb_str_split(subject, length))?;
            metered_fields(fields, args.limits)
        };
        "str_word_count" => 1..=3, {
            let characters = if args.len() < 3 && (args.is_null(1) || super::arguments::string(args.value(1)?).is_some()) {
                args.opt_str(1)?
            } else {
                if args.int_or(1, 0)? != 0 {
                    return Err(args.invalid(1, "word-count mode 0"));
                }
                args.opt_str(2)?
            };
            Ok(Value::Int(php::str_word_count(args.scan(0)?, characters) as i64))
        };
        "implode" => 1..=2, {
            let (separator, parts) = if args.len() == 1 { ("", view(0)?) } else { (args.str(0)?, view(1)?) };
            if let PhpKind::Array(len) = parts.kind() {
                args.limits.charge_work(separator.len().saturating_mul(len.saturating_sub(1)))?;
                for (_, value) in parts.entries() {
                    let bytes = match value.kind() {
                        PhpKind::String(text) => text.len(),
                        _ => php::strval(value).len(),
                    };
                    args.limits.charge_work(1 + bytes)?;
                }
            }
            formatted(upstream(php::implode(separator, &parts))?)
        };
        "explode" => 2..=3, string_search::explode(args.str(0)?, args.str(1)?, args.int_or(2, i64::MAX)?, args.limits);
        "addslashes" => 1..=1, formatted(php::addslashes(args.scan(0)?));
        "stripslashes" => 1..=1, formatted(php::stripslashes(args.scan(0)?));
        "quotemeta" => 1..=1, formatted(php::quotemeta(args.scan(0)?));
        "urlencode" => 1..=1, formatted(php::urlencode(args.scan(0)?));
        "rawurlencode" => 1..=1, formatted(php::rawurlencode(args.scan(0)?));
        "urldecode" => 1..=1, text_bytes(php::urldecode(args.scan(0)?));
        "rawurldecode" => 1..=1, text_bytes(php::rawurldecode(args.scan(0)?));
        "http_build_query" | "http_build_query_with" => 1..=4, {
            let value = view(0)?;
            let prefix = args.str_or(1, "")?;
            let separator = args.opt_str(2)?.unwrap_or("&");
            let mode = php::QueryEncoding::from_php(args.int_or(3, 1)?);
            value.charge_text_tree(args.limits)?;
            let output = upstream(php::http_build_query_with(&value, prefix, separator, mode))?;
            args.limits.charge_work(output.len())?;
            formatted(output)
        };
        "base64_encode" => 1..=1, {
            let text = args.scan(0)?;
            args.limits.check_bytes(base64_encoded_len(text.len()))?;
            formatted(php::base64_encode(text))
        };
        "base64_decode" | "base64_decode_with" => 1..=2, {
            let text = args.str(0)?;
            let strict = args.bool_or(1, false)?;
            if !string_prefix::base64_input(text, strict, args.limits)? {
                return Ok(Value::Bool(false));
            }
            php::base64_decode_with(text, strict).map_or(Ok(Value::Bool(false)), text_bytes)
        };
        "bin2hex" => 1..=1, {
            let text = args.scan(0)?;
            args.limits.check_bytes(text.len().checked_mul(2))?;
            formatted(php::bin2hex(text))
        };
        "crc32" => 1..=1, Ok(Value::Int(php::crc32(args.scan(0)?).into()));
        "strtr" => 2..=2, formatted(php_replacement::translate(args.str(0)?, &view(1)?, args.limits)?);
        "str_replace" | "str_ireplace" => 3..=3, Ok(from_php(&php_replacement::replace(
            &view(0)?, &view(1)?, &view(2)?, name == "str_ireplace", args.limits
        )?));
        "strip_tags" => 1..=2, {
            let allowed = if args.len() == 1 { PhpView::Scalar(php::PhpKind::Null) } else { view(1)? };
            formatted(php::strip_tags(args.scan(0)?, &allowed))
        };
        "htmlspecialchars" | "htmlspecialchars_with" => 1..=4,
            formatted(php::htmlspecialchars_with(args.scan(0)?, flags(1)?, double_encode(args)?));
        "htmlspecialchars_decode" | "htmlspecialchars_decode_with" => 1..=2,
            formatted(php::htmlspecialchars_decode_with(args.scan(0)?, flags(1)?));
        "html_entity_decode" | "html_entity_decode_with" => 1..=3, {
            utf8_encoding(args, 2)?;
            formatted(php::html_entity_decode_with(args.scan(0)?, flags(1)?))
        };
        "htmlentities" | "htmlentities_with" => 1..=4,
            formatted(php::htmlentities_with(args.scan(0)?, flags(1)?, double_encode(args)?));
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

fn utf8_encoding(args: Args<'_, '_, '_>, index: usize) -> Result<()> {
    match args.opt_str(index)? {
        None => Ok(()),
        Some(encoding) if encoding.eq_ignore_ascii_case("UTF-8") || encoding.is_empty() => Ok(()),
        Some(_) => Err(args.invalid(index, "a UTF-8 encoding")),
    }
}

fn double_encode(args: Args<'_, '_, '_>) -> Result<bool> {
    if args.len() == 3
        && matches!(
            args.value(2)?,
            Value::Bool(_) | Value::Json(serde_json::Value::Bool(_))
        )
    {
        return args.bool_or(2, true);
    }
    utf8_encoding(args, 2)?;
    args.bool_or(3, true)
}

pub(super) fn bounded_pad<'a>(
    subject: &str,
    length: i64,
    pattern: &str,
    mode: php::Pad,
    limits: crate::library::CallLimits<'_>,
    multibyte: bool,
) -> Result<Value<'a>> {
    let count = if multibyte {
        limits.charge_work(subject.len())?;
        subject.chars().count()
    } else {
        subject.len()
    };
    let target = usize::try_from(length.max(0)).ok();
    limits.check_bytes(target.map(|target| target.max(subject.len())))?;
    let padding = target.unwrap_or(count).saturating_sub(count);
    let bytes = if multibyte && padding != 0 && !pattern.is_empty() {
        limits.charge_work(pattern.len())?;
        let pattern_chars = pattern.chars().count();
        let byte_count = |count| {
            let prefix: usize = pattern
                .chars()
                .take(count % pattern_chars)
                .map(char::len_utf8)
                .sum();
            pattern
                .len()
                .checked_mul(count / pattern_chars)?
                .checked_add(prefix)
        };
        let padding_bytes = if matches!(mode, php::Pad::Both) {
            byte_count(padding / 2)
                .zip(byte_count(padding - padding / 2))
                .and_then(|(left, right)| left.checked_add(right))
        } else {
            byte_count(padding)
        };
        padding_bytes.and_then(|bytes| bytes.checked_add(subject.len()))
    } else {
        target.map(|target| target.max(subject.len()))
    };
    limits.build_text(bytes)?;
    if multibyte {
        formatted(upstream(php::mb_str_pad_with(
            subject, length, pattern, mode,
        ))?)
    } else {
        text_bytes(upstream(php::str_pad_with(subject, length, pattern, mode))?)
    }
}

pub(super) fn base64_encoded_len(bytes: usize) -> Option<usize> {
    bytes.div_ceil(3).checked_mul(4)
}

pub(super) fn charge_repeat(
    text: &str,
    count: i64,
    limits: crate::library::CallLimits<'_>,
) -> Result<()> {
    if let Ok(count) = usize::try_from(count)
        && let Some(bytes) = text.len().checked_mul(count)
    {
        limits.charge_work(bytes)?;
    }
    Ok(())
}
