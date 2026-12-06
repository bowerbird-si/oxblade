use std::cmp::Ordering;

use crate::error::Result;

use super::CallLimits;

pub(crate) fn compare(a: &[u8], b: &[u8], limits: CallLimits<'_>) -> Result<Ordering> {
    if limits.work.is_none() {
        return Ok(a.cmp(b));
    }
    for (a, b) in a.iter().zip(b) {
        limits.charge_work(1)?;
        match a.cmp(b) {
            Ordering::Equal => {}
            other => return Ok(other),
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
    limits: CallLimits<'b>,
}

impl<'s, 'b> Search<'s, 'b> {
    pub(crate) fn new(needle: &'s str, fold_ascii: bool, limits: CallLimits<'b>) -> Result<Self> {
        limits.charge_work(needle.len())?;
        let needle = needle.as_bytes();
        let mut failure = vec![0; needle.len()];
        let mut matched = 0;
        for i in 1..needle.len() {
            loop {
                limits.charge_work(1)?;
                if bytes_equal(needle[i], needle[matched], fold_ascii) {
                    matched += 1;
                    break;
                }
                if matched == 0 {
                    break;
                }
                matched = failure[matched - 1];
            }
            failure[i] = matched;
        }
        Ok(Self {
            needle,
            failure,
            fold_ascii,
            limits,
        })
    }

    pub(crate) fn find(&self, text: &str) -> Result<Option<usize>> {
        if self.needle.is_empty() {
            return Ok(Some(0));
        }
        let mut matched = 0;
        for (index, byte) in text.bytes().enumerate() {
            if self.needle.len() - matched > text.len() - index {
                return Ok(None);
            }
            loop {
                self.limits.charge_work(1)?;
                if bytes_equal(byte, self.needle[matched], self.fold_ascii) {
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
    if limits.work.is_none() {
        return Ok(text.find(needle));
    }
    // A hit at position zero doesn't need a search table or a haystack scan.
    if affix(text, needle, false, limits)? {
        return Ok(Some(0));
    }
    Search::new(needle, false, limits)?.find(text)
}
