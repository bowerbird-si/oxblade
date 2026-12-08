use std::cmp::Ordering;

use crate::error::Result;

use super::CallLimits;

pub(crate) fn compare(a: &[u8], b: &[u8], limits: CallLimits<'_>) -> Result<Ordering> {
    if !limits.has_work_limit() {
        if std::ptr::eq(a.as_ptr(), b.as_ptr()) {
            return Ok(a.len().cmp(&b.len()));
        }
        return Ok(a.cmp(b));
    }
    let min_len = a.len().min(b.len());
    if std::ptr::eq(a.as_ptr(), b.as_ptr()) {
        limits.charge_work(min_len)?;
        return Ok(a.len().cmp(&b.len()));
    }
    // Compare in page-sized chunks at memcmp speed while keeping exact
    // byte-weighted work accounting and bounded overshoot on small budgets.
    const CHUNK: usize = 4096;
    let mut offset = 0;
    while offset < min_len {
        let step = limits.work.map_or(CHUNK, |budget| {
            budget.remaining_work().saturating_add(1).min(CHUNK)
        });
        let end = offset.saturating_add(step).min(min_len);
        let ac = &a[offset..end];
        let bc = &b[offset..end];
        if ac == bc {
            limits.charge_work(end - offset)?;
            offset = end;
        } else {
            let mismatch = ac.iter().zip(bc).position(|(x, y)| x != y).unwrap_or(0);
            limits.charge_work(mismatch + 1)?;
            return Ok(ac[mismatch].cmp(&bc[mismatch]));
        }
    }
    Ok(a.len().cmp(&b.len()))
}

pub(crate) fn affix(text: &str, pattern: &str, end: bool, limits: CallLimits<'_>) -> Result<bool> {
    let Some(offset) = text.len().checked_sub(pattern.len()) else {
        return Ok(false);
    };
    let bytes = text.as_bytes();
    let candidate = if end {
        &bytes[offset..]
    } else {
        &bytes[..pattern.len()]
    };
    Ok(compare(candidate, pattern.as_bytes(), limits)?.is_eq())
}

pub(crate) fn all_bytes(
    text: &str,
    limits: CallLimits<'_>,
    pred: impl Fn(u8) -> bool,
) -> Result<bool> {
    if !limits.has_work_limit() {
        return Ok(text.bytes().all(pred));
    }
    for byte in text.bytes() {
        limits.charge_work(1)?;
        if !pred(byte) {
            return Ok(false);
        }
    }
    Ok(true)
}

// KMP gives linear translation/search work even when every candidate shares a
// long prefix. Match offsets are byte offsets, including for ASCII-folded UTF-8.
pub(crate) struct Search<'s, 'b> {
    needle: &'s [u8],
    failure: Vec<usize>,
    fold_ascii: bool,
    backward: bool,
    limits: CallLimits<'b>,
}

impl<'s, 'b> Search<'s, 'b> {
    pub(crate) fn new(needle: &'s str, fold_ascii: bool, limits: CallLimits<'b>) -> Result<Self> {
        Self::build(needle, fold_ascii, false, limits)
    }

    fn build(
        needle: &'s str,
        fold_ascii: bool,
        backward: bool,
        limits: CallLimits<'b>,
    ) -> Result<Self> {
        limits.charge_work(needle.len())?;
        let needle = needle.as_bytes();
        let mut search = Self {
            needle,
            failure: vec![0; needle.len()],
            fold_ascii,
            backward,
            limits,
        };
        let mut matched = 0;
        for i in 1..needle.len() {
            loop {
                limits.charge_work(1)?;
                if bytes_equal(search.byte(i), search.byte(matched), fold_ascii) {
                    matched += 1;
                    break;
                }
                if matched == 0 {
                    break;
                }
                matched = search.failure[matched - 1];
            }
            search.failure[i] = matched;
        }
        Ok(search)
    }

    fn byte(&self, index: usize) -> u8 {
        self.needle[if self.backward {
            self.needle.len() - 1 - index
        } else {
            index
        }]
    }

    pub(crate) fn find(&self, text: &str) -> Result<Option<usize>> {
        if self.backward {
            Ok(self
                .walk(text.bytes().rev(), text.len())?
                .map(|from_end| text.len() - from_end - self.needle.len()))
        } else {
            self.walk(text.bytes(), text.len())
        }
    }

    #[cfg(feature = "format")]
    pub(crate) fn find_bytes(&self, bytes: &[u8]) -> Result<Option<usize>> {
        self.walk(bytes.iter().copied(), bytes.len())
    }

    fn walk(&self, bytes: impl Iterator<Item = u8>, len: usize) -> Result<Option<usize>> {
        if self.needle.is_empty() {
            return Ok(Some(0));
        }
        let mut matched = 0;
        for (index, byte) in bytes.enumerate() {
            if self.needle.len() - matched > len - index {
                return Ok(None);
            }
            loop {
                self.limits.charge_work(1)?;
                if bytes_equal(byte, self.byte(matched), self.fold_ascii) {
                    matched += 1;
                    if matched == self.needle.len() {
                        return Ok(Some(index + 1 - matched));
                    }
                    break;
                }
                if matched == 0 {
                    break;
                }
                matched = self.failure[matched - 1];
            }
        }
        Ok(None)
    }
}

fn bytes_equal(a: u8, b: u8, fold_ascii: bool) -> bool {
    if fold_ascii {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

pub(crate) fn find(text: &str, needle: &str, limits: CallLimits<'_>) -> Result<Option<usize>> {
    if needle.len() > text.len() {
        return Ok(None);
    }
    if !limits.has_work_limit() {
        return Ok(text.find(needle));
    }
    // A hit at position zero doesn't need a search table or a haystack scan.
    if affix(text, needle, false, limits)? {
        return Ok(Some(0));
    }
    Search::new(needle, false, limits)?.find(text)
}

#[cfg(feature = "format")]
pub(crate) fn rfind(text: &str, needle: &str, limits: CallLimits<'_>) -> Result<Option<usize>> {
    if needle.len() > text.len() {
        return Ok(None);
    }
    if !limits.has_work_limit() {
        return Ok(text.rfind(needle));
    }
    if affix(text, needle, true, limits)? {
        return Ok(Some(text.len() - needle.len()));
    }
    Search::build(needle, false, true, limits)?.find(text)
}

// Visit split fields in order. A positive limit does not search the final tail.
pub(crate) fn split<'s>(
    mut text: &'s str,
    separator: &str,
    mut limit: usize,
    limits: CallLimits<'_>,
    mut visit: impl FnMut(&'s str) -> Result<()>,
) -> Result<()> {
    debug_assert!(!separator.is_empty() && limit != 0);
    if limit == 1 || separator.len() > text.len() {
        return visit(text);
    }
    let matcher = Search::new(separator, false, limits)?;
    while limit > 1 {
        let Some(index) = matcher.find(text)? else {
            break;
        };
        visit(&text[..index])?;
        text = &text[index + separator.len()..];
        limit -= 1;
    }
    visit(text)
}

// The evaluator checks the legacy value ceiling for growing replacements.
// Charge the actual scan and each fragment of the replacement separately.
pub(crate) fn replace(text: &str, from: &str, to: &str, limits: CallLimits<'_>) -> Result<String> {
    if !limits.has_work_limit() {
        return Ok(text.replace(from, to));
    }
    let mut output = String::new();
    if from.is_empty() {
        limits.charge_work(to.len())?;
        output.push_str(to);
        for (index, ch) in text.char_indices() {
            let bytes = ch.len_utf8();
            limits.charge_work(bytes.saturating_mul(2).saturating_add(to.len()))?;
            output.push_str(&text[index..index + bytes]);
            output.push_str(to);
        }
    } else {
        let mut first = true;
        split(text, from, usize::MAX, limits, |part| {
            if !first {
                limits.charge_work(to.len())?;
                output.push_str(to);
            }
            first = false;
            limits.charge_work(part.len())?;
            output.push_str(part);
            Ok(())
        })?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::compare;
    use crate::{
        engine::{Limits, RenderBudget},
        error::{ErrorKind, LimitKind},
        library::CallLimits,
    };
    use std::cmp::Ordering;

    #[test]
    fn compare_bounds_chunk_size_to_remaining_work_budget() {
        let mib = 1 << 20;
        let a = vec![b'a'; mib];
        let mut b = vec![b'a'; mib];
        b[4096] = b'b';

        for remaining in [0usize, 10] {
            let budget = RenderBudget::new(Limits::default()).with_work_limit(remaining);
            let limits = CallLimits {
                work: Some(&budget),
                ..CallLimits::default()
            };
            let err = compare(&a, &b, limits).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Limit, "remaining={remaining}");
            assert_eq!(
                err.limit_kind(),
                Some(LimitKind::Work),
                "remaining={remaining}"
            );
            assert_eq!(budget.remaining_work(), remaining, "remaining={remaining}");
        }

        // Mismatch within the small remaining budget succeeds with exact byte accounting.
        let mut early = a.clone();
        early[5] = b'b';
        let budget = RenderBudget::new(Limits::default()).with_work_limit(10);
        let limits = CallLimits {
            work: Some(&budget),
            ..CallLimits::default()
        };
        assert_eq!(compare(&a, &early, limits).unwrap(), Ordering::Less);
        assert_eq!(budget.remaining_work(), 4);

        // Mismatch at byte 10 requires 11 work units and fails with remaining=10.
        let mut at_boundary = a.clone();
        at_boundary[10] = b'b';
        let budget = RenderBudget::new(Limits::default()).with_work_limit(10);
        let limits = CallLimits {
            work: Some(&budget),
            ..CallLimits::default()
        };
        let err = compare(&a, &at_boundary, limits).unwrap_err();
        assert_eq!(err.limit_kind(), Some(LimitKind::Work));
        assert_eq!(budget.remaining_work(), 10);
    }
}
