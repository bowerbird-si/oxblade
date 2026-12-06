use crate::{error::Result, library::CallLimits};
use laravel_rust_format_core::{php, str as laravel};

use super::arguments::{formatted, slice_bytes};
use crate::value::Value;

pub(super) fn words<'a>(
    text: &str,
    count: usize,
    end: &str,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    if count == 0 || u16::try_from(count).is_err() {
        return slice_bytes(text, limits);
    }
    let mut previous_is_space = true;
    let mut words = 0;
    let mut retained = 0;
    for (index, ch) in text.char_indices() {
        limits.charge_work(ch.len_utf8())?;
        // Str::words uses PCRE whitespace, including Mongolian vowel separator.
        let is_space = ch.is_whitespace() || ch == '\u{180e}';
        if previous_is_space && !is_space {
            if words == count {
                limits.charge_work(retained + end.len())?;
                return formatted([&text[..retained], end].concat());
            }
            words += 1;
        }
        if !php_trim(ch) {
            retained = index + ch.len_utf8();
        }
        previous_is_space = is_space;
    }
    slice_bytes(text, limits)
}

pub(super) fn limit<'a>(
    text: &str,
    width: usize,
    end: &str,
    preserve_words: bool,
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let mut remaining = width;
    let mut retained = 0;
    for (index, ch) in text.char_indices() {
        limits.charge_work(ch.len_utf8())?;
        let columns = if ch.is_ascii() {
            1
        } else {
            php::mb_strwidth(ch.encode_utf8(&mut [0; 4]))
        };
        let Some(next) = remaining.checked_sub(columns) else {
            if !preserve_words {
                limits.charge_work(retained + end.len())?;
                return formatted([&text[..retained], end].concat());
            }
            // Only keep a short probe when downstream strip_tags, line
            // handling and trailing trim can't change the deciding prefix.
            let input = preserved_probe(text, width, limits)?;
            limits.charge_work(input.len())?;
            let mut output = laravel::Limit::new(width)
                .end("")
                .preserve_words()
                .apply(input);
            limits.charge_work(end.len())?;
            output.push_str(end);
            return formatted(output);
        };
        remaining = next;
        if !php_trim(ch) {
            retained = index + ch.len_utf8();
        }
    }
    slice_bytes(text, limits)
}

fn preserved_probe<'s>(text: &'s str, width: usize, limits: CallLimits<'_>) -> Result<&'s str> {
    let mut scalars = 0;
    for (index, ch) in text.char_indices() {
        limits.charge_work(ch.len_utf8())?;
        if matches!(ch, '<' | '\r' | '\n' | '\0') {
            // The upstream normalization really does read the whole input.
            return Ok(text);
        }
        if php_trim(ch) && scalars == 0 {
            continue;
        }
        if scalars >= width && !php_trim(ch) {
            return Ok(&text[..index + ch.len_utf8()]);
        }
        scalars += 1;
    }
    Ok(text)
}

fn php_trim(ch: char) -> bool {
    matches!(ch, '\0' | '\t' | '\n' | '\x0b' | '\r' | ' ')
}

/// Checks strict base64 for an early rejection before handing a complete
/// subject to the upstream decoder. Its reservation is sized to the input.
pub(super) fn base64_input(text: &str, strict: bool, limits: CallLimits<'_>) -> Result<bool> {
    if strict {
        let mut digits = 0_usize;
        let mut padding = 0;
        for byte in text.bytes() {
            limits.charge_work(1)?;
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' if padding == 0 => {
                    digits += 1
                }
                b'=' if padding < 2 => padding += 1,
                b' ' | b'\t' | b'\r' | b'\n' => {}
                _ => return Ok(false),
            }
        }
        if digits % 4 == 1 || (padding != 0 && !(digits + padding).is_multiple_of(4)) {
            return Ok(false);
        }
    }
    limits.charge_work(text.len())?;
    Ok(true)
}
