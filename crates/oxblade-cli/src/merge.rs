//! Line-based three-way merge. Changes to adjacent base lines can merge independently.

use std::{fmt::Write, ops::Range};

use similar::{Algorithm, DiffTag, capture_diff_slices};

pub(crate) struct Labels {
    pub(crate) start: String,
    pub(crate) base: String,
    pub(crate) incoming: String,
}

struct Edit<'a> {
    base: Range<usize>,
    replacement: &'a [&'a str],
}

impl Edit<'_> {
    fn before(&self, other: &Self) -> bool {
        self.base.end <= other.base.start
            && !(self.base.is_empty()
                && other.base.is_empty()
                && self.base.start == other.base.start)
    }
}

fn edits<'a>(base: &[&str], changed: &'a [&str]) -> Vec<Edit<'a>> {
    capture_diff_slices(Algorithm::Myers, base, changed)
        .into_iter()
        .filter_map(|op| {
            let (tag, old, new) = op.as_tag_tuple();
            (tag != DiffTag::Equal).then_some(Edit {
                base: old,
                replacement: &changed[new],
            })
        })
        .collect()
}

fn materialize(base: &[&str], range: Range<usize>, edits: &[Edit<'_>]) -> String {
    let mut rendered = String::new();
    let mut cursor = range.start;
    for edit in edits {
        rendered.extend(base[cursor..edit.base.start].iter().copied());
        rendered.extend(edit.replacement.iter().copied());
        cursor = edit.base.end;
    }
    rendered.extend(base[cursor..range.end].iter().copied());
    rendered
}

pub(crate) fn merge(
    local: Option<&str>,
    base: Option<&str>,
    incoming: Option<&str>,
    labels: &Labels,
) -> (Option<String>, bool) {
    if has_conflicts(local) {
        return (local.map(str::to_owned), true);
    }
    if local == base {
        return (incoming.map(str::to_owned), false);
    }
    if incoming == base || incoming == local {
        return (local.map(str::to_owned), false);
    }
    // A file missing on one side represents a deletion, even when its base
    // was empty. Concurrent delete/modify and add/add need a file-level hunk.
    if local.is_none() || incoming.is_none() || base.is_none() {
        let mut merged = String::new();
        conflict(
            &mut merged,
            local.unwrap_or_default(),
            base.unwrap_or_default(),
            incoming.unwrap_or_default(),
            labels,
        );
        return (Some(merged), true);
    }
    let base = lines(base);
    let local = lines(local);
    let incoming = lines(incoming);
    let left = edits(&base, &local);
    let right = edits(&base, &incoming);
    let (mut l, mut r, mut cursor) = (0, 0, 0);
    let mut merged = String::new();
    let mut conflicted = false;

    while l < left.len() || r < right.len() {
        let edit = match (left.get(l), right.get(r)) {
            (Some(a), Some(b)) if a.before(b) => {
                l += 1;
                a
            }
            (Some(a), Some(b)) if b.before(a) => {
                r += 1;
                b
            }
            (Some(a), None) => {
                l += 1;
                a
            }
            (None, Some(b)) => {
                r += 1;
                b
            }
            (Some(a), Some(b)) => {
                let start = a.base.start.min(b.base.start);
                let mut end = a.base.end.max(b.base.end);
                let (first_l, first_r) = (l, r);
                l += 1;
                r += 1;
                // Include changes whose ranges overlap a change on the opposite
                // side of this hunk, including transitive overlaps.
                loop {
                    if let Some(edit) = left.get(l).filter(|edit| edit.base.start < end) {
                        l += 1;
                        end = end.max(edit.base.end);
                    } else if let Some(edit) = right.get(r).filter(|edit| edit.base.start < end) {
                        r += 1;
                        end = end.max(edit.base.end);
                    } else {
                        break;
                    }
                }
                merged.extend(base[cursor..start].iter().copied());
                let original = base[start..end].concat();
                let ours = materialize(&base, start..end, &left[first_l..l]);
                let theirs = materialize(&base, start..end, &right[first_r..r]);
                if ours == theirs || theirs == original {
                    merged.push_str(&ours);
                } else if ours == original {
                    merged.push_str(&theirs);
                } else {
                    conflicted = true;
                    conflict(&mut merged, &ours, &original, &theirs, labels);
                }
                cursor = end;
                continue;
            }
            (None, None) => break,
        };
        merged.extend(base[cursor..edit.base.start].iter().copied());
        merged.extend(edit.replacement.iter().copied());
        cursor = edit.base.end;
    }
    merged.extend(base[cursor..].iter().copied());
    (Some(merged), conflicted)
}

pub(crate) fn has_conflicts(text: Option<&str>) -> bool {
    text.is_some_and(|text| {
        text.lines()
            .any(|line| line.starts_with("<<<<<<< oxblade ("))
    })
}

fn lines(text: Option<&str>) -> Vec<&str> {
    text.unwrap_or_default().split_inclusive('\n').collect()
}

fn conflict(out: &mut String, local: &str, base: &str, incoming: &str, labels: &Labels) {
    fn newline(out: &mut String) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    }

    newline(out);
    let _ = writeln!(out, "{}", labels.start);
    out.push_str(local);
    newline(out);
    let _ = writeln!(out, "||||||| {}", labels.base);
    out.push_str(base);
    newline(out);
    out.push_str("=======\n");
    out.push_str(incoming);
    newline(out);
    let _ = writeln!(out, ">>>>>>> {}", labels.incoming);
}
