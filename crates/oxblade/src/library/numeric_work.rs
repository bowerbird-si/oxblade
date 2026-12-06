use crate::{error::Result, library::CallLimits};

use laravel_rust_format_core::PhpNumber;

// Meter the lexical boundary before handing conversion and PHP overflow rules
// to the formatter. Prefix casts do not inspect the unparsed suffix.
pub(crate) fn charge(text: &str, full: bool, limits: CallLimits<'_>) -> Result<()> {
    if limits.work.is_none() {
        return Ok(());
    }

    fn whitespace(byte: u8) -> bool {
        matches!(byte, b' ' | b'\t'..=b'\r')
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(&byte) = bytes.get(start) {
        limits.charge_work(1)?;
        if !whitespace(byte) {
            break;
        }
        start += 1;
    }
    let mut end = bytes.len();
    if full {
        while end > start {
            limits.charge_work(1)?;
            if !whitespace(bytes[end - 1]) {
                break;
            }
            end -= 1;
        }
    }
    let mut bytes = &bytes[start..end];
    let peek = |bytes: &[u8]| -> Result<Option<u8>> {
        if let Some(&byte) = bytes.first() {
            limits.charge_work(1)?;
            Ok(Some(byte))
        } else {
            Ok(None)
        }
    };
    let digits = |bytes: &mut &[u8]| -> Result<usize> {
        let start = bytes.len();
        while peek(bytes)?.is_some_and(|byte| byte.is_ascii_digit()) {
            *bytes = &bytes[1..];
        }
        Ok(start - bytes.len())
    };
    let signature = bytes.len();
    if matches!(peek(bytes)?, Some(b'+' | b'-')) {
        bytes = &bytes[1..];
    }
    let integer = digits(&mut bytes)?;
    let fractional = if peek(bytes)? == Some(b'.') {
        bytes = &bytes[1..];
        digits(&mut bytes)?
    } else {
        0
    };
    if integer == 0 && fractional == 0 {
        return Ok(());
    }
    let mut consumed = signature - bytes.len();
    if matches!(peek(bytes)?, Some(b'e' | b'E')) {
        bytes = &bytes[1..];
        if matches!(peek(bytes)?, Some(b'+' | b'-')) {
            bytes = &bytes[1..];
        }
        if digits(&mut bytes)? != 0 {
            consumed = signature - bytes.len();
        }
    }
    if !full || consumed == signature {
        // A valid token is walked again by numeric conversion.
        limits.charge_work(consumed)?;
    }
    Ok(())
}

pub(crate) fn number(text: &str, limits: CallLimits<'_>) -> Result<Option<PhpNumber>> {
    charge(text, true, limits)?;
    Ok(PhpNumber::from_numeric_str(text))
}
