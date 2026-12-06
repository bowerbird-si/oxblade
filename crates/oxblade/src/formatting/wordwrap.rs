use crate::{
    error::Result,
    library::{CallLimits, text_work},
};

/// Meter the wrapping decisions before the upstream helper allocates its output.
/// PHP uses byte columns. Laravel uses the same break rules on its ASCII path
/// and a one-byte-per-character skeleton for other inputs.
pub(super) fn charge(
    text: &str,
    width: i64,
    separator: &str,
    cut: bool,
    laravel: bool,
    limits: CallLimits<'_>,
) -> Result<()> {
    if text.is_empty() || separator.is_empty() || (cut && width == 0) || limits.work.is_none() {
        return Ok(());
    }

    limits.charge_work(text.len())?;
    if !laravel || text.bytes().all(portable_ascii) {
        return scan(
            text.as_bytes(),
            width,
            separator.as_bytes(),
            cut,
            None,
            limits,
        );
    }

    // The upstream helper wraps with a NUL token longer than the longest
    // original NUL run, then replaces those tokens with the actual separator.
    let mut skeleton = Vec::new();
    skeleton
        .try_reserve_exact(text.len())
        .map_err(|_| super::render_error("wordwrap(): output too large"))?;
    let mut run = 0;
    let mut longest = 0;
    for ch in text.chars() {
        let byte = if ch.is_ascii() { ch as u8 } else { b'\x1a' };
        skeleton.push(byte);
        if byte == 0 {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    scan(
        &skeleton,
        width,
        separator.as_bytes(),
        cut,
        Some(longest + 1),
        limits,
    )
}

fn scan(
    text: &[u8],
    width: i64,
    separator: &[u8],
    cut: bool,
    marker: Option<usize>,
    limits: CallLimits<'_>,
) -> Result<()> {
    let break_len = marker.unwrap_or(separator.len());
    let (mut start, mut last_space, mut cursor) = (0, 0, 0);
    let mut nuls = 0;
    let mut kept = |bytes: &[u8]| -> Result<()> {
        if let Some(marker) = marker.filter(|&len| len > 1) {
            for &byte in bytes {
                if byte == 0 {
                    nuls += 1;
                    if nuls == marker {
                        limits.charge_work(separator.len())?;
                        nuls = 0;
                    }
                } else {
                    nuls = 0;
                }
            }
        }
        Ok(())
    };

    while let Some(&byte) = text.get(cursor) {
        if text.len() - cursor >= break_len {
            let existing = if marker.is_some() {
                // In the skeleton path the upstream starts-with check uses
                // C-string comparison, ending at the first matching NUL.
                byte == 0
            } else {
                text_work::compare(&text[cursor..cursor + break_len], separator, limits)?.is_eq()
            };
            if existing {
                cursor += break_len;
                kept(&text[start..cursor])?;
                start = cursor;
                last_space = start;
                continue;
            }
        }

        let at_width = (cursor - start) as i64 >= width;
        let wrap = if byte == b' ' {
            last_space = cursor;
            at_width.then_some((cursor, cursor + 1))
        } else if at_width && last_space > start {
            Some((last_space, last_space + 1))
        } else if at_width && cut {
            Some((cursor, cursor))
        } else {
            None
        };
        if let Some((end, next)) = wrap {
            kept(&text[start..end])?;
            limits.charge_work(separator.len())?;
            if let Some(marker) = marker {
                limits.charge_work(marker)?;
            }
            start = next;
        }
        cursor += 1;
    }
    kept(&text[start..])
}

fn portable_ascii(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\r' | 0x10 | 0x13 | b' '..=b'~')
}
