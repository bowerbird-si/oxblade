//! Pure-Rust PHP/Laravel compatibility primitives shared by core engine paths.
//!
//! When the `format` feature is enabled, these re-export the upstream implementations from
//! `laravel-rust-format-core`. When `format` is disabled, dependency-free pure-Rust equivalents
//! keep translations, numeric ranges, attribute checks, `nl2br`, and JSON/echo normalization
//! working without pulling in `laravel-rust-format-core`, `jiff`, or `comrak`.

#[cfg(feature = "format")]
pub(crate) use laravel_rust_format_core::{PhpNumber, php, str};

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

    /// Titlecases the first Unicode scalar, matching PHP 8.4 / Unicode 16 `Str::ucfirst`.
    pub(crate) fn ucfirst(value: &str) -> String {
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let mut out = String::with_capacity(value.len());
        match first {
            '\u{df}' => out.push_str("Ss"),
            '\u{1c4}' | '\u{1c5}' | '\u{1c6}' => out.push('\u{1c5}'),
            '\u{1c7}' | '\u{1c8}' | '\u{1c9}' => out.push('\u{1c8}'),
            '\u{1ca}' | '\u{1cb}' | '\u{1cc}' => out.push('\u{1cb}'),
            '\u{1f1}' | '\u{1f2}' | '\u{1f3}' => out.push('\u{1f2}'),
            '\u{587}' => out.push_str("\u{535}\u{582}"),
            '\u{10d0}'..='\u{10fa}' | '\u{10fd}'..='\u{10ff}' => out.push(first),
            '\u{1f80}'..='\u{1f87}' | '\u{1f90}'..='\u{1f97}' | '\u{1fa0}'..='\u{1fa7}' => {
                if let Some(title) = char::from_u32(u32::from(first) + 8) {
                    out.push(title);
                }
            }
            '\u{1f88}'..='\u{1f8f}' | '\u{1f98}'..='\u{1f9f}' | '\u{1fa8}'..='\u{1faf}' => {
                out.push(first);
            }
            '\u{1fb2}' => out.push_str("\u{1fba}\u{345}"),
            '\u{1fb3}' | '\u{1fbc}' => out.push('\u{1fbc}'),
            '\u{1fb4}' => out.push_str("\u{386}\u{345}"),
            '\u{1fb7}' => out.push_str("\u{391}\u{342}\u{345}"),
            '\u{1fc2}' => out.push_str("\u{1fca}\u{345}"),
            '\u{1fc3}' | '\u{1fcc}' => out.push('\u{1fcc}'),
            '\u{1fc4}' => out.push_str("\u{389}\u{345}"),
            '\u{1fc7}' => out.push_str("\u{397}\u{342}\u{345}"),
            '\u{1ff2}' => out.push_str("\u{1ffa}\u{345}"),
            '\u{1ff3}' | '\u{1ffc}' => out.push('\u{1ffc}'),
            '\u{1ff4}' => out.push_str("\u{38f}\u{345}"),
            '\u{1ff7}' => out.push_str("\u{3a9}\u{342}\u{345}"),
            '\u{fb00}' => out.push_str("Ff"),
            '\u{fb01}' => out.push_str("Fi"),
            '\u{fb02}' => out.push_str("Fl"),
            '\u{fb03}' => out.push_str("Ffi"),
            '\u{fb04}' => out.push_str("Ffl"),
            '\u{fb05}' | '\u{fb06}' => out.push_str("St"),
            '\u{fb13}' => out.push_str("\u{544}\u{576}"),
            '\u{fb14}' => out.push_str("\u{544}\u{565}"),
            '\u{fb15}' => out.push_str("\u{544}\u{56b}"),
            '\u{fb16}' => out.push_str("\u{54e}\u{576}"),
            '\u{fb17}' => out.push_str("\u{544}\u{56d}"),
            _ => out.extend(first.to_uppercase()),
        }
        out.push_str(chars.as_str());
        out
    }
}
