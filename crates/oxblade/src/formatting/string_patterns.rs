use super::arguments::{Args, formatted, string, text_list};
use super::{dispatch, render_error, upstream};
use crate::error::Result;
use crate::value::{Arg, Value};
use jiff::ZonedDateTime;
use laravel_rust_format_core::str as laravel;

pub(super) fn static_only<'a>(
    name: &str,
    args: Args<'_, 'a, '_>,
    clock: Option<&dyn Fn() -> ZonedDateTime>,
) -> Option<Result<Value<'a>>> {
    let timestamp = || {
        clock
            .map(|now| now().timestamp())
            .ok_or_else(|| render_error(format!("str::{name} requires the render clock")))
    };
    dispatch!(name, args, {
        "random" => 0..=1, formatted(upstream(laravel::random(args.int_or(0, 16)?))?);
        "password" => 0..=5, formatted(upstream(laravel::password_with(laravel::PasswordOptions {
            length: args.int_or(0, 32)?,
            letters: args.bool_or(1, true)?,
            numbers: args.bool_or(2, true)?,
            symbols: args.bool_or(3, true)?,
            spaces: args.bool_or(4, false)?,
        }))?);
        "uuid" => 0..=0, formatted(upstream(laravel::uuid())?);
        "uuid7" => 0..=1, formatted(upstream(laravel::uuid7(identifier_timestamp(args, timestamp)?))?);
        "ordered_uuid" => 0..=0, formatted(upstream(laravel::ordered_uuid(timestamp()?))?);
        "ulid" => 0..=1, formatted(upstream(laravel::ulid(identifier_timestamp(args, timestamp)?))?);
    })
}

fn identifier_timestamp(
    args: Args<'_, '_, '_>,
    clock: impl FnOnce() -> Result<jiff::Timestamp>,
) -> Result<jiff::Timestamp> {
    if args.is_null(0) {
        return clock();
    }
    let date = super::dates::as_date(args.value(0)?).ok_or_else(|| args.invalid(0, "a date"))?;
    Ok(date.timestamp())
}

pub(super) fn markdown<'a>(
    name: &str,
    subject: Result<&str>,
    args: Args<'_, 'a, '_>,
) -> Option<Result<Value<'a>>> {
    dispatch!(name, args, {
        "markdown" | "inline_markdown" => 0..=1, {
            let options = args.optional_map(0)?;
            let renderer = options.get("renderer").map(Arg::Value);
            let renderer = renderer.as_slice();
            let renderer = Args::new(name, renderer).optional_map(0)?;
            let html_input = match options.str_or("html_input", "allow")? {
                "allow" => laravel::HtmlInput::Allow,
                "strip" => laravel::HtmlInput::Strip,
                "escape" => laravel::HtmlInput::Escape,
                _ => return Err(options.invalid("html_input", "'allow', 'strip', or 'escape'")),
            };
            let settings = laravel::MarkdownOptions::default()
                .html_input(html_input)
                .allow_unsafe_links(options.bool_or("allow_unsafe_links", true)?)
                .soft_break(renderer.str_or("soft_break", "\n")?);
            let subject = subject?;
            args.limits.charge_work(subject.len())?;
            formatted(if name == "markdown" {
                laravel::markdown_with(subject, &settings)
            } else {
                laravel::inline_markdown_with(subject, &settings)
            })
        };
    })
}

pub(super) fn regex<'a>(
    name: &str,
    args: Args<'_, 'a, '_>,
    receiver: Option<&str>,
) -> Option<Result<Value<'a>>> {
    Some((|| {
        args.check(
            1 + usize::from(receiver.is_none()),
            1 + usize::from(receiver.is_none()),
        )?;
        let subject = match receiver {
            Some(receiver) => receiver,
            None => args.str(1)?,
        };
        let literal = |pattern: &str| {
            let rule = pattern.strip_prefix('/')?.strip_suffix('/')?;
            (!rule.is_empty()
                && rule.len() <= 64
                && rule
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b' '))
            .then_some(rule.len())
        };
        let find_literal = |pattern: &str, len: usize| {
            crate::library::text_work::find(subject, &pattern[1..1 + len], args.limits)
        };
        let policy = laravel::RegexLimits::default();
        let cheap = |pattern: &str| -> Result<_> {
            if subject.len() > policy.max_subject_bytes
                || pattern.len() > policy.max_pattern_bytes
                || pattern.len() > 66
            {
                return Ok(None);
            }
            args.limits.charge_work(pattern.len())?;
            Ok(literal(pattern))
        };
        let attempt = |pattern: &str| {
            args.limits.charge_work(
                1usize
                    .saturating_add(pattern.len())
                    .saturating_add(subject.len()),
            )
        };
        match name {
            "match_all" => {
                let pattern = args.str(0)?;
                attempt(pattern)?;
                let matches = upstream(laravel::match_all(pattern, subject))?;
                for text in &matches {
                    args.limits.charge_work(1 + text.len())?;
                }
                Ok(text_list(matches))
            }
            "is_match" => {
                let patterns = args.string_or_list(0)?;
                if patterns.len() > 128 {
                    return upstream(laravel::is_match(patterns.as_slice(), subject))
                        .map(Value::Bool);
                }
                for pattern in patterns {
                    let matched = if let Some(len) = cheap(pattern)? {
                        find_literal(pattern, len)?.is_some()
                    } else {
                        attempt(pattern)?;
                        upstream(laravel::is_match(pattern, subject))?
                    };
                    if matched {
                        return Ok(Value::Bool(true));
                    }
                }
                Ok(Value::Bool(false))
            }
            _ => {
                let pattern = args.str(0)?;
                let text = if let Some(len) = cheap(pattern)? {
                    find_literal(pattern, len)?.map_or("", |offset| &subject[offset..offset + len])
                } else {
                    attempt(pattern)?;
                    upstream(laravel::match_first(pattern, subject))?
                };
                args.limits.charge_work(text.len())?;
                formatted(text.to_owned())
            }
        }
    })())
}

pub(super) fn replace_matches<'a>(
    receiver: Option<&str>,
    mut arguments: Vec<Arg<'a, '_>>,
    limits: crate::library::CallLimits<'_>,
) -> Result<Value<'a>> {
    let name = "replace_matches";
    let args = Args::new(name, &arguments).with_limits(limits);
    let required = 2 + usize::from(receiver.is_none());
    args.check(required, required + 1)?;
    let limit = args.int_or(required, -1)?;
    let replacement = std::mem::replace(&mut arguments[1], Arg::Value(Value::Null));
    let args = Args::new(name, &arguments).with_limits(limits);
    let subject = match receiver {
        Some(receiver) => receiver,
        None => args.str(2)?,
    };
    let patterns = args.string_or_list(0)?;
    if limits.work.is_some() && !patterns.is_empty() && patterns.len() <= 128 && limit != 0 {
        return metered_replace(args, &patterns, subject, limit, replacement);
    }
    if limit == 0 || patterns.is_empty() {
        limits.charge_work(subject.len())?;
        for pattern in &patterns {
            limits.charge_work(1 + pattern.len())?;
        }
    }

    match replacement {
        Arg::Value(value) => {
            if let Some(text) = string(&value) {
                formatted(upstream(laravel::replace_matches_with_limit(
                    patterns.as_slice(),
                    text,
                    subject,
                    limit,
                ))?)
            } else {
                if string(args.value(0)?).is_some() {
                    return Err(
                        args.invalid(1, "a replacement string or closure for a single pattern")
                    );
                }
                let replacement = [Arg::Value(value)];
                let replacements = Args::new(name, &replacement)
                    .with_limits(limits)
                    .strings(0)?;
                formatted(upstream(laravel::replace_matches_many(
                    &patterns,
                    &replacements,
                    subject,
                    limit,
                ))?)
            }
        }
        Arg::Closure(callback) => {
            let mut callback_error = None;
            let result =
                laravel::replace_matches_with(patterns.as_slice(), subject, limit, |captures| {
                    let mut values = Vec::new();
                    while let Some(capture) = captures.get(values.len())? {
                        values.push(Value::string(capture.to_owned()));
                    }
                    let value = callback.call(&[Value::List(values)]).and_then(|value| {
                        string(&value).map(str::to_owned).ok_or_else(|| {
                            render_error("replace_matches closure must return a string")
                        })
                    });
                    value.map_err(|error| {
                        let upstream =
                            laravel_rust_format_core::Error::invalid_argument(error.to_string());
                        callback_error = Some(error);
                        upstream
                    })
                });
            match callback_error {
                Some(error) => Err(error),
                None => formatted(upstream(result)?),
            }
        }
    }
}

fn metered_replace<'a>(
    args: Args<'_, 'a, '_>,
    patterns: &[&str],
    subject: &str,
    limit: i64,
    replacement: Arg<'a, '_>,
) -> Result<Value<'a>> {
    use std::borrow::Cow;

    let limits = args.limits;
    let mut current = Cow::Borrowed(subject);
    let list_arg;
    let mut replacement = match replacement {
        Arg::Value(value) => {
            list_arg = [Arg::Value(value)];
            let Some(Arg::Value(value)) = list_arg.first() else {
                return Err(args.invalid(1, "a replacement"));
            };
            if let Some(text) = string(value) {
                RegexReplacement::Text(text)
            } else {
                if string(args.value(0)?).is_some() {
                    return Err(
                        args.invalid(1, "a replacement string or closure for a single pattern")
                    );
                }
                RegexReplacement::Each(
                    Args::new("replace_matches", &list_arg)
                        .with_limits(limits)
                        .strings(0)?,
                )
            }
        }
        Arg::Closure(callback) => RegexReplacement::Callback(callback),
    };
    if patterns.len() > 1 && matches!(replacement, RegexReplacement::Callback(_)) {
        return formatted(replace_bytes(
            patterns,
            &mut replacement,
            0,
            subject.as_bytes(),
            limit,
            laravel::RegexLimits::default().max_matches,
            limits,
        )?);
    }
    let mut remaining = laravel::RegexLimits::default().max_matches;
    for (index, pattern) in patterns.iter().enumerate() {
        limits.charge_work(
            1usize
                .saturating_add(pattern.len())
                .saturating_add(current.len()),
        )?;
        if patterns.len() == 1
            && let Some(text) = replacement.text(index)
        {
            // Keep the upstream byte-oriented substitution for a single pattern.
            let output = upstream(laravel::replace_matches_with_limit(
                *pattern, text, &current, limit,
            ))?;
            limits.charge_work(output.len())?;
            return formatted(output);
        }
        let before = remaining;
        let mut failure = None;
        let output = laravel::replace_matches_with(*pattern, &current, limit, |captures| {
            let replaced = (|| {
                remaining = remaining
                    .checked_sub(1)
                    .ok_or_else(|| render_error("PCRE match count limit exceeded"))?;
                limits.charge_work(1)?;
                match &mut replacement {
                    RegexReplacement::Callback(callback) => {
                        let mut values = Vec::new();
                        while let Some(capture) = upstream(captures.get(values.len()))? {
                            limits.charge_work(1 + capture.len())?;
                            values.push(Value::string(capture.to_owned()));
                        }
                        let value = callback.call(&[Value::List(values)])?;
                        let text = string(&value).ok_or_else(|| {
                            render_error("replace_matches closure must return a string")
                        })?;
                        limits.charge_work(text.len())?;
                        Ok(text.to_owned())
                    }
                    replacement => expand_template(
                        replacement.text(index).unwrap_or_default(),
                        captures,
                        limits,
                    ),
                }
            })();
            replaced.map_err(|error| {
                let upstream = laravel_rust_format_core::Error::invalid_argument(error.to_string());
                failure = Some(error);
                upstream
            })
        });
        let result = failure.map_or_else(|| upstream(output), Err);
        let output = match result {
            Ok(output) => output,
            Err(error)
                if error.message.contains("not valid UTF-8")
                    && replacement.text(index).is_some() =>
            {
                return formatted(replace_bytes(
                    &patterns[index..],
                    &mut replacement,
                    index,
                    current.as_bytes(),
                    limit,
                    before,
                    limits,
                )?);
            }
            Err(error) => return Err(error),
        };
        limits.charge_work(output.len())?;
        current = Cow::Owned(output);
    }
    formatted(current.into_owned())
}

enum RegexReplacement<'s, 'a, 'c> {
    Text(&'s str),
    Each(Vec<&'s str>),
    Callback(&'c mut dyn crate::value::Callable<'a>),
}

impl RegexReplacement<'_, '_, '_> {
    fn text(&self, index: usize) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Each(values) => Some(values.get(index).copied().unwrap_or_default()),
            Self::Callback(_) => None,
        }
    }
}

// Parse PHP numeric references ($1, ${1}, \1) for the upstream callback API.
// The callback API exposes UTF-8 capture strings, not raw PCRE byte ranges.
fn expand_template(
    rest: &str,
    captures: &laravel::MatchCaptures<'_, '_>,
    limits: crate::library::CallLimits<'_>,
) -> Result<String> {
    limits.charge_work(rest.len())?;
    let mut output = String::new();
    template_parts(rest, |part| {
        let text = match part {
            TemplatePart::Text(text) => text,
            TemplatePart::Capture(index) => upstream(captures.get(index))?.unwrap_or_default(),
        };
        limits.charge_work(text.len())?;
        output.push_str(text);
        Ok(())
    })?;
    Ok(output)
}

// Slug separator runs use PHP replacement syntax with only capture zero.
pub(super) fn expand_run_separator(
    template: &str,
    run: &str,
    output: &mut String,
    limits: crate::library::CallLimits<'_>,
) -> Result<()> {
    limits.charge_work(template.len())?;
    template_parts(template, |part| {
        let text = match part {
            TemplatePart::Text(text) => text,
            TemplatePart::Capture(0) => run,
            TemplatePart::Capture(_) => "",
        };
        limits.charge_work(text.len())?;
        output.push_str(text);
        Ok(())
    })
}

enum TemplatePart<'s> {
    Text(&'s str),
    Capture(usize),
}

fn template_parts<'s>(
    mut rest: &'s str,
    mut emit: impl FnMut(TemplatePart<'s>) -> Result<()>,
) -> Result<()> {
    while let Some(index) = rest.find(['$', '\\']) {
        let marker = &rest[index..index + 1];
        emit(TemplatePart::Text(&rest[..index]))?;
        rest = &rest[index + 1..];
        if marker == "\\" && rest.starts_with(['\\', '$']) {
            emit(TemplatePart::Text(&rest[..1]))?;
            rest = &rest[1..];
        } else if let Some((index, suffix)) = numeric_reference(rest, marker) {
            emit(TemplatePart::Capture(index))?;
            rest = suffix;
        } else {
            emit(TemplatePart::Text(marker))?;
        }
    }
    emit(TemplatePart::Text(rest))
}

// The upstream split iterator exposes the same PCRE matches on raw byte subjects.
// Without delimiter captures, successive field offsets identify each full match.
fn replace_bytes<'a>(
    patterns: &[&str],
    replacement: &mut RegexReplacement<'_, 'a, '_>,
    start: usize,
    subject: &[u8],
    limit: i64,
    mut remaining: usize,
    limits: crate::library::CallLimits<'_>,
) -> Result<String> {
    use laravel::{Pattern, RegexLimits, SplitOptions};
    use std::borrow::Cow;

    let output_cap = RegexLimits::default().output.max_output_bytes;
    let mut current = Cow::Borrowed(subject);
    for (index, pattern) in patterns.iter().enumerate() {
        limits.charge_work(
            1usize
                .saturating_add(pattern.len())
                .saturating_add(current.len()),
        )?;
        let mut policy = RegexLimits {
            max_matches: remaining,
            ..Default::default()
        };
        // Split fields and captures borrow the subject. Only the replacement
        // buffer is constrained by the formatter's output byte limit.
        policy.output.max_output_bytes = usize::MAX;
        policy.output.max_collection_items = usize::MAX;
        let compiled = upstream(Pattern::with_limits(pattern, policy))?;
        let (text, mut callback) = match replacement {
            RegexReplacement::Text(text) => (Some(*text), None),
            RegexReplacement::Each(values) => (values.get(start + index).copied(), None),
            RegexReplacement::Callback(callback) => (None, Some(&mut **callback)),
        };
        let mut template = Vec::new();
        if let Some(text) = text {
            limits.charge_work(text.len())?;
            template_parts(text, |part| {
                template.push(part);
                Ok(())
            })?;
        }
        let numbered = callback.is_some()
            || template
                .iter()
                .any(|part| matches!(part, TemplatePart::Capture(index) if *index != 0));
        let split_limit = if limit < 0 {
            -1
        } else {
            limit.saturating_add(1)
        };
        let fields = upstream(compiled.split_bytes(&current, SplitOptions::new(split_limit, 4)))?;
        remaining -= fields.len().saturating_sub(1);
        let capture_pattern = if numbered {
            limits.charge_work(pattern.len())?;
            if let Some(budget) = limits.work {
                policy.output.max_collection_items =
                    budget.remaining_work() / std::mem::size_of::<laravel::SplitPart<&[u8]>>();
            }
            Some(upstream(Pattern::with_limits(pattern, policy))?)
        } else {
            None
        };
        let collect_captures = |split_limit| -> Result<_> {
            let Some(compiled) = &capture_pattern else {
                return Ok(Vec::new());
            };
            limits.charge_work(current.len())?;
            let result = compiled.split_bytes(&current, SplitOptions::new(split_limit, 6));
            let parts = match result {
                Err(error)
                    if error
                        .to_string()
                        .contains("PCRE split item count limit exceeded") =>
                {
                    return Err(crate::error::Error::new(
                        crate::error::ErrorKind::Limit,
                        "render work limit exceeded",
                        None,
                    ));
                }
                result => upstream(result)?,
            };
            limits.charge_work(
                parts
                    .len()
                    .saturating_mul(std::mem::size_of::<laravel::SplitPart<&[u8]>>()),
            )?;
            Ok(parts)
        };
        let captures = collect_captures(split_limit)?;
        // An offset and length identify a borrowed field without comparing its bytes.
        // Lookaround captures can alias those fields, so track ambiguous positions.
        let mut positions = std::collections::HashMap::new();
        for (index, part) in captures.iter().enumerate() {
            if let laravel::SplitPart::Offset(text, offset) = part {
                positions
                    .entry((*offset, text.len()))
                    .and_modify(|position| *position = None)
                    .or_insert(Some(index));
            }
        }
        let mut output = Vec::new();
        let mut captured_to = 0;
        for (index, pair) in fields.windows(2).enumerate() {
            let (prefix, offset) = split_offset(pair[0])?;
            let (next_field, next) = split_offset(pair[1])?;
            let whole = current
                .get(offset + prefix.len()..next)
                .ok_or_else(|| render_error("PCRE returned an invalid capture range"))?;
            let boundary = if !numbered {
                0
            } else if index + 2 == fields.len() {
                captures.len().saturating_sub(1)
            } else if let Some(boundary) = positions
                .get(&(next as i64, next_field.len()))
                .copied()
                .flatten()
            {
                boundary
            } else {
                // A bounded split through just this match disambiguates the field
                // position. The unsplit tail occupies that slot without captures.
                collect_captures(index as i64 + 2)?.len().saturating_sub(1)
            };
            let mut append = |text: &[u8]| {
                if text.len() > output_cap.saturating_sub(output.len()) {
                    return Err(render_error("formatting output byte limit exceeded"));
                }
                limits.charge_work(text.len())?;
                output.extend_from_slice(text);
                Ok(())
            };
            append(prefix)?;
            if let Some(callback) = callback.as_deref_mut() {
                let mut values = Vec::new();
                let groups = captures.get(captured_to + 1..boundary).unwrap_or_default();
                // Delimiter captures already omit unmatched trailing groups.
                // Interior gaps are emitted as empty captures at offset -1.
                let groups = groups.iter().map(|part| match part {
                    laravel::SplitPart::Text(bytes) | laravel::SplitPart::Offset(bytes, _) => {
                        *bytes
                    }
                });
                for bytes in std::iter::once(whole).chain(groups) {
                    let capture = std::str::from_utf8(bytes)
                        .map_err(|_| render_error("PCRE capture is not valid UTF-8"))?;
                    limits.charge_work(1 + capture.len())?;
                    values.push(Value::string(capture.to_owned()));
                }
                let value = callback.call(&[Value::List(values)])?;
                let text = string(&value)
                    .ok_or_else(|| render_error("replace_matches closure must return a string"))?;
                append(text.as_bytes())?;
            }
            for part in &template {
                limits.charge_work(1)?;
                match part {
                    TemplatePart::Text(text) => append(text.as_bytes())?,
                    TemplatePart::Capture(0) => append(whole)?,
                    TemplatePart::Capture(group) => {
                        if let Some(capture) = captures.get(captured_to + group)
                            && captured_to + group < boundary
                        {
                            let (laravel::SplitPart::Text(bytes)
                            | laravel::SplitPart::Offset(bytes, _)) = capture;
                            append(bytes)?;
                        }
                    }
                }
            }
            captured_to = boundary;
        }
        if let Some(&tail) = fields.last() {
            let (text, _) = split_offset(tail)?;
            if text.len() > output_cap.saturating_sub(output.len()) {
                return Err(render_error("formatting output byte limit exceeded"));
            }
            limits.charge_work(text.len())?;
            output.extend_from_slice(text);
        }
        current = Cow::Owned(output);
    }
    String::from_utf8(current.into_owned())
        .map_err(|_| render_error("PCRE replacement is not valid UTF-8"))
}

fn split_offset(part: laravel::SplitPart<&[u8]>) -> Result<(&[u8], usize)> {
    match part {
        laravel::SplitPart::Offset(text, offset) if offset >= 0 => Ok((text, offset as usize)),
        _ => Err(render_error("PCRE returned an invalid split range")),
    }
}

fn numeric_reference<'s>(text: &'s str, marker: &str) -> Option<(usize, &'s str)> {
    let braced = marker == "$" && text.starts_with('{');
    let digits = if braced { &text[1..] } else { text };
    let length = digits
        .bytes()
        .take(2)
        .take_while(u8::is_ascii_digit)
        .count();
    let tail = &digits[length..];
    let tail = if braced {
        tail.strip_prefix('}')?
    } else {
        tail
    };
    Some((digits[..length].parse().ok()?, tail))
}
