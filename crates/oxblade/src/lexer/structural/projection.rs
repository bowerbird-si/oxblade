//! Laravel Blade 13.39.0 (MIT): prepare compiler text before running precompilers.
//! These passes operate on bytes, not on the lexer’s executable occurrences.

use std::{borrow::Cow, io::Write as _, ops::Range};

use super::super::{closing_code, find_ascii, skip_horizontal, take_while, word};

mod components;
pub(crate) use components::{camel as component_parameter, class_identity, marker_anonymous_view};

use crate::loader::MarkerComponents;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GeneratedTag {
    ComponentOpen,
    ComponentEnd,
    SlotOpen,
    SlotEnd,
}

#[derive(Clone)]
struct Splice {
    input: Range<usize>,
    output: Range<usize>,
    generated: Option<(usize, GeneratedTag)>,
    verbatim: Option<Vec<u8>>,
}

#[derive(Clone, Default)]
struct Pass(Vec<Splice>);

impl Pass {
    fn offset(&self, at: usize) -> usize {
        let i = self.0.partition_point(|edit| edit.input.start <= at);
        match i.checked_sub(1).map(|i| &self.0[i]) {
            Some(edit) if at < edit.input.end => edit.output.start,
            Some(edit) => edit.output.end + at - edit.input.end,
            None => at,
        }
    }

    fn original_byte(&self, at: usize) -> Option<usize> {
        let i = self.0.partition_point(|edit| edit.output.start <= at);
        match i.checked_sub(1).map(|i| &self.0[i]) {
            Some(edit) if at < edit.output.end => None,
            Some(edit) => Some(edit.input.end + at - edit.output.end),
            None => Some(at),
        }
    }
}

#[derive(Default)]
struct Splices {
    text: Vec<u8>,
    pass: Pass,
    copied: usize,
}

impl Splices {
    fn replace(&mut self, source: &[u8], range: Range<usize>, write: impl FnOnce(&mut Vec<u8>)) {
        self.text
            .extend_from_slice(&source[self.copied..range.start]);
        let start = self.text.len();
        write(&mut self.text);
        self.pass.0.push(Splice {
            input: range.clone(),
            output: start..self.text.len(),
            generated: None,
            verbatim: None,
        });
        self.copied = range.end;
    }

    fn tag(
        &mut self,
        source: &[u8],
        range: Range<usize>,
        relative: usize,
        kind: GeneratedTag,
        write: impl FnOnce(&mut Vec<u8>),
    ) {
        self.replace(source, range, write);
        if let Some(edit) = self.pass.0.last_mut() {
            edit.generated = Some((edit.output.start + relative, kind));
        }
    }
}

pub(super) struct Projection<'a> {
    pub(super) text: Cow<'a, [u8]>,
    ledger: Vec<Pass>,
}

impl<'a> Projection<'a> {
    #[cfg(test)]
    pub(super) fn new(
        source: &'a [u8],
        rust_code: bool,
        component_tags: bool,
        targets: Option<&MarkerComponents>,
    ) -> Self {
        Self::new_with_config(source, rust_code, component_tags, targets, None)
    }

    pub(super) fn new_with_config(
        source: &'a [u8],
        rust_code: bool,
        component_tags: bool,
        targets: Option<&MarkerComponents>,
        preserved_slot_ends: Option<&std::collections::HashSet<usize>>,
    ) -> Self {
        let mut projection = Self::prepare(source, rust_code);
        if component_tags {
            components::lower(&mut projection, targets, preserved_slot_ends, &mut |_| None);
        }
        projection
    }

    fn prepare(source: &'a [u8], rust_code: bool) -> Self {
        let mut projection = Self {
            text: Cow::Borrowed(source),
            ledger: Vec::new(),
        };
        let mut raw = 0;
        projection.blocks(b"@verbatim", b"@endverbatim", &mut raw);
        projection.blocks(b"@php", b"@endphp", &mut raw);
        if rust_code {
            projection.code_blocks(&mut raw);
        }
        projection.comments();
        projection
    }

    pub(super) fn resolve_components(
        source: &'a str,
        rust_code: bool,
        targets: &MarkerComponents,
        mut resolve: impl FnMut(&str) -> Option<String>,
    ) -> MarkerComponents {
        // Both Blade's comment removal and the slot pass affect which tags
        // are recognized. Reuse those passes rather than collecting AST tags.
        let mut views = std::collections::BTreeMap::new();
        let mut projection = Self::prepare(source.as_bytes(), rust_code);
        components::lower(&mut projection, Some(targets), None, &mut |name| {
            if let Some(view) = views.get(name) {
                return Option::<String>::clone(view);
            }
            let view = resolve(name);
            views.insert(name.to_owned(), view.clone());
            view
        });
        views
            .into_iter()
            .filter_map(|(name, view)| Some((name, crate::loader::MarkerComponent::View(view?))))
            .collect()
    }

    fn apply(&mut self, mut edits: Splices) {
        if !edits.pass.0.is_empty() {
            edits.text.extend_from_slice(&self.text[edits.copied..]);
            self.ledger.push(edits.pass);
            self.text = Cow::Owned(edits.text);
        }
    }

    fn blocks(&mut self, open: &[u8], close: &[u8], raw: &mut usize) {
        let mut edits = Splices::default();
        let mut cursor = 0;
        while let Some(start) = find_ascii(&self.text, cursor, open, false) {
            cursor = start + open.len();
            if self.text.get(start.wrapping_sub(1)) == Some(&b'@') {
                continue;
            }
            // Blade uses non-greedy, case-sensitive byte regexes with no word
            // boundary. A closer in a quoted string still terminates a block.
            let body = if open == b"@verbatim" {
                take_while(&self.text, cursor, php_space)
            } else {
                cursor
            };
            let Some(end) = find_ascii(&self.text, body, close, false) else {
                break;
            };
            cursor = end + close.len();
            if body > start + open.len() {
                edits.replace(&self.text, start..start + open.len(), |_| {});
                edits.replace(&self.text, body..cursor, |out| placeholder(out, raw));
            } else {
                edits.replace(&self.text, start..cursor, |out| placeholder(out, raw));
            }
            if open == b"@verbatim"
                && let Some(edit) = edits.pass.0.last_mut()
            {
                edit.verbatim = Some(self.text[body..end].to_vec());
            }
        }
        self.apply(edits);
    }

    pub(super) fn verbatim_at(&self, mut at: usize) -> Option<(&[u8], usize)> {
        let projected = at;
        for pass in self.ledger.iter().rev() {
            let i = pass.0.partition_point(|edit| edit.output.start <= at);
            if let Some(edit) = i.checked_sub(1).map(|i| &pass.0[i])
                && at == edit.output.start
                && let Some(literal) = &edit.verbatim
            {
                return Some((literal, projected + edit.output.len()));
            }
            at = pass.original_byte(at)?;
        }
        None
    }

    // @code is an Oxblade extension, not a Blade spelling. Keep Rust code
    // opaque like its PHP block counterpart, without consulting lexer tokens.
    fn code_blocks(&mut self, raw: &mut usize) {
        let mut edits = Splices::default();
        let mut cursor = 0;
        while let Some(start) = find_ascii(&self.text, cursor, b"@code", true) {
            cursor = start + 5;
            if self.text.get(start.wrapping_sub(1)) == Some(&b'@')
                || self
                    .text
                    .get(cursor)
                    .is_some_and(|&byte| word(byte) || byte == b':')
                || self.text.get(skip_horizontal(&self.text, cursor)) == Some(&b'(')
            {
                continue;
            }
            let Some(end) = closing_code(&self.text, cursor, b"@endcode") else {
                break;
            };
            cursor = end + 8;
            edits.replace(&self.text, start..cursor, |out| placeholder(out, raw));
        }
        self.apply(edits);
    }

    fn comments(&mut self) {
        let mut edits = Splices::default();
        let mut cursor = 0;
        while let Some(start) = find_ascii(&self.text, cursor, b"{{--", false)
            && let Some(close) = find_ascii(&self.text, start + 4, b"--}}", false)
        {
            cursor = close + 4;
            edits.replace(&self.text, start..cursor, |_| {});
        }
        self.apply(edits);
    }

    pub(super) fn after_loop_hooks<'b>(
        &'b self,
        edits: &super::precompiler::EditList,
    ) -> Projection<'b> {
        let mut projected = Projection {
            text: Cow::Borrowed(self.text.as_ref()),
            ledger: self.ledger.clone(),
        };
        let mut splices = Splices::default();
        for edit in edits.sites() {
            splices.replace(&self.text, edit.source.clone(), |out| {
                out.extend_from_slice(&edit.bytes)
            });
        }
        projected.apply(splices);
        projected
    }

    pub(super) fn offset(&self, authored: usize) -> usize {
        self.ledger
            .iter()
            .fold(authored, |at, pass| pass.offset(at))
    }

    // A replacement isn't an authored byte. Only explicitly generated
    // directive heads may borrow the execution anchor of the replaced tag.
    pub(super) fn generated_tag(&self, mut at: usize) -> Option<(usize, GeneratedTag)> {
        let mut passes = self.ledger.iter().rev();
        while let Some(pass) = passes.next() {
            let i = pass.0.partition_point(|edit| edit.output.start <= at);
            if let Some(edit) = i.checked_sub(1).map(|i| &pass.0[i])
                && at < edit.output.end
            {
                let (head, kind) = edit.generated?;
                if at != head {
                    return None;
                }
                let start = passes.try_fold(edit.input.start, |at, pass| pass.original_byte(at))?;
                return Some((start, kind));
            }
            at = pass.original_byte(at)?;
        }
        None
    }

    pub(super) fn original_byte(&self, projected: usize) -> Option<usize> {
        self.ledger
            .iter()
            .rev()
            .try_fold(projected, |at, pass| pass.original_byte(at))
    }
}

pub(super) fn php_space(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == 11
}

fn placeholder(out: &mut Vec<u8>, raw: &mut usize) {
    let _ = write!(out, "@__raw_block_{raw}__@");
    *raw += 1;
}

#[test]
fn raw_projection_preserves_whitespace_origins_and_removes_comments() {
    let source = b"x{{-- first --}}{{-- second --}}@verbatim \t\r\n z @endverbatimy";
    let p = Projection::new(source, false, true, None);
    assert_eq!(p.text.as_ref(), b"x \t\r\n @__raw_block_0__@y");
    assert_eq!(p.offset(1), 1);
    assert_eq!(p.offset(source.len() - 1), p.text.len() - 1);
    assert_eq!(p.original_byte(0), Some(0));
    assert_eq!(p.original_byte(1), find_ascii(source, 0, b" \t\r\n", false));
    assert_eq!(p.original_byte(6), None);
    assert_eq!(p.original_byte(p.text.len() - 1), Some(source.len() - 1));
}
