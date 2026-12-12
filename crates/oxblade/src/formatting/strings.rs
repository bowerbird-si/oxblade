use super::arguments::{Args, formatted, from_number, metered_fields, string, text_bytes};
use super::{dispatch, render_error, string_patterns, string_prefix, string_search, upstream};
use crate::error::Result;
use crate::value::{Arg, Value};
use laravel_rust_format_core::str as laravel;

pub(super) fn function<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    // Laravel's static replacement functions follow PHP's search/replacement/subject order.
    match name {
        "replace" | "replace_with" | "replace_many" | "replace_array" | "replace_first"
        | "replace_last" | "replace_start" | "replace_end" => {
            replace(name, args, args.str(2), Some(3))
        }
        "remove" | "remove_with" | "swap" => remove_or_swap(name, args, args.str(1), Some(2)),
        "substr_replace" | "substr_replace_values" => string_search::substr_replace(args, None),
        "is" => string_search::wildcard(args.str(1), args, 0, 2),
        "match" | "match_first" | "match_all" | "is_match" => {
            string_patterns::regex(name, args, None)
        }
        "parse_callback" => string_search::parse_callback(args),
        "flush_cache" => dispatch!(name, args, {
            "flush_cache" => 0..=0, {
                laravel::flush_cache();
                Ok(Value::Null)
            };
        }),
        _ => subject_first(name, args.str(0), args.skip(1)),
    }
}

pub(super) fn method<'a>(
    name: &str,
    subject: &str,
    args: Args<'_, 'a, '_>,
) -> Option<Result<Value<'a>>> {
    match name {
        "replace" | "replace_with" | "replace_many" | "replace_array" | "replace_first"
        | "replace_last" | "replace_start" | "replace_end" => {
            replace(name, args, Ok(subject), None)
        }
        "remove" | "remove_with" | "swap" => remove_or_swap(name, args, Ok(subject), None),
        "substr_replace" | "substr_replace_values" => {
            string_search::substr_replace(args, Some(subject))
        }
        "is" => string_search::wildcard(Ok(subject), args, 0, 1),
        "match" | "match_first" | "match_all" | "is_match" => {
            string_patterns::regex(name, args, Some(subject))
        }
        _ => subject_first(name, Ok(subject), args),
    }
}

fn subject_first<'a>(
    name: &str,
    subject: Result<&str>,
    args: Args<'_, 'a, '_>,
) -> Option<Result<Value<'a>>> {
    let source = subject;
    let subject = || {
        let subject = source.clone()?;
        if !matches!(
            name,
            "repeat"
                | "append"
                | "prepend"
                | "limit"
                | "limit_with"
                | "words"
                | "words_with"
                | "to_base64"
                | "from_base64"
                | "from_base64_with"
                | "word_wrap"
                | "word_wrap_with"
                | "pad_both"
                | "pad_both_with"
                | "pad_left"
                | "pad_left_with"
                | "pad_right"
                | "pad_right_with"
        ) {
            args.limits.charge_work(subject.len())?;
        }
        Ok(subject)
    };
    const VARIADIC: usize = usize::MAX;
    dispatch!(name, args, {
        "append" | "prepend" => 0..=VARIADIC, concatenate(name, subject()?, args);
        "upper" => 0..=0, formatted(laravel::upper(subject()?));
        "lower" => 0..=0, formatted(laravel::lower(subject()?));
        "title" => 0..=0, formatted(laravel::title(subject()?));
        "ucfirst" => 0..=0, formatted(laravel::ucfirst(subject()?));
        "lcfirst" => 0..=0, formatted(laravel::lcfirst(subject()?));
        "ucwords" | "ucwords_with" => 0..=1, {
            let subject = subject()?;
            Ok(match args.opt_str(0)? {
                Some(separators) => laravel::ucwords_with(subject, separators).map_or(Value::Null, Value::string),
                None => Value::string(laravel::ucwords(subject)),
            })
        };
        "ucsplit" => 0..=0, metered_fields(laravel::ucsplit(subject()?), args.limits);
        "headline" => 0..=0, formatted(laravel::headline(subject()?));
        "ascii" | "ascii_with" => 0..=1, formatted(laravel::ascii_with(subject()?, args.str_or(0, "en")?));
        "slug" | "slug_with" => 0..=3, {
            let subject = subject()?;
            let separator = args.str_or(0, "-")?;
            let mut slug = laravel::Slug::new().separator(separator);
            let language = if args.len() >= 2 {
                let language = args.opt_str(1)?;
                slug = slug.language(language);
                language
            } else {
                Some("en")
            };
            if args.len() == 3 {
                let dictionary = args.string_map(2)?;
                meter_slug_dictionary(subject, separator, language, &dictionary, args)?;
                slug = slug.dictionary(dictionary);
            }
            formatted(slug.apply(subject))
        };
        "limit" | "limit_with" => 0..=3, {
            let width = count(args, 0, 100)?;
            let end = args.str_or(1, "...")?;
            let preserve = args.bool_or(2, false)?;
            string_prefix::limit(subject()?, width, end, preserve, args.limits)
        };
        "words" | "words_with" => 0..=2, string_prefix::words(
            subject()?, count(args, 0, 100)?, args.str_or(1, "...")?, args.limits
        );
        "plural" => 0..=1, formatted(laravel::plural(subject()?, args.number_or(0, 2)?));
        "plural_with_count" => 1..=1, formatted(laravel::plural_with_count(subject()?, args.number(0)?));
        "pluralize" => 0..=0, formatted(laravel::pluralize(subject()?));
        "singular" => 0..=0, formatted(laravel::singular(subject()?));
        "plural_studly" => 0..=1, formatted(laravel::plural_studly(subject()?, args.number_or(0, 2)?));
        "plural_pascal" => 0..=1, formatted(laravel::plural_pascal(subject()?, args.number_or(0, 2)?));
        "camel" => 0..=0, formatted(laravel::camel(subject()?));
        "kebab" => 0..=0, formatted(laravel::kebab(subject()?));
        "snake" | "snake_with" => 0..=1, formatted(laravel::snake_with(subject()?, args.str_or(0, "_")?));
        "studly" | "studly_with" => 0..=1, formatted(laravel::studly_with(subject()?, args.bool_or(0, false)?));
        "pascal" | "pascal_with" => 0..=1, formatted(laravel::pascal_with(subject()?, args.bool_or(0, false)?));
        "convert_case" | "convert_case_with" => 0..=1, formatted(laravel::convert_case_with(subject()?, case_mode(args)?));
        "initials" | "initials_with" => 0..=1, formatted(laravel::initials_with(subject()?, args.bool_or(0, false)?));
        "apa" => 0..=0, formatted(laravel::apa(subject()?));
        "deduplicate" | "deduplicate_with" => 0..=1, {
            let subject = subject()?;
            Ok(if args.len() == 0 {
                Value::string(laravel::deduplicate(subject))
            } else {
                let single;
                let many;
                let characters = if let Some(value) = string(args.value(0)?) {
                    single = [value];
                    single.as_slice()
                } else {
                    many = args.strings(0)?;
                    many.as_slice()
                };
                deduplicate_with(subject, characters, args.limits)?.map_or(Value::Null, Value::string)
            })
        };
        "to_base64" => 0..=0, {
            let text = subject()?;
            args.limits
                .build_text(super::php_strings::base64_encoded_len(text.len()))?;
            formatted(laravel::to_base64(text))
        };
        "from_base64" | "from_base64_with" => 0..=1, {
            let text = subject()?;
            let strict = args.bool_or(0, false)?;
            if !string_prefix::base64_input(text, strict, args.limits)? {
                return Ok(Value::Bool(false));
            }
            laravel::from_base64_with(text, strict).map_or(Ok(Value::Bool(false)), text_bytes)
        };
        "transliterate" | "transliterate_with" => 0..=1, formatted(if args.len() == 0 {
            laravel::transliterate(subject()?)
        } else {
            laravel::transliterate_with(subject()?, args.opt_str(0)?)
        });
        "trim" | "trim_with" | "ltrim" | "ltrim_with" | "rtrim" | "rtrim_with" => 0..=1,
            trim(name, subject()?, args.opt_str(0)?);
        "squish" => 0..=0, formatted(laravel::squish(subject()?));
        "numbers" => 0..=0, formatted(laravel::numbers(subject()?));
        "reverse" => 0..=0, formatted(laravel::reverse(subject()?));
        "mask" | "mask_with" => 2..=3, format_result(laravel::mask_with(subject()?, args.str(0)?, args.int(1)?, args.opt_int(2)?));
        "pad_both" | "pad_both_with" => 1..=2, super::php_strings::bounded_pad(subject()?, args.int(0)?, args.str_or(1, " ")?, laravel_rust_format_core::php::Pad::Both, args.limits, true);
        "pad_left" | "pad_left_with" => 1..=2, super::php_strings::bounded_pad(subject()?, args.int(0)?, args.str_or(1, " ")?, laravel_rust_format_core::php::Pad::Left, args.limits, true);
        "pad_right" | "pad_right_with" => 1..=2, super::php_strings::bounded_pad(subject()?, args.int(0)?, args.str_or(1, " ")?, laravel_rust_format_core::php::Pad::Right, args.limits, true);
        "repeat" => 1..=1, { let text = subject()?; let count = args.int(0)?; super::php_strings::charge_repeat(text, count, args.limits)?; format_result(laravel::repeat(text, count)) };
        "word_count" | "word_count_with" => 0..=1, Ok(Value::Int(laravel::word_count_with(subject()?, args.str_or(0, "")?.as_bytes()) as i64));
        "word_wrap" | "word_wrap_with" => 0..=3, {
            let text = subject()?;
            let width = args.int_or(0, 75)?;
            let br = args.str_or(1, "\n")?;
            let cut = args.bool_or(2, false)?;
            super::wordwrap::charge(text, width, br, cut, true, args.limits)?;
            format_result(laravel::word_wrap_with(text, width, br, cut))
        };
    })
    .or_else(|| {
        #[cfg(feature = "markdown")]
        let result = string_search::subject_first(name, source.clone(), args)
            .or_else(|| string_patterns::markdown(name, source, args));
        #[cfg(not(feature = "markdown"))]
        let result = string_search::subject_first(name, source, args);
        result
    })
}

fn concatenate<'a>(name: &str, subject: &str, args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let mut output = String::new();
    if name == "append" {
        args.limits.charge_work(subject.len())?;
        output.push_str(subject);
    }
    for index in 0..args.len() {
        let value = args.value(index)?;
        if let Some(text) = string(value) {
            args.limits.charge_work(text.len())?;
            output.push_str(text);
        } else {
            let number = args
                .number(index)
                .map_err(|_| args.invalid(index, "a string, character, or number"))?;
            let text = from_number(number).display()?;
            args.limits.charge_work(text.len())?;
            output.push_str(&text);
        }
    }
    if name == "prepend" {
        args.limits.charge_work(subject.len())?;
        output.push_str(subject);
    }
    formatted(output)
}

fn replace<'a>(
    name: &str,
    args: Args<'_, 'a, '_>,
    subject: Result<&str>,
    static_option_index: Option<usize>,
) -> Option<Result<Value<'a>>> {
    let optional = static_option_index.unwrap_or(2);
    Some((|| {
        args.check(
            optional,
            optional + usize::from(matches!(name, "replace" | "replace_with" | "replace_many")),
        )?;
        let subject = subject?;
        let replacement = || args.str(1);
        let search = || args.str(0);
        formatted(match name {
            "replace" | "replace_with" | "replace_many" => {
                let sensitive = args.bool_or(optional, true)?;
                match (string(args.value(0)?), string(args.value(1)?)) {
                    (Some(search), Some(replacement)) => {
                        replace_one(args, search, replacement, subject, sensitive)?
                    }
                    (search, replacement) => {
                        let searches = if let Some(search) = search {
                            vec![search]
                        } else {
                            args.strings(0)?
                        };
                        let replacements;
                        let replacement = if let Some(replacement) = replacement {
                            laravel::Replacements::All(replacement)
                        } else {
                            replacements = args.strings(1)?;
                            laravel::Replacements::Each(&replacements)
                        };
                        replace_many(args, &searches, replacement, subject, sensitive)?
                    }
                }
            }
            "replace_array" => {
                let search = search()?;
                let replacements = args.optional_strings(1)?;
                args.limits
                    .charge_work(subject.len().saturating_add(search.len()))?;
                if !search.is_empty() {
                    let matches = subject.matches(search).count();
                    args.limits.charge_work(subject.len())?;
                    for text in replacements.iter().take(matches).flatten() {
                        args.limits.charge_work(text.len())?;
                    }
                }
                return format_result(laravel::replace_array(search, &replacements, subject));
            }
            _ => replace_at(name, search()?, replacement()?, subject, args.limits)?,
        })
    })())
}

fn replace_at(
    name: &str,
    search: &str,
    replacement: &str,
    subject: &str,
    limits: crate::library::CallLimits<'_>,
) -> Result<String> {
    use crate::library::text_work;
    let at = if search.is_empty() {
        None
    } else {
        match name {
            "replace_first" => text_work::find(subject, search, limits)?,
            "replace_last" => text_work::rfind(subject, search, limits)?,
            "replace_start" => text_work::affix(subject, search, false, limits)?.then_some(0),
            _ => text_work::affix(subject, search, true, limits)?
                .then(|| subject.len() - search.len()),
        }
    };
    let Some(at) = at else {
        limits.charge_work(subject.len())?;
        return Ok(subject.to_owned());
    };
    let tail = &subject[at + search.len()..];
    let len = at
        .saturating_add(replacement.len())
        .saturating_add(tail.len());
    limits.charge_work(len)?;
    let mut output = String::new();
    output.push_str(&subject[..at]);
    output.push_str(replacement);
    output.push_str(tail);
    Ok(output)
}

fn remove_or_swap<'a>(
    name: &str,
    args: Args<'_, 'a, '_>,
    subject: Result<&str>,
    static_option_index: Option<usize>,
) -> Option<Result<Value<'a>>> {
    let optional = static_option_index.unwrap_or(1);
    Some((|| {
        args.check(optional, optional + usize::from(name != "swap"))?;
        let subject = subject?;
        if name == "swap" {
            let map = args.string_map(0)?;
            return formatted(swap(&map, subject, args.limits)?);
        }
        let sensitive = args.bool_or(optional, true)?;
        formatted(if let Some(search) = string(args.value(0)?) {
            replace_one(args, search, "", subject, sensitive)?
        } else {
            replace_many(
                args,
                &args.strings(0)?,
                laravel::Replacements::All(""),
                subject,
                sensitive,
            )?
        })
    })())
}

fn deduplicate_with(
    subject: &str,
    patterns: &[&str],
    limits: crate::library::CallLimits<'_>,
) -> Result<Option<String>> {
    if limits.work.is_none() {
        return Ok(laravel::deduplicate_with(subject, patterns));
    }
    let mut current = Some(subject.to_owned());
    for pattern in patterns {
        let input = current.as_deref().unwrap_or_default();
        limits.charge_work(input.len().saturating_add(pattern.len()))?;
        current = laravel::deduplicate_with(input, &[*pattern]);
        if let Some(text) = &current {
            limits.charge_work(text.len())?;
        }
    }
    Ok(current)
}

pub(super) fn swap(
    map: &[(&str, &str)],
    subject: &str,
    limits: crate::library::CallLimits<'_>,
) -> Result<String> {
    use std::{cmp::Reverse, collections::HashMap};

    if limits.work.is_none() {
        return Ok(laravel::swap(map, subject));
    }
    let mut terms = HashMap::new();
    for &(key, replacement) in map {
        limits.charge_work(1 + key.len())?;
        if !key.is_empty() {
            terms.insert(key, replacement);
        }
    }
    let mut lengths: Vec<_> = terms.keys().map(|key| key.len()).collect();
    lengths.sort_unstable_by_key(|&length| Reverse(length));
    lengths.dedup();

    let mut output = String::new();
    let mut tail = subject;
    while let Some(first) = tail.chars().next() {
        let mut matched = None;
        for &length in &lengths {
            limits.charge_work(1)?;
            if let Some(prefix) = tail.get(..length) {
                limits.charge_work(length)?;
                if let Some(&replacement) = terms.get(prefix) {
                    matched = Some((length, replacement));
                    break;
                }
            }
        }
        let (length, text) = matched.unwrap_or_else(|| {
            let length = first.len_utf8();
            (length, &tail[..length])
        });
        limits.charge_work(text.len())?;
        output.push_str(text);
        tail = &tail[length..];
    }
    Ok(output)
}

// Stage a custom dictionary for accounting only. The upstream Slug still
// supplies the result and owns all lowercasing, filtering and trimming.
fn meter_slug_dictionary(
    subject: &str,
    separator: &str,
    language: Option<&str>,
    dictionary: &[(&str, &str)],
    args: Args<'_, '_, '_>,
) -> Result<()> {
    use std::borrow::Cow;

    if args.limits.work.is_none() || dictionary.is_empty() {
        return Ok(());
    }

    let text = match language {
        Some(language) if !matches!(language, "" | "0") => {
            args.limits.charge_work(subject.len())?;
            Cow::Owned(laravel::ascii_with(subject, language))
        }
        _ => Cow::Borrowed(subject),
    };
    args.limits.charge_work(text.len())?;
    let flip = if separator == "-" { '_' } else { '-' };
    let mut current = Cow::Borrowed(text.as_ref());
    if text.contains(flip) {
        let mut output = String::new();
        let mut rest = text.as_ref();
        while let Some(index) = rest.find(flip) {
            let (prefix, run) = rest.split_at(index);
            let tail = run.trim_start_matches(flip);
            args.limits.charge_work(prefix.len())?;
            output.push_str(prefix);
            string_patterns::expand_run_separator(
                separator,
                &run[..run.len() - tail.len()],
                &mut output,
                args.limits,
            )?;
            rest = tail;
        }
        args.limits.charge_work(rest.len())?;
        output.push_str(rest);
        current = Cow::Owned(output);
    }
    for &(from, to) in dictionary {
        if from.is_empty() {
            continue;
        }
        args.limits
            .charge_work(separator.len().saturating_mul(2).saturating_add(to.len()))?;
        let replacement = format!("{separator}{to}{separator}");
        current = Cow::Owned(replace_one(args, from, &replacement, &current, true)?);
    }
    args.limits.charge_work(current.len())
}

fn replace_one(
    args: Args<'_, '_, '_>,
    search: &str,
    replacement: &str,
    subject: &str,
    sensitive: bool,
) -> Result<String> {
    args.limits
        .charge_work(subject.len().saturating_add(search.len()))?;
    if args.limits.work.is_some() && !search.is_empty() && !replacement.is_empty() {
        let bytes = if sensitive {
            let removed = subject.matches(search).count();
            subject
                .len()
                .saturating_sub(removed.saturating_mul(search.len()))
                .saturating_add(removed.saturating_mul(replacement.len()))
        } else {
            // The upstream fold can match differently sized Unicode scalars.
            // Two bounded, short replacements measure the exact removed bytes
            // and occurrence count without duplicating its matching rules.
            args.limits
                .charge_work(subject.len().saturating_add(search.len()).saturating_mul(2))?;
            let stripped = laravel::replace_with(search, "", subject, false).len();
            let marked = laravel::replace_with(search, "x", subject, false).len();
            stripped.saturating_add(
                marked
                    .saturating_sub(stripped)
                    .saturating_mul(replacement.len()),
            )
        };
        args.limits.charge_work(bytes)?;
    }
    Ok(laravel::replace_with(
        search,
        replacement,
        subject,
        sensitive,
    ))
}

fn replace_many(
    args: Args<'_, '_, '_>,
    searches: &[&str],
    replacement: laravel::Replacements<'_>,
    subject: &str,
    sensitive: bool,
) -> Result<String> {
    args.limits.charge_work(subject.len())?;
    let mut output = subject.to_owned();
    for (index, search) in searches.iter().enumerate() {
        let replacement = match replacement {
            laravel::Replacements::All(text) => text,
            laravel::Replacements::Each(text) => text.get(index).copied().unwrap_or_default(),
        };
        output = replace_one(args, search, replacement, &output, sensitive)?;
    }
    Ok(output)
}

fn count(args: Args<'_, '_, '_>, index: usize, default: i64) -> Result<usize> {
    usize::try_from(args.int_or(index, default)?)
        .map_err(|_| args.invalid(index, "a nonnegative size"))
}

fn trim<'a>(name: &str, subject: &str, characters: Option<&str>) -> Result<Value<'a>> {
    let text = if let Some(characters) = characters {
        let subject = subject.as_bytes();
        let characters = characters.as_bytes();
        let trimmed = match name {
            "ltrim" | "ltrim_with" => laravel::ltrim_with(subject, characters),
            "rtrim" | "rtrim_with" => laravel::rtrim_with(subject, characters),
            _ => laravel::trim_with(subject, characters),
        };
        std::str::from_utf8(trimmed).map_err(|error| render_error(error.to_string()))?
    } else {
        match name {
            "ltrim" | "ltrim_with" => laravel::ltrim(subject),
            "rtrim" | "rtrim_with" => laravel::rtrim(subject),
            _ => laravel::trim(subject),
        }
    };
    formatted(text.to_owned())
}

fn format_result<'a>(value: laravel_rust_format_core::Result<String>) -> Result<Value<'a>> {
    upstream(value).and_then(formatted)
}

fn case_mode(args: Args<'_, '_, '_>) -> Result<laravel::CaseMode> {
    use laravel::CaseMode::*;
    Ok(match args.int_or(0, 3)? {
        0 => Upper,
        1 => Lower,
        2 => Title,
        3 => Fold,
        4 => UpperSimple,
        5 => LowerSimple,
        6 => TitleSimple,
        7 => FoldSimple,
        _ => return Err(args.invalid(0, "an MB_CASE mode from 0 to 7")),
    })
}

pub(super) fn transliterate_strict<'a>(
    receiver: Option<&str>,
    mut args: Vec<Arg<'a, '_>>,
    limits: crate::library::CallLimits<'_>,
) -> Result<Value<'a>> {
    let name = "transliterate_strict";
    let subject_count = usize::from(receiver.is_none());
    Args::new(name, &args).check(subject_count + 1, subject_count + 2)?;
    let Some(Arg::Closure(callback)) = args.pop() else {
        return Err(render_error(
            "transliterate_strict expects a closure as its last argument",
        ));
    };
    let args = Args::new(name, &args);
    let subject = match receiver {
        Some(subject) => subject,
        None => args.str(0)?,
    };
    let unknown = args.opt_str(subject_count)?;
    limits.charge_work(subject.len())?;
    let mut callback_error = None;
    let result = laravel::transliterate_strict(subject, unknown, |text| {
        let result = limits
            .charge_work(text.len())
            .and_then(|()| callback.call(&[Value::string(text.to_owned())]))
            .and_then(|value| match value {
                Value::Str(value) | Value::Html(value) => Ok(value.into_owned()),
                value if value.is_marked_html() => {
                    Ok(value.html_str().unwrap_or_default().to_owned())
                }
                value => {
                    let text = string(&value).ok_or_else(|| {
                        render_error("transliterate_strict closure must return a string")
                    })?;
                    limits.charge_work(text.len())?;
                    Ok(text.to_owned())
                }
            })
            .and_then(|value| {
                limits.charge_work(value.len())?;
                Ok(value)
            });
        result.map_err(|error| {
            let upstream = laravel_rust_format_core::Error::invalid_argument(error.to_string());
            callback_error = Some(error);
            upstream
        })
    });
    if let Some(error) = callback_error {
        return Err(error);
    }
    let output = upstream(result)?;
    limits.charge_work(output.len())?;
    formatted(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concatenation_displays_strings_and_numbers_in_argument_order() {
        for (name, expected) in [("append", "é[2-0.5"), ("prepend", "[2-0.5é")] {
            let args = [
                Arg::Value(Value::string("[")),
                Arg::Value(Value::Int(2)),
                Arg::Value(Value::Float(-0.5)),
            ];
            let result = method(name, "é", Args::new(name, &args)).unwrap().unwrap();
            assert_eq!(result.as_str(), Some(expected));
            let result = method(name, "é", Args::new(name, &[])).unwrap().unwrap();
            assert_eq!(result.as_str(), Some("é"));
        }

        for value in [
            Value::Bool(true),
            Value::List(vec![]),
            Value::Map(Default::default()),
            Value::Null,
        ] {
            let args = [Arg::Value(value)];
            assert!(
                method("append", "é", Args::new("append", &args))
                    .unwrap()
                    .is_err()
            );
        }
    }
}
