use super::arguments::{Args, formatted, slice_bytes, string};
use super::php_values::{PhpView, from_php};
use super::{character_offsets, dispatch, upstream};
use crate::value::Value;
use crate::{
    error::Result,
    library::{CallLimits, text_work},
};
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
        "after" | "after_last" | "before" | "before_last" => 1..=1, {
            let text = slice_at(name, subject.clone()?, args.str(0)?, args.limits)?;
            slice_bytes(text, args.limits)
        };
        "between" | "between_first" => 2..=2, {
            let text = subject.clone()?;
            let opening = args.str(0)?;
            let closing = args.str(1)?;
            let text = if opening.is_empty() || closing.is_empty() {
                text
            } else {
                let tail = slice_at("after", text, opening, args.limits)?;
                let close = if name == "between" { "before_last" } else { "before" };
                slice_at(close, tail, closing, args.limits)?
            };
            slice_bytes(text, args.limits)
        };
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
            excerpt(subject.clone()?, args.str_or(0, "")?, radius, omission, args.limits)
        };
        "length" => 0..=1, length(subject.clone()?, args.opt_str(0)?, args.limits);
        "position" => 1..=3, position(subject.clone()?, args.str(0)?, args.int_or(1, 0)?, args.opt_str(2)?, args.limits);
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
        "substr_count" => 1..=3, count(subject.clone()?, args.str(0)?, args.int_or(1, 0)?, args.opt_int(2)?, args.limits);
        "explode" => 1..=2, explode(args.str(0)?, subject.clone()?, args.int_or(1, i64::MAX)?, args.limits);
    })
}

fn excerpt<'a>(
    text: &str,
    phrase: &str,
    radius: laravel_rust_format_core::PhpNumber,
    omission: &str,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    use laravel_rust_format_core::PhpNumber;
    if matches!(radius, PhpNumber::Float(n) if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&n))
    {
        return Ok(Value::Null);
    }
    let pattern_has_newline = !text_work::all_bytes(phrase, limits, |byte| byte != b'\n')?;
    if !pattern_has_newline
        && let Some(linefeed) = text_work::find(text, "\n", limits)?
        && linefeed + 1 < text.len()
    {
        // Both outer captures are anchored and their dots cannot cross a
        // newline. The final anchor can match before one terminal newline.
        return Ok(Value::Null);
    }
    // The full anchored pattern must validate the right capture. PCRE does
    // not expose a cursor, so charge these calls for the input it receives.
    limits.charge_work(text.len().saturating_add(phrase.len()))?;
    let output = laravel::excerpt_with(text, phrase, radius, omission);
    if let Some(output) = &output {
        limits.charge_work(output.len())?;
    }
    Ok(output.map_or(Value::Null, Value::string))
}

fn slice_at<'s>(
    name: &str,
    subject: &'s str,
    needle: &str,
    limits: CallLimits<'_>,
) -> Result<&'s str> {
    if needle.is_empty() {
        return Ok(subject);
    }
    let position = if name.ends_with("_last") {
        text_work::rfind(subject, needle, limits)?
    } else {
        text_work::find(subject, needle, limits)?
    };
    Ok(match position {
        Some(index) if name.starts_with("before") => &subject[..index],
        Some(index) => &subject[index + needle.len()..],
        None => subject,
    })
}

pub(super) fn explode<'a>(
    separator: &str,
    text: &str,
    limit: i64,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    if separator.is_empty() {
        return Err(super::render_error(
            "explode(): Argument #1 ($separator) cannot be empty",
        ));
    }
    let mut fields = Vec::new();
    if limit < 0 {
        // Negative limits are defined over the forward, non-overlapping split.
        // Discover the fields before dropping the tail to avoid changing which
        // delimiters win for overlapping needles.
        let mut borrowed = Vec::new();
        text_work::split(text, separator, usize::MAX, limits, |part| {
            limits.charge_work(1)?;
            borrowed.push(part);
            Ok(())
        })?;
        let drop = usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX);
        // Kept field bytes are charged just before copying below.
        borrowed.truncate(borrowed.len().saturating_sub(drop));
        for part in borrowed {
            limits.charge_work(1 + part.len())?;
            fields.push(Value::string(part.to_owned()));
        }
    } else {
        let max = usize::try_from(limit.max(1)).unwrap_or(usize::MAX);
        text_work::split(text, separator, max, limits, |part| {
            limits.charge_work(1 + part.len())?;
            fields.push(Value::string(part.to_owned()));
            Ok(())
        })?;
    }
    Ok(Value::List(fields))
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
        let text = args.str(0)?;
        let default = args.opt_str(1)?;
        let limits = args.limits;
        let separator = if text_work::find(text, "@anonymous\0", limits)?.is_some() {
            match text_work::rfind(text, "@", limits)? {
                Some(index) if text_work::find(&text[..index], "@", limits)?.is_some() => {
                    Some(index)
                }
                _ => None,
            }
        } else {
            text_work::find(text, "@", limits)?
        };
        let (target, method) = separator.map_or((text, default), |index| {
            (&text[..index], Some(&text[index + 1..]))
        });
        limits.charge_work(target.len().saturating_add(method.map_or(0, str::len)))?;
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
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let utf8 = match encoding {
        Some(encoding) => character_offsets::utf8(encoding, limits)?,
        None => true,
    };
    let position = if utf8 {
        let start = character_offsets::boundary(subject, offset, limits)?.ok_or_else(|| {
            super::render_error(
                "mb_strpos(): Argument #3 ($offset) must be contained in argument #1 ($haystack)",
            )
        })?;
        match text_work::find(&subject[start..], needle, limits)? {
            Some(found) if offset >= 0 => {
                limits.charge_work(found)?;
                Some(offset as usize + subject[start..start + found].chars().count())
            }
            Some(found) => {
                limits.charge_work(start + found)?;
                Some(subject[..start + found].chars().count())
            }
            None => None,
        }
    } else if encoding.is_some_and(|encoding| {
        let name = encoding.split('\0').next().unwrap_or_default();
        name.eq_ignore_ascii_case("8bit") || name.eq_ignore_ascii_case("binary")
    }) {
        let start = usize::try_from(offset.unsigned_abs()).ok().and_then(|bytes| {
            if offset < 0 { subject.len().checked_sub(bytes) } else { (bytes <= subject.len()).then_some(bytes) }
        }).ok_or_else(|| {
            super::render_error("mb_strpos(): Argument #3 ($offset) must be contained in argument #1 ($haystack)")
        })?;
        // Offsets and results are raw bytes, even inside a UTF-8 scalar.
        let tail = &subject.as_bytes()[start..];
        if needle.len() > tail.len() {
            None
        } else {
            text_work::Search::new(needle, false, limits)?
                .find_bytes(tail)?
                .map(|found| start + found)
        }
    } else {
        // Other encodings use the upstream byte/fixed-width decoder and its
        // normalizer. The decoder does not expose a metered cursor.
        limits.charge_work(subject.len().saturating_add(needle.len()))?;
        upstream(laravel::position_with(subject, needle, offset, encoding))?
    };
    Ok(position.map_or(Value::Bool(false), |index| Value::Int(index as i64)))
}

pub(super) fn count<'a>(
    subject: &str,
    needle: &str,
    offset: i64,
    count: Option<i64>,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let start = usize::try_from(offset.unsigned_abs())
        .ok()
        .and_then(|offset_bytes| {
            if offset < 0 {
                subject.len().checked_sub(offset_bytes)
            } else {
                (offset_bytes <= subject.len()).then_some(offset_bytes)
            }
        });
    let Some(start) = start.filter(|&start| {
        !needle.is_empty()
            && count.is_none_or(|count| count.unsigned_abs() <= (subject.len() - start) as u64)
    }) else {
        return Ok(Value::Int(
            upstream(laravel::substr_count_with(subject, needle, offset, count))? as i64,
        ));
    };
    let end = match count {
        Some(n) if n < 0 => subject.len() - n.unsigned_abs() as usize,
        Some(n) => start + n as usize,
        None => subject.len(),
    };
    let Some(mut region) =
        subject.get(subject.ceil_char_boundary(start)..subject.floor_char_boundary(end))
    else {
        return Ok(Value::Int(0));
    };
    if needle.len() > region.len() {
        return Ok(Value::Int(0));
    }
    let matcher = text_work::Search::new(needle, false, limits)?;
    let mut matches = 0;
    while let Some(index) = matcher.find(region)? {
        matches += 1;
        region = &region[index + needle.len()..];
    }
    Ok(Value::Int(matches))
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
