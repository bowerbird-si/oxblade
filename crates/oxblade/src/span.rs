//! Byte spans and source locations.

use std::{collections::HashMap, ops::Range, sync::Arc};

/// Stable index of a source registered in a source map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FileId(pub u32);

/// A half-open UTF-8 byte range in one source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// Source containing the range.
    pub file: FileId,
    /// Inclusive byte offset.
    pub start: u32,
    /// Exclusive byte offset.
    pub end: u32,
}

impl Span {
    /// Creates a byte span.
    pub const fn new(file: FileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }

    /// Returns the smallest range containing both spans in this source.
    /// If the spans belong to different sources, returns this span.
    pub fn cover(self, other: Self) -> Self {
        if self.file != other.file {
            return self;
        }
        Self::new(
            self.file,
            self.start.min(other.start),
            self.end.max(other.end),
        )
    }

    /// Retrieves the range from its source text.
    pub fn slice(self, text: &str) -> Option<&str> {
        text.get(self.start as usize..self.end as usize)
    }
}

/// A human-readable source location.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location<'a> {
    /// Source name or path.
    pub name: &'a str,
    /// One-based line number.
    pub line: usize,
    /// One-based column in Unicode scalar values.
    pub column: usize,
}

#[derive(Debug, Default)]
pub(crate) struct EchoSpans {
    pub(crate) rewritten: Vec<Range<u32>>,
    field_names: HashMap<(Span, Span), Span>,
}

impl EchoSpans {
    pub(crate) fn record_field(&mut self, field: Span, receiver: Span, name: Span) {
        // Keep a source-space key so the lookup survives cloning the compiled AST.
        // Clamping can give multiple fields the same key; keep both name extents.
        self.field_names
            .entry((field, receiver))
            .and_modify(|previous| *previous = previous.cover(name))
            .or_insert(name);
    }

    pub(crate) fn widen_field(&mut self, from: Span, to: Span, receiver: Span) {
        if let Some(name) = self.field_names.get(&(from, receiver)).copied() {
            self.record_field(to, receiver, name);
        }
    }

    pub(crate) fn shared(mut self) -> Option<Arc<Self>> {
        if self.rewritten.is_empty() {
            return None;
        }
        self.rewritten.sort_unstable_by_key(|range| range.start);
        Some(Arc::new(self))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct File {
    name: String,
    text: String,
    lines: Vec<usize>,
    generated: Vec<(Range<u32>, u32)>,
    authored_end: Option<u32>,
    echo_spans: Option<Arc<EchoSpans>>,
}

/// Sources with indexed line starts. CRLF counts as one newline.
#[derive(Debug, Default)]
pub struct SourceMap {
    files: Vec<Arc<File>>,
}

impl SourceMap {
    /// Creates an empty map.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn next_file_id(&self) -> Option<FileId> {
        u32::try_from(self.files.len()).ok().map(FileId)
    }

    /// Registers a source. Returns `None` if its bytes or identifier cannot fit in a span.
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> Option<FileId> {
        let text = text.into();
        let end = u32::try_from(text.len()).ok()?;
        let id = FileId(u32::try_from(self.files.len()).ok()?);
        let mut lines = vec![0];
        let mut bytes = text.bytes().enumerate().peekable();
        while let Some((index, byte)) = bytes.next() {
            if byte == b'\r' && bytes.peek().is_some_and(|(_, next)| *next == b'\n') {
                bytes.next();
                lines.push(index + 2);
            } else if matches!(byte, b'\r' | b'\n') {
                lines.push(index + 1);
            }
        }
        self.files.push(Arc::new(File {
            name: name.into(),
            text,
            lines,
            generated: Vec::new(),
            authored_end: Some(end),
            echo_spans: None,
        }));
        Some(id)
    }

    pub(crate) fn map_generated(&mut self, id: FileId, mapping: Vec<(Range<u32>, u32)>) {
        if let Some(file) = self.files.get_mut(id.0 as usize) {
            Arc::make_mut(file).generated = mapping;
        }
    }

    /// Records the unchanged prefix of the prepared source, if any, and sorted disjoint
    /// echo body ranges whose expressions were rewritten.
    pub(crate) fn set_edit_source(
        &mut self,
        id: FileId,
        authored_end: Option<u32>,
        echo_spans: Option<Arc<EchoSpans>>,
    ) {
        if let Some(file) = self.files.get_mut(id.0 as usize) {
            let file = Arc::make_mut(file);
            file.authored_end = authored_end;
            file.echo_spans = echo_spans;
        }
    }

    /// Returns exact authored text only. Approximate spans can locate a diagnostic but
    /// cannot safely be used as edits.
    #[cfg(feature = "check")]
    pub(crate) fn authored_text(&self, span: Span) -> Option<&str> {
        let file = self.files.get(span.file.0 as usize)?;
        if span.end > file.authored_end? {
            return None;
        }
        let Some(echo_spans) = &file.echo_spans else {
            return span.slice(&file.text);
        };
        let echoes = &echo_spans.rewritten;
        let first = echoes.partition_point(|range| range.end < span.start);
        if echoes[first..]
            .iter()
            .take_while(|range| range.start <= span.end)
            .any(|range| {
                if span.start == span.end || range.is_empty() {
                    range.start <= span.end && span.start <= range.end
                } else {
                    range.start < span.end && span.start < range.end
                }
            })
        {
            return None;
        }
        span.slice(&file.text)
    }

    #[cfg(feature = "check")]
    pub(crate) fn rewritten_field_name(&self, field: Span, receiver: Span) -> Option<Span> {
        self.files
            .get(field.file.0 as usize)?
            .echo_spans
            .as_ref()?
            .field_names
            .get(&(field, receiver))
            .copied()
    }

    pub(crate) fn file(&self, id: FileId) -> Option<&Arc<File>> {
        self.files.get(id.0 as usize)
    }

    pub(crate) fn push_file(&mut self, file: Arc<File>) {
        self.files.push(file);
    }

    /// Returns the source text associated with the identifier.
    pub fn source(&self, id: FileId) -> Option<&str> {
        Some(&self.files.get(id.0 as usize)?.text)
    }

    #[cfg(feature = "check")]
    pub(crate) fn name(&self, id: FileId) -> Option<&str> {
        Some(&self.files.get(id.0 as usize)?.name)
    }

    /// Looks up the start of a span.
    pub fn location(&self, span: Span) -> Option<Location<'_>> {
        let file = self.files.get(span.file.0 as usize)?;
        let mut offset = span.start;
        // Nested expansions always point back to an earlier offset in the same file.
        while let Some((range, origin)) = file.generated.get(
            file.generated
                .partition_point(|(range, _)| range.end <= offset),
        ) && range.contains(&offset)
            && *origin < offset
        {
            offset = *origin;
        }
        let offset = offset as usize;
        let line = file.lines.partition_point(|start| *start <= offset);
        let prefix = file.text.get(file.lines[line - 1]..offset)?;
        Some(Location {
            name: &file.name,
            line,
            column: prefix.chars().count() + 1,
        })
    }
}
