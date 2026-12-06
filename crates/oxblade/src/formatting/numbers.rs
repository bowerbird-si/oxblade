use super::arguments::{Args, formatted, from_number};
use super::{dispatch, render_error, upstream};
use crate::error::Result;
use crate::value::Value;
use laravel_rust_format_core::{number, php};

pub(super) fn php<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    dispatch!(name, args, {
        "number_format" | "number_format_with" => 1..=4, formatted(number_format(args)?);
        "round" => 1..=2, Ok(Value::Float(php::round(args.number(0)?, precision_i32(args, 1)?)));
    })
}

fn number_format(args: Args<'_, '_, '_>) -> Result<String> {
    let number = args.number(0)?;
    let requested = args.int_or(1, 0)?;
    let point = args.opt_str(2)?.unwrap_or(".");
    let separator = args.opt_str(3)?.unwrap_or(",");
    let finite = !matches!(number, laravel_rust_format_core::PhpNumber::Float(n) if !n.is_finite());
    if finite {
        let places = usize::try_from(requested.max(0)).ok();
        args.limits.check_bytes(places.and_then(|places| {
            let decimal = if places > 0 { point.len() } else { 0 };
            places.checked_add(decimal)?.checked_add(1)
        }))?;
    }
    let precision = precision_i32(args, 1)?;
    // The upstream formatter only appends zeroes above 318 fractional places.
    // Probe the rounded integer part to count grouping separators.
    let probe_precision = precision.min(318);
    let probe = upstream(php::number_format_with(number, probe_precision, ".", ""))?;
    if !finite || (separator.is_empty() && point == "." && precision == probe_precision) {
        args.limits.check_bytes(Some(probe.len()))?;
        return Ok(probe);
    }
    let (whole, _) = probe.split_once('.').unwrap_or((&probe, ""));
    let digits = whole.strip_prefix('-').unwrap_or(whole).len();
    let places = precision.max(0) as usize;
    let decimal = if places > 0 { point.len() } else { 0 };
    args.limits.check_bytes(
        ((digits - 1) / 3)
            .checked_mul(separator.len())
            .and_then(|bytes| bytes.checked_add(whole.len()))
            .and_then(|bytes| bytes.checked_add(decimal))
            .and_then(|bytes| bytes.checked_add(places)),
    )?;
    upstream(php::number_format_with(number, precision, point, separator))
}

fn precision_i32(args: Args<'_, '_, '_>, index: usize) -> Result<i32> {
    i32::try_from(args.int_or(index, 0)?).map_err(|_| args.invalid(index, "a 32-bit precision"))
}

pub(super) fn number<'a>(name: &str, args: Args<'_, 'a, '_>) -> Option<Result<Value<'a>>> {
    use number::Precision;
    dispatch!(name, args, {
        "format" | "format_with" => 1..=5, {
            let locale = locale(args, 3, 4)?;
            formatted(locale.format(args.number(0)?, precision(args, 1)?))
        };
        "file_size" | "file_size_with" => 1..=3,
            formatted(number::file_size_with(args.number(0)?, precision(args, 1)?.unwrap_or(Precision::Exact(0))));
        "percentage" | "percentage_with" => 1..=5, formatted(locale(args, 3, 4)?.percentage(
            args.number(0)?, precision(args, 1)?.unwrap_or(Precision::Exact(0))
        ));
        "abbreviate" | "abbreviate_with" => 1..=3,
            formatted(number::abbreviate_with(args.number(0)?, precision(args, 1)?.unwrap_or(Precision::Exact(0))));
        "for_humans" | "for_humans_with" => 1..=4,
            formatted(number::for_humans_with(
                args.number(0)?,
                precision(args, 1)?.unwrap_or(Precision::Exact(0)),
                args.bool_or(3, false)?,
            ));
        "currency" | "currency_with" => 1..=5, {
            Ok(locale(args, 4, 3)?.currency(args.number(0)?, args.opt_str(1)?, args.opt_int(2)?)
                .map_or(Value::Bool(false), Value::string))
        };
        "ordinal" => 1..=3, upstream_text(locale(args, 1, 2)?.ordinal(args.number(0)?));
        "spell" | "spell_with" => 1..=5, upstream_text(locale(args, 3, 4)?.spell(
            args.number(0)?, args.opt_int(1)?, args.opt_int(2)?
        ));
        "spell_ordinal" => 1..=3, upstream_text(locale(args, 1, 2)?.spell_ordinal(args.number(0)?));
        "parse" | "parse_with" => 1..=3, {
            let output = match args.int_or(1, 3)? {
                1 => number::ParseType::Int32,
                2 => number::ParseType::Int64,
                3 => number::ParseType::Float,
                _ => return Err(args.invalid(1, "an ICU number format type (1, 2 or 3)")),
            };
            Ok(number::parse_with(args.scan(0)?, output, icu(args, 2)?)
                .map_err(|error| render_error(error.to_string()))?
                .map_or(Value::Bool(false), from_number))
        };
        "parse_int" => 1..=1, Ok(number::parse_int(args.scan(0)?).map_or(Value::Bool(false), Value::Int));
        "parse_float" => 1..=1, Ok(number::parse_float(args.scan(0)?).map_or(Value::Bool(false), Value::Float));
        "trim" => 1..=1, Ok(from_number(number::trim(args.number(0)?)));
        "clamp" => 3..=3, Ok(from_number(number::clamp(args.number(0)?, args.number(1)?, args.number(2)?)));
        "pairs" | "pairs_with" => 2..=4, {
            let pairs = number::pairs_with(args.number(0)?, args.number(1)?, args.number_or(2, 0)?, args.number_or(3, 1)?)
                .map_err(|error| render_error(error.to_string()))?;
            Ok(Value::List(pairs.into_iter().map(|pair| {
                Value::List(pair.into_iter().map(from_number).collect())
            }).collect()))
        };
    })
}

fn precision(args: Args<'_, '_, '_>, index: usize) -> Result<Option<number::Precision>> {
    let exact = args.opt_int(index)?;
    let max = args.opt_int(index + 1)?;
    Ok(max
        .map(number::Precision::Max)
        .or_else(|| exact.map(number::Precision::Exact)))
}

fn locale(
    args: Args<'_, '_, '_>,
    index: usize,
    icu_index: usize,
) -> Result<number::Locale<'static>> {
    number::Locale::new(args.str_or(index, "en")?, icu(args, icu_index)?)
        .map_err(|error| render_error(error.to_string()))
}

fn icu(args: Args<'_, '_, '_>, index: usize) -> Result<number::IcuData> {
    match args.opt_int(index)? {
        Some(major) => u32::try_from(major)
            .ok()
            .and_then(number::IcuData::from_major)
            .ok_or_else(|| args.invalid(index, "a supported ICU major version")),
        None => Ok(number::IcuData::default()),
    }
}

fn upstream_text<'a>(value: laravel_rust_format_core::Result<String>) -> Result<Value<'a>> {
    value
        .map_err(|error| render_error(error.to_string()))
        .and_then(formatted)
}
