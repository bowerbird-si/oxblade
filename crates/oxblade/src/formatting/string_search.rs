use super::arguments::{Args, formatted, slice_bytes, string, text_list};
use super::php_values::{PhpView, from_php};
use super::{character_offsets, dispatch, upstream};
use crate::value::Value;
use crate::{error::Result, library::text_work};
use laravel_rust_format_core::{php::PhpValue, str as laravel};

pub(super) fn subject_first<'a>(
    name: &str,
    subject: Result<&str>,
    args: Args<'_, 'a, '_>,
) -> Option<Result<Value<'a>>> {
    let scan = || {
        let text = subject.clone()?;
        args.limits.charge_work(text.len())?;
        Ok(text)
    };
    dispatch!(name, args, {
        "after" => 1..=1, formatted(laravel::after(scan()?, args.str(0)?).to_owned());
        "after_last" => 1..=1, formatted(laravel::after_last(scan()?, args.str(0)?).to_owned());
        "before" => 1..=1, formatted(laravel::before(scan()?, args.str(0)?).to_owned());
        "before_last" => 1..=1, formatted(laravel::before_last(scan()?, args.str(0)?).to_owned());
        "between" => 2..=2, formatted(laravel::between(scan()?, args.str(0)?, args.str(1)?).to_owned());
        "between_first" => 2..=2, formatted(laravel::between_first(scan()?, args.str(0)?, args.str(1)?).to_owned());
        "chop_start" | "chop_end" | "starts_with" | "ends_with" |
        "doesnt_start_with" | "doesnt_end_with" => 1..=1, affix(name, subject.clone()?, args);
        "contains" | "contains_any" => 1..=2, contains(subject.clone(), args, "any");
        "contains_all" => 1..=2, contains(subject.clone(), args, "all");
        "doesnt_contain" => 1..=2, contains(subject.clone(), args, "none");
        "start" => 1..=1, formatted(laravel::start(scan()?, args.str(0)?));
        "finish" => 1..=1, formatted(laravel::finish(scan()?, args.str(0)?));
        "wrap" => 1..=2, formatted(laravel::wrap_with(scan()?, args.str(0)?, args.opt_str(1)?.unwrap_or(args.str(0)?)));
        "unwrap" => 1..=2, {
            let text = subject.clone()?;
            let start = args.str(0)?;
            let end = args.opt_str(1)?.unwrap_or(start);
            let text = if text_work::affix(text, start, false, args.limits)? { &text[start.len()..] } else { text };
            let text = if text_work::affix(text, end, true, args.limits)? { &text[..text.len() - end.len()] } else { text };
            slice_bytes(text, args.limits)
        };
        "counted" => 1..=1, formatted(laravel::counted(scan()?, args.number(0)?));
        "is_ascii" => 0..=0, text_work::all_bytes(subject.clone()?, args.limits, |byte| {
            matches!(byte, b'\t' | b'\n' | b'\r' | 0x10 | 0x13 | b' '..=b'~')
        }).map(Value::Bool);
        "is_json" => 0..=0, super::json_predicate::validate(subject.clone()?, args.limits).map(Value::Bool);
        "is_ulid" => 0..=0, {
            let text = subject.clone()?;
            if text.len() != 26 || !matches!(text.as_bytes()[0], b'0'..=b'7') {
                return Ok(Value::Bool(false));
            }
            text_work::all_bytes(text, args.limits, |byte| {
                b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&byte.to_ascii_uppercase())
            }).map(Value::Bool)
        };
        "is_url" => 0..=1, Ok(Value::Bool(if args.is_null(0) {
            laravel::is_url(scan()?)
        } else {
            laravel::is_url_with(scan()?, &args.strings(0)?)
        }));
        "is_uuid" => 0..=1, Ok(Value::Bool(if args.is_null(0) {
            {
                let text = subject.clone()?;
                if text.len() != 36 {
                    return Ok(Value::Bool(false));
                }
                for (index, byte) in text.bytes().enumerate() {
                    args.limits.charge_work(1)?;
                    if if matches!(index, 8 | 13 | 18 | 23) { byte != b'-' } else { !byte.is_ascii_hexdigit() } {
                        return Ok(Value::Bool(false));
                    }
                }
                true
            }
        } else {
            laravel::is_uuid_with(scan()?, uuid_version(args)?)
        }));
        "excerpt" => 0..=2, {
            let options = args.optional_map(1)?;
            let radius = options.number_or("radius", 100)?;
            let omission = options.str_or("omission", "...")?;
            Ok(laravel::excerpt_with(scan()?, args.str_or(0, "")?, radius, omission)
                .map_or(Value::Null, Value::string))
        };
        "length" => 0..=1, length(subject.clone()?, args.opt_str(0)?, args.limits);
        "position" => 1..=3, position(scan()?, args.str(0)?, args.int_or(1, 0)?, args.opt_str(2)?);
        "substr" => 1..=3, {
            let subject = subject.clone()?;
            let start = args.int(0)?;
            let count = args.opt_int(1)?;
            match args.opt_str(2)? {
                Some(encoding) if !character_offsets::utf8(encoding, args.limits)? => {
                    let bytes = character_offsets::encoded_substring(subject, start, count, encoding, args.limits)?;
                    slice_bytes(bytes, args.limits)
                }
                _ => slice_bytes(character_offsets::substring(subject, start, count, args.limits)?, args.limits),
            }
        };
        "char_at" => 1..=1, {
            let text = subject.clone()?;
            let position = args.int(0)?;
            let character = character_offsets::boundary(text, position, args.limits)?
                .and_then(|offset| text[offset..].chars().next().map(|ch| &text[offset..offset + ch.len_utf8()]));
            character.map_or_else(|| {
                args.limits.charge_work(1)?;
                Ok(Value::Bool(false))
            }, |text| slice_bytes(text, args.limits))
        };
        "take" => 1..=1, {
            let text = subject.clone()?;
            let n = args.int(0)?;
            let (start, count) = if n < 0 { (n, None) } else { (0, Some(n)) };
            slice_bytes(character_offsets::substring(text, start, count, args.limits)?, args.limits)
        };
        "substr_count" => 1..=3, count(scan()?, args.str(0)?, args.int_or(1, 0)?, args.opt_int(2)?);
        "explode" => 1..=2, Ok(text_list(upstream(laravel_rust_format_core::php::explode(
            args.str(0)?, scan()?, args.int_or(1, i64::MAX)?
        ))?));
    })
}

fn affix<'a>(name: &str, subject: &str, args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let end = name.contains("end");
    let chop = name.starts_with("chop");
    let negative = name.starts_with("doesnt");
    for pattern in args.string_or_list(0)? {
        args.limits.charge_work(1)?;
        let matched = !pattern.is_empty() && text_work::affix(subject, pattern, end, args.limits)?;
        if matched {
            if chop {
                let text = if end {
                    &subject[..subject.len() - pattern.len()]
                } else {
                    &subject[pattern.len()..]
                };
                args.limits.charge_work(text.len())?;
                return formatted(text.to_owned());
            }
            return Ok(Value::Bool(!negative));
        }
    }
    if chop {
        args.limits.charge_work(subject.len())?;
        formatted(subject.to_owned())
    } else {
        Ok(Value::Bool(negative))
    }
}

fn contains<'a>(subject: Result<&str>, args: Args<'_, 'a, '_>, mode: &str) -> Result<Value<'a>> {
    let subject = subject?;
    let patterns = if mode == "all" {
        args.strings(0)?
    } else {
        args.string_or_list(0)?
    };
    let ignore_case = args.bool_or(1, false)?;
    if patterns.is_empty() {
        return Ok(Value::Bool(mode == "none"));
    }
    let lowered;
    let subject = if ignore_case && patterns.iter().any(|pattern| !pattern.is_empty()) {
        args.limits.charge_work(subject.len())?;
        lowered = laravel::lower(subject);
        lowered.as_str()
    } else {
        subject
    };
    for pattern in patterns {
        args.limits.charge_work(1)?;
        let matched = if pattern.is_empty() {
            false
        } else if ignore_case {
            args.limits.charge_work(pattern.len())?;
            text_work::find(subject, &laravel::lower(pattern), args.limits)?.is_some()
        } else {
            text_work::find(subject, pattern, args.limits)?.is_some()
        };
        if matched != (mode == "all") {
            return Ok(Value::Bool(mode == "any"));
        }
    }
    Ok(Value::Bool(mode != "any"))
}

pub(super) fn wildcard<'a>(
    subject: Result<&str>,
    args: Args<'_, 'a, '_>,
    pattern: usize,
    options: usize,
) -> Option<Result<Value<'a>>> {
    Some((|| {
        args.check(options, options + 1)?;
        let patterns = args.string_or_list(pattern)?;
        let text = subject?;
        let sensitive = args.bool_or(options, false)?;
        let policy = laravel::RegexLimits::default();
        if patterns.len() > 128 || text.len() > policy.max_subject_bytes {
            return Ok(Value::Bool(false));
        }
        for pattern in patterns {
            args.limits.charge_work(1)?;
            if pattern.len() > policy.max_pattern_bytes {
                return Ok(Value::Bool(false));
            }
            if pattern == "*" || args.limits.equal_text(pattern, text)? {
                return Ok(Value::Bool(true));
            }
            if !sensitive {
                args.limits.charge_work(pattern.len())?;
                let Some((prefix, _)) = pattern.split_once('*') else {
                    continue;
                };
                if !text_work::affix(text, prefix, false, args.limits)? {
                    continue;
                }
            }
            // The upstream PCRE engine does not expose a metered scan hook.
            args.limits
                .charge_work(pattern.len().saturating_add(text.len()))?;
            match laravel::try_is_any_with(&[pattern], text, sensitive) {
                Ok(true) => return Ok(Value::Bool(true)),
                Ok(false) => {}
                Err(_) => return Ok(Value::Bool(false)),
            }
        }
        Ok(Value::Bool(false))
    })())
}

pub(super) fn parse_callback<'a>(args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    Some((|| {
        args.check(1, 2)?;
        let (target, method) = laravel::parse_callback_with(args.str(0)?, args.opt_str(1)?);
        Ok(Value::List(vec![
            Value::string(target.to_owned()),
            method.map_or(Value::Null, |method| Value::string(method.to_owned())),
        ]))
    })())
}

pub(super) fn substr_replace<'a>(
    args: Args<'_, 'a, '_>,
    receiver: Option<&str>,
) -> Option<Result<Value<'a>>> {
    Some((|| {
        let start = usize::from(receiver.is_none());
        args.check(start + 1, start + 3)?;
        let mut limits = args.limits;
        let mut php_value = |index| {
            if args.is_null(index) {
                Ok(PhpValue::Null)
            } else {
                let value = PhpView::bounded(args.value(index)?, &mut limits)?;
                value.charge_text_tree(limits)?;
                value.into_owned()
            }
        };
        let subject = match receiver {
            Some(receiver) => {
                args.limits.charge_work(receiver.len())?;
                PhpValue::String(receiver.to_owned())
            }
            None => php_value(0)?,
        };
        let result = upstream(laravel::substr_replace_values(
            &subject,
            &php_value(start)?,
            &php_value(start + 1)?,
            &php_value(start + 2)?,
        ))?;
        Ok(from_php(&result))
    })())
}

pub(super) fn length<'a>(
    subject: &str,
    encoding: Option<&str>,
    limits: crate::library::CallLimits<'_>,
) -> Result<Value<'a>> {
    let len = match encoding {
        Some(encoding) => {
            if character_offsets::utf8(encoding, limits)? || character_offsets::utf16(encoding) {
                limits.charge_work(subject.len())?;
            }
            upstream(laravel::length_with(subject, encoding))?
        }
        None => {
            limits.charge_work(subject.len())?;
            laravel::length(subject)
        }
    };
    Ok(Value::Int(len as i64))
}

pub(super) fn position<'a>(
    subject: &str,
    needle: &str,
    offset: i64,
    encoding: Option<&str>,
) -> Result<Value<'a>> {
    Ok(
        upstream(laravel::position_with(subject, needle, offset, encoding))?
            .map_or(Value::Bool(false), |index| Value::Int(index as i64)),
    )
}

pub(super) fn count<'a>(
    subject: &str,
    needle: &str,
    offset: i64,
    count: Option<i64>,
) -> Result<Value<'a>> {
    Ok(Value::Int(
        upstream(laravel::substr_count_with(subject, needle, offset, count))? as i64,
    ))
}

fn uuid_version(args: Args<'_, '_, '_>) -> Result<laravel::UuidVersion> {
    use laravel::UuidVersion;
    match string(args.value(0)?) {
        Some("nil") => Ok(UuidVersion::Nil),
        Some("max") => Ok(UuidVersion::Max),
        Some(_) => Err(args.invalid(0, "an integer UUID version, 'nil', or 'max'")),
        None => Ok(UuidVersion::Number(args.int(0)?)),
    }
}
