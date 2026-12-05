use crate::{error::Result, library::CallLimits};

/// Returns the byte position of a character boundary. A negative index counts
/// from the end. Charge each scalar walked, rather than counting every scalar
/// before taking a short slice.
pub(super) fn boundary(text: &str, index: i64, limits: CallLimits<'_>) -> Result<Option<usize>> {
    let count = usize::try_from(index.unsigned_abs()).unwrap_or(usize::MAX);
    if index < 0 {
        let mut offset = text.len();
        let mut chars = text.chars().rev();
        for _ in 0..count {
            let Some(ch) = chars.next() else {
                return Ok(None);
            };
            limits.charge_work(ch.len_utf8())?;
            offset -= ch.len_utf8();
        }
        Ok(Some(offset))
    } else {
        let mut offset = 0;
        let mut chars = text.chars();
        for _ in 0..count {
            let Some(ch) = chars.next() else {
                return Ok(None);
            };
            limits.charge_work(ch.len_utf8())?;
            offset += ch.len_utf8();
        }
        Ok(Some(offset))
    }
}

pub(super) fn substring<'s>(
    text: &'s str,
    start: i64,
    count: Option<i64>,
    limits: CallLimits<'_>,
) -> Result<&'s str> {
    let start = boundary(text, start, limits)?.unwrap_or(if start < 0 { 0 } else { text.len() });
    let end = match count {
        Some(n) if n < 0 => boundary(text, n, limits)?.unwrap_or(0).max(start),
        Some(n) => start + boundary(&text[start..], n, limits)?.unwrap_or(text.len() - start),
        None => text.len(),
    };
    Ok(&text[start..end])
}

pub(super) fn trim_width(
    text: &str,
    start: i64,
    width: i64,
    marker: &str,
    limits: CallLimits<'_>,
) -> Result<String> {
    use laravel_rust_format_core::php;

    let start = boundary(text, start, limits)?.ok_or_else(|| {
        super::render_error("mb_strimwidth(): Argument #2 ($start) is out of range")
    })?;
    let tail = &text[start..];
    // Every Unicode scalar has width >= 1 in this formatter. A prefix with
    // width + 1 scalars is therefore enough to prove truncation. For a negative
    // width the formatter actually needs to measure the entire tail.
    let probe = if width >= 0 {
        let end = boundary(tail, width.saturating_add(1), limits)?.unwrap_or(tail.len());
        &tail[..end]
    } else {
        tail
    };
    // Upstream counts characters, measures display width and may walk a prefix
    // once more. Keep conversion and marker semantics in the upstream helper.
    limits.charge_work(probe.len().saturating_mul(3).saturating_add(marker.len()))?;
    super::upstream(php::mb_strimwidth(probe, 0, width, marker))
}

pub(super) fn utf8(encoding: &str, limits: CallLimits<'_>) -> Result<bool> {
    limits.charge_work(encoding.len())?;
    let name = encoding.split('\0').next().unwrap_or_default();
    Ok(name.eq_ignore_ascii_case("utf-8") || name.eq_ignore_ascii_case("utf8"))
}

pub(super) fn utf16(encoding: &str) -> bool {
    let name = encoding.split('\0').next().unwrap_or_default();
    ["utf-16", "utf16", "utf-16be", "utf-16le"]
        .iter()
        .any(|label| name.eq_ignore_ascii_case(label))
}

pub(super) fn encoded_substring<'s>(
    text: &'s str,
    start: i64,
    count: Option<i64>,
    encoding: &str,
    limits: CallLimits<'_>,
) -> Result<std::borrow::Cow<'s, [u8]>> {
    use laravel_rust_format_core::str::substr_encoded;
    if utf16(encoding) {
        // UTF-16 decodes the whole subject before indexing. Single-byte and
        // fixed-width encodings compute their byte ranges arithmetically.
        limits.charge_work(text.len())?;
    }
    super::upstream(substr_encoded(text, start, count, encoding))
}
