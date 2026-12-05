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
                    attempt(pattern)?;
                    if upstream(laravel::is_match(pattern, subject))? {
                        return Ok(Value::Bool(true));
                    }
                }
                Ok(Value::Bool(false))
            }
            _ => {
                let pattern = args.str(0)?;
                attempt(pattern)?;
                let text = upstream(laravel::match_first(pattern, subject))?;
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
    // The formatting library owns the replacement sequence and its cumulative match cap.
    // Charge each planned attempt before handing it the sequence.
    for pattern in &patterns {
        limits.charge_work(
            1usize
                .saturating_add(pattern.len())
                .saturating_add(if limit == 0 { 0 } else { subject.len() }),
        )?;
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
