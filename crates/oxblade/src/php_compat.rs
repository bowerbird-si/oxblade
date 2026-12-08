//! Pure-Rust PHP/Laravel compatibility primitives shared by core engine paths.
//!
//! When the `format` feature is enabled, these re-export the upstream implementations from
//! `laravel-rust-format-core`. When `format` is disabled, lightweight pure-Rust equivalents keep
//! translations, numeric ranges, attribute checks, array keys, and JSON/echo normalization working
//! without pulling in `laravel-rust-format-core`, `jiff`, or `comrak`.

#[cfg(feature = "format")]
use crate::{
    error::{Error, ErrorKind, Result},
    value::Value,
};

#[cfg(feature = "format")]
pub(crate) use laravel_rust_format_core::{PhpNumber, php, str};

/// Converts a Blade value to a PHP array key string.
#[cfg(feature = "format")]
pub(crate) fn array_key(value: &Value<'_>) -> Result<String> {
    Ok(match value.scalar() {
        Value::Null => String::new(),
        Value::Bool(value) => i64::from(value).to_string(),
        Value::Int(value) => value.to_string(),
        Value::Float(value) => float_key(value).to_string(),
        Value::Str(value) => value.into_owned(),
        _ => {
            return Err(Error::new(
                ErrorKind::Render,
                "PHP array keys must be scalar or null",
                None,
            ));
        }
    })
}

#[cfg(feature = "format")]
fn float_key(value: f64) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    let value = value.trunc();
    if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) {
        return value as i64;
    }
    let modulus = -(i64::MIN as f64) * 2.0;
    ((value % modulus) as i128) as i64
}

/// Pure-Rust unit method signature descriptor shared by `check` and `formatting`.
#[cfg(feature = "check")]
pub(crate) fn date_unit_signature(name: &str) -> Option<(&str, bool, bool)> {
    let (operation, suffix) = [
        "add_",
        "sub_",
        "start_of_",
        "end_of_",
        "diff_in_",
        "is_same_",
        "is_current_",
        "is_next_",
        "is_last_",
    ]
    .into_iter()
    .find_map(|prefix| name.strip_prefix(prefix).map(|suffix| (prefix, suffix)))?;
    let (suffix, overflow) = suffix
        .strip_suffix("_no_overflow")
        .map(|unit| (unit, Some(false)))
        .or_else(|| {
            suffix
                .strip_suffix("_with_overflow")
                .map(|unit| (unit, Some(true)))
        })
        .unwrap_or((suffix, None));
    let suffix = suffix.strip_suffix("_with").unwrap_or(suffix);
    let explicit = if suffix == "unit" {
        true
    } else if is_calendar_unit(suffix) {
        false
    } else {
        return None;
    };
    Some((operation, explicit, overflow.is_some()))
}

#[cfg(feature = "check")]
fn is_calendar_unit(name: &str) -> bool {
    matches!(
        name.trim_end_matches('s'),
        "microsecond"
            | "millisecond"
            | "second"
            | "minute"
            | "hour"
            | "day"
            | "weekday"
            | "weekend_day"
            | "weekendDay"
            | "week"
            | "month"
            | "quarter"
            | "year"
            | "decade"
            | "century"
            | "centurie"
            | "millennium"
            | "millennia"
    )
}

#[cfg(not(feature = "format"))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PhpNumber {
    Int(i64),
    Float(f64),
}

#[cfg(not(feature = "format"))]
impl PhpNumber {
    pub(crate) fn as_f64(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Float(f) => f,
        }
    }

    pub(crate) fn from_numeric_str(input: &str) -> Option<Self> {
        let trimmed = input.trim_matches(php_numeric_whitespace);
        let prefix = numeric_prefix(trimmed)?;
        if prefix.len() != trimmed.len() {
            return None;
        }
        if !prefix.contains(['.', 'e', 'E'])
            && let Ok(value) = prefix.parse::<i64>()
            && (value != i64::MIN || !input.ends_with(php_numeric_whitespace))
        {
            return Some(Self::Int(value));
        }
        prefix.parse::<f64>().ok().map(Self::Float)
    }
}

#[cfg(not(feature = "format"))]
fn php_numeric_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

#[cfg(not(feature = "format"))]
fn numeric_prefix(input: &str) -> Option<&str> {
    let input = input.trim_start_matches(php_numeric_whitespace);
    let bytes = input.as_bytes();
    let mut index = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let integer_end = scan_digits(bytes, index);
    let mut has_digits = index != integer_end;
    index = integer_end;
    if bytes.get(index) == Some(&b'.') {
        let start = index + 1;
        index = scan_digits(bytes, start);
        has_digits |= index != start;
    }
    if !has_digits {
        return None;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        let start = index + 1 + usize::from(matches!(bytes.get(index + 1), Some(b'+' | b'-')));
        let end = scan_digits(bytes, start);
        if end != start {
            index = end;
        }
    }
    Some(&input[..index])
}

#[cfg(not(feature = "format"))]
fn scan_digits(bytes: &[u8], start: usize) -> usize {
    start
        + bytes[start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
}

#[cfg(not(feature = "format"))]
pub(crate) mod php {
    use std::fmt::Write as _;

    use super::PhpNumber;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub(crate) enum PhpKeyRef<'a> {
        Int(i64),
        String(&'a str),
    }

    impl<'a> PhpKeyRef<'a> {
        pub(crate) fn from_string(key: &'a str) -> Self {
            if let Ok(int) = key.parse::<i64>()
                && (key == "0" || !key.strip_prefix('-').unwrap_or(key).starts_with(['0', '+']))
            {
                Self::Int(int)
            } else {
                Self::String(key)
            }
        }
    }

    pub(crate) trait EchoValue {
        fn into_number(self) -> PhpNumber;
    }

    impl EchoValue for PhpNumber {
        fn into_number(self) -> PhpNumber {
            self
        }
    }

    impl EchoValue for f64 {
        fn into_number(self) -> PhpNumber {
            PhpNumber::Float(self)
        }
    }

    impl EchoValue for i64 {
        fn into_number(self) -> PhpNumber {
            PhpNumber::Int(self)
        }
    }

    pub(crate) fn echo(value: impl EchoValue) -> String {
        match value.into_number() {
            PhpNumber::Int(n) => n.to_string(),
            PhpNumber::Float(f) => echo_float(f),
        }
    }

    fn echo_float(value: f64) -> String {
        if value.is_nan() {
            return "NAN".into();
        }
        if value.is_infinite() {
            return if value.is_sign_negative() {
                "-INF"
            } else {
                "INF"
            }
            .into();
        }
        general(value, 14, 'E')
    }

    fn general(value: f64, precision: usize, exponent_marker: char) -> String {
        let magnitude = value.abs();
        let scientific = format!("{magnitude:.places$e}", places = precision - 1);
        let Some((mantissa, exponent)) = scientific.split_once('e') else {
            return scientific;
        };
        let Ok(exponent) = exponent.parse::<i32>() else {
            return scientific;
        };
        let (leading, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let scientific_notation = exponent < -4 || exponent >= precision as i32;
        let fraction = if scientific_notation
            && fraction.ends_with('0')
            && is_downward_midpoint(magnitude, exponent - fraction.len() as i32, fraction.len())
        {
            fraction
        } else {
            fraction.trim_end_matches('0')
        };

        let mut output = String::new();
        if value.is_sign_negative() {
            output.push('-');
        }
        if scientific_notation {
            output.push_str(leading);
            output.push('.');
            output.push_str(if fraction.is_empty() { "0" } else { fraction });
            let _ = write!(output, "{exponent_marker}{exponent:+}");
        } else if exponent < 0 {
            output.push_str("0.");
            output.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
            output.push_str(leading);
            output.push_str(fraction);
        } else {
            output.push_str(leading);
            let whole_digits = (exponent as usize).min(fraction.len());
            output.push_str(&fraction[..whole_digits]);
            output.extend(std::iter::repeat_n('0', exponent as usize - whole_digits));
            if whole_digits < fraction.len() {
                output.push('.');
                output.push_str(&fraction[whole_digits..]);
            }
        }
        output
    }

    fn is_downward_midpoint(value: f64, decimal_power: i32, places: usize) -> bool {
        let bits = value.to_bits();
        let biased_exponent = (bits >> 52) as i32;
        let significand = bits & ((1 << 52) - 1) | (u64::from(biased_exponent != 0) << 52);
        let trailing = significand.trailing_zeros();
        if significand == 0 || biased_exponent.max(1) - 1075 + trailing as i32 != decimal_power - 1
        {
            return false;
        }
        if decimal_power > 0
            && !5_u64
                .checked_pow(decimal_power as u32)
                .is_some_and(|factor| (significand >> trailing).is_multiple_of(factor))
        {
            return false;
        }
        let extended = format!("{value:.digits$e}", digits = places + 1);
        let mantissa = extended.split('e').next().unwrap_or(&extended);
        mantissa.ends_with("05")
    }

    pub(crate) fn intval(value: &PhpNumber) -> i64 {
        match *value {
            PhpNumber::Int(n) => n,
            PhpNumber::Float(value) => {
                const LOWER: f64 = i64::MIN as f64;
                const UPPER: f64 = -LOWER;
                if !value.is_finite() {
                    0
                } else if (LOWER..UPPER).contains(&value) {
                    value as i64
                } else {
                    let magnitude = value.abs() % (UPPER * 2.0);
                    let bits = magnitude as u64;
                    if value.is_sign_negative() {
                        bits.wrapping_neg() as i64
                    } else {
                        bits as i64
                    }
                }
            }
        }
    }

    pub(crate) fn loose_eq(text: &str, number: &PhpNumber) -> bool {
        if number.as_f64().is_nan() {
            return false;
        }
        match PhpNumber::from_numeric_str(text) {
            Some(PhpNumber::Int(other)) => match *number {
                PhpNumber::Int(n) => n == other,
                PhpNumber::Float(f) => f == other as f64,
            },
            Some(PhpNumber::Float(other)) => number.as_f64() == other,
            None => echo(*number) == text,
        }
    }

    pub(crate) fn nl2br(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    out.push_str("<br />\r");
                    if bytes.get(i + 1) == Some(&b'\n') {
                        out.push('\n');
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'\n' => {
                    out.push_str("<br />\n");
                    if bytes.get(i + 1) == Some(&b'\r') {
                        out.push('\r');
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                _ => {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
                        i += 1;
                    }
                    out.push_str(&text[start..i]);
                }
            }
        }
        out
    }
}

#[cfg(not(feature = "format"))]
pub(crate) mod str {
    pub(crate) fn upper(value: &str) -> String {
        value.to_uppercase()
    }

    pub(crate) fn ucfirst(value: &str) -> String {
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let mut out = String::with_capacity(value.len());
        match first {
            'ǆ' | 'Ǆ' => out.push('ǅ'),
            'ǉ' | 'Ǉ' => out.push('ǈ'),
            'ǌ' | 'Ǌ' => out.push('ǋ'),
            'ǳ' | 'Ǳ' => out.push('ǲ'),
            _ => {
                let mut upper = first.to_uppercase();
                if let Some(head) = upper.next() {
                    out.push(head);
                    for rest in upper {
                        out.extend(rest.to_lowercase());
                    }
                }
            }
        }
        out.push_str(chars.as_str());
        out
    }
}
