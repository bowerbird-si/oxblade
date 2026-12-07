use std::{fmt, rc::Rc, sync::Arc};

use crate::{
    Html,
    compile::structural::CloseTail,
    encode::JsonKind,
    engine::RenderBudget,
    error::Result,
    value::{Object, Value},
};

use super::{Buffer, php_space};

/// Trusted, markers-off HTML with private structural marker sites.
///
/// Inspect or serialize the clean HTML, or forward the exact value to a marked
/// writer. Formatting, cloning the clean HTML, and freezing do not forward sites.
///
/// ```compile_fail
/// use oxblade::extend::MarkedHtml;
/// fn print(html: MarkedHtml) -> String { html.to_string() }
/// ```
#[must_use]
pub struct MarkedHtml {
    html: Html,
    ledger: Option<Box<MarkerLedger>>,
}

impl MarkedHtml {
    /// Borrows the trusted HTML exactly as a markers-off render produced it.
    pub fn html(&self) -> &Html {
        &self.html
    }

    /// Converts to owned template data, discarding the structural sites.
    pub fn freeze(self) -> Html {
        self.html
    }

    /// Makes another forwardable carrier, preserving the original marker sites.
    ///
    /// Charges the output copy and site work before cloning. Both carriers
    /// can be spliced independently, at the usual cost of each splice.
    pub fn forward_copy(&self, budget: &RenderBudget) -> Result<Self> {
        budget.charge_work(self.copy_site_work())?;
        budget.charge_output(self.copy_bytes(true))?;
        Ok(Self {
            html: self.html.clone(),
            ledger: self.ledger.clone(),
        })
    }

    /// Inserts trusted wrapper markup at a clean UTF-8 byte boundary.
    ///
    /// Sites at the insertion offset follow the new markup. An insertion
    /// that splits a consumed line ending cancels that omission, without
    /// changing the clean bytes or invalidating an otherwise valid offset.
    /// This supports inserting transport attributes into a root tag.
    pub fn with_html_inserted(
        mut self,
        at: usize,
        insertion: &Html,
        budget: &RenderBudget,
    ) -> Result<Self> {
        let html = self.html.as_str();
        let markup = insertion.as_str();
        if !html.is_char_boundary(at) {
            return Err(crate::library::fault(
                "invalid marked HTML insertion offset",
            ));
        }
        if markup.is_empty() {
            return Ok(self);
        }
        budget.charge_output(markup.len())?;
        budget.charge_work(html.len().saturating_add(markup.len()))?;
        if let Some(ledger) = &mut self.ledger {
            ledger.insert(at, markup.len(), html.len(), budget)?;
        }
        let mut html = self.html.into_owned();
        html.insert_str(at, markup);
        self.html = Html::new(html);
        Ok(self)
    }

    pub(crate) fn has_ledger(&self) -> bool {
        self.ledger.is_some()
    }

    pub(crate) fn from_slot(
        content: &str,
        ledger: Option<&MarkerLedger>,
        budget: &RenderBudget,
        marked: bool,
    ) -> Result<Self> {
        let keep = marked && !strip_for_conformance(Some(budget));
        let ledger = keep
            .then_some(ledger)
            .flatten()
            .filter(|ledger| !ledger.is_empty());
        let site_work = ledger.map_or(0, |ledger| ledger.edits.len().saturating_mul(2));
        let bytes = ledger.map_or(content.len(), |ledger| {
            content.len().max(ledger.output_len(content.len()))
        });
        budget.charge_work(content.len().saturating_add(site_work))?;
        budget.charge_output(bytes)?;
        let ledger = ledger.map(|ledger| {
            let mut cloned = ledger.clone();
            cloned.break_boundary();
            Box::new(cloned)
        });
        Ok(Self {
            html: Html::new(content.to_owned()),
            ledger,
        })
    }

    pub(crate) fn write_to(
        self,
        text: &mut String,
        target: Option<&mut Option<Box<MarkerLedger>>>,
        budget: &RenderBudget,
    ) -> Result<()> {
        let marked = target.is_some();
        if marked {
            budget.charge_work(self.copy_site_work())?;
        }
        budget.charge_output(self.copy_bytes(marked))?;
        self.append_to(text, target);
        Ok(())
    }

    pub(crate) fn copy_site_work(&self) -> usize {
        // One scan to price the output, one traversal to rebase or clone.
        self.ledger
            .as_ref()
            .map_or(0, |ledger| ledger.edits.len().saturating_mul(2))
    }

    pub(crate) fn copy_bytes(&self, marked: bool) -> usize {
        let clean = self.html.as_str().len();
        if marked && let Some(ledger) = &self.ledger {
            return clean.max(ledger.output_len(clean));
        }
        clean
    }

    pub(crate) fn append_to(
        self,
        text: &mut String,
        target: Option<&mut Option<Box<MarkerLedger>>>,
    ) {
        let html = self.html.as_str();
        if let Some(target) = target {
            // An independently rendered value is not a continuation of its
            // predecessor's PHP source, even if its first byte happens to be LF.
            if let Some(ledger) = target {
                ledger.break_boundary();
            }
            if let Some(mut sites) = self.ledger {
                sites.arm_boundary(html.len());
                MarkerLedger::append(target, sites, text.len());
            }
        }
        text.push_str(html);
    }
}

impl serde::Serialize for MarkedHtml {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.html.serialize(serializer)
    }
}

struct MarkedHtmlInner {
    html: String,
    ledger: Box<MarkerLedger>,
}

#[derive(Clone)]
pub(crate) struct MarkedHtmlObject(Rc<MarkedHtmlInner>);

impl MarkedHtmlObject {
    pub(crate) fn clean_str(&self) -> &str {
        &self.0.html
    }
}

impl fmt::Debug for MarkedHtmlObject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Html")
            .field(&self.clean_str())
            .finish()
    }
}

impl<'a> Object<'a> for MarkedHtmlObject {
    fn type_name(&self) -> &'static str {
        "HTML"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn display(&self) -> Result<String> {
        Ok(self.0.html.clone())
    }

    fn display_text(&self) -> Option<&str> {
        Some(&self.0.html)
    }

    fn is_trusted_html(&self) -> bool {
        true
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::String(self.0.html.as_bytes())
    }
}

pub(crate) fn marked_html_value<'a>(html: MarkedHtml) -> Value<'a> {
    let text = html.html.into_owned();
    if let Some(mut ledger) = html.ledger {
        ledger.strip_parents();
        ledger.break_boundary();
        if !ledger.is_empty() {
            return Value::object(MarkedHtmlObject(Rc::new(MarkedHtmlInner {
                html: text,
                ledger,
            })));
        }
    }
    Value::Html(std::borrow::Cow::Owned(text))
}

pub(crate) fn extract_marked_html<'b>(value: &'b Value<'_>) -> Option<(&'b str, &'b MarkerLedger)> {
    let Value::Object(object) = value else {
        return None;
    };
    let marked = object.as_any()?.downcast_ref::<MarkedHtmlObject>()?;
    Some((marked.clean_str(), &marked.0.ledger))
}

/// A sealed, single-use output plan for a terminal HTML response.
///
/// The plan exposes no template-visible HTML. Only the renderer can construct
/// it, and only finalization turns its deferred sites into comments.
///
/// ```compile_fail
/// use oxblade::engine::PreparedResponse;
/// let _ = PreparedResponse { text: String::new(), ledger: None, strip: false };
/// ```
#[must_use]
pub struct PreparedResponse {
    text: String,
    ledger: Option<Box<MarkerLedger>>,
    strip: bool,
}

impl PreparedResponse {
    pub(super) fn clean(text: String) -> Self {
        Self {
            text,
            ledger: None,
            strip: false,
        }
    }

    pub(super) fn from_buffer(buffer: Buffer, strip: bool) -> Self {
        Self {
            text: buffer.text,
            ledger: buffer.markers,
            strip,
        }
    }

    pub(crate) fn into_clean_text(self) -> String {
        debug_assert!(
            self.ledger.is_none(),
            "value renders do not record response sites"
        );
        self.text
    }

    pub(crate) fn into_marked(mut self) -> MarkedHtml {
        if let Some(ledger) = &mut self.ledger {
            ledger.strip_parents();
            if ledger.is_empty() {
                self.ledger = None;
            }
        }
        MarkedHtml {
            html: Html::new(self.text),
            ledger: self.ledger,
        }
    }

    /// Discards deferred markers and returns clean text (for mail layout finalization).
    #[doc(hidden)]
    pub fn __adapter_discard_markers(self) -> String {
        self.text
    }
}

/// A finalized HTTP body, which can contain structural markers.
///
/// Send these bytes as an HTTP body. Never write them into template output.
///
/// ```compile_fail
/// use oxblade::engine::FinalizedResponse;
/// fn as_text(body: FinalizedResponse) -> String { body.to_string() }
/// ```
///
/// ```compile_fail
/// use oxblade::engine::FinalizedResponse;
/// fn as_text(body: &FinalizedResponse) -> &str { body.as_ref() }
/// ```
#[doc(hidden)]
#[must_use]
pub struct FinalizedResponse(Vec<u8>);

impl FinalizedResponse {
    /// Consumes the finalized body for HTTP transport, never for a template.
    pub fn into_response_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Writes deferred sites into the adapter's terminal HTTP response.
///
/// The renderer already charged for the recorded output. Finalization does
/// not scan the HTML for markers or charge for the same output again.
#[doc(hidden)]
pub fn __adapter_finalize_response(response: PreparedResponse) -> FinalizedResponse {
    let Some(ledger) = response.ledger.filter(|_| !response.strip) else {
        return FinalizedResponse(response.text.into_bytes());
    };
    FinalizedResponse(ledger.materialize(response.text))
}

/// Builds a marked response or wraps marked HTML for forwarding to another writer.
///
/// Each append charges the supplied budget for its copy. Use the same budget
/// as the render to enforce a shared ceiling across independently rendered pieces.
#[must_use]
pub struct MarkedResponse<'a> {
    text: String,
    ledger: Option<Box<MarkerLedger>>,
    budget: &'a RenderBudget,
}

impl<'a> MarkedResponse<'a> {
    /// Starts an explicitly marked writer with no site storage allocated yet.
    pub fn new(budget: &'a RenderBudget) -> Self {
        Self {
            text: String::new(),
            ledger: None,
            budget,
        }
    }

    /// Appends trusted wrapper markup. Its leading line ending can continue a
    /// forwarded source's terminal PHP close tag.
    pub fn write_html(&mut self, html: &Html) -> Result<()> {
        let html = html.as_str();
        self.budget.charge_output(html.len())?;
        if let Some(ledger) = &mut self.ledger {
            ledger.literal(self.text.len(), html, |work| self.budget.charge_work(work))?;
        }
        self.text.push_str(html);
        Ok(())
    }

    /// Splices a rendered piece without exposing or transforming its sites.
    pub fn write_marked(&mut self, html: MarkedHtml) -> Result<()> {
        html.write_to(&mut self.text, Some(&mut self.ledger), self.budget)
    }

    /// Preserves the assembled HTML and sites for another explicit splice.
    pub fn into_marked_html(self) -> MarkedHtml {
        MarkedHtml {
            html: Html::new(self.text),
            ledger: self.ledger,
        }
    }

    /// Finalizes the assembled bytes for HTTP transport.
    pub fn into_response(self) -> FinalizedResponse {
        __adapter_finalize_response(PreparedResponse {
            text: self.text,
            ledger: self.ledger,
            strip: strip_for_conformance(Some(self.budget)),
        })
    }
}

pub(super) fn strip_for_conformance(_budget: Option<&RenderBudget>) -> bool {
    #[cfg(not(any(test, feature = "conformance-markers")))]
    return false;
    #[cfg(any(test, feature = "conformance-markers"))]
    _budget
        .and_then(RenderBudget::extension::<crate::extend::StructuralRender>)
        .is_some_and(|flags| flags.strip_for_conformance)
}

/// Edits in the byte coordinates of the stock HTML. These form one ordered
/// tape, including at a shared offset. Retained bytes are only whitespace
/// trimmed by a stock view but preserved by a preceding native comment.
#[derive(Clone)]
enum Edit {
    Marker(Arc<str>),
    Omit(usize),
    Retain(String),
    Parent,
}

#[derive(Clone, Copy)]
enum Boundary {
    SourceEnd(CloseTail),
    Armed(CloseTail),
}

#[derive(Clone, Default)]
pub(crate) struct MarkerLedger {
    edits: Vec<(usize, Edit)>,
    boundary: Option<(usize, Boundary)>,
}

impl MarkerLedger {
    pub(super) fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub(super) fn marker(&mut self, at: usize, bytes: Arc<str>, tail: Option<CloseTail>) {
        self.boundary = tail.map(|tail| (at, Boundary::SourceEnd(tail)));
        self.edits.push((at, Edit::Marker(bytes)));
    }

    pub(super) fn parent_placeholder(&mut self, at: usize) {
        self.break_boundary();
        self.edits.push((at, Edit::Parent));
    }

    pub(super) fn omit_source(&mut self, clean: &str, text: &str) {
        let at = clean.len();
        // Source removals are byte spans, so a compiled CRLF can reach the
        // ledger as two omissions too, even across a stripped Blade comment.
        if !(text == "\n" && clean.ends_with('\r') && self.extend_cr_omission(at)) {
            self.edits.push((at, Edit::Omit(text.len())));
        }
        if text == "\r"
            && matches!(self.boundary, Some((end, Boundary::SourceEnd(CloseTail::Lf))) if end == at)
        {
            // Unlike CR eaten by the stock lexer, this CR exists in clean HTML.
            self.boundary = Some((at + 1, Boundary::SourceEnd(CloseTail::Lf)));
        }
    }

    fn can_extend_cr_omission(&self, at: usize) -> bool {
        matches!(self.edits.last(), Some((start, Edit::Omit(1))) if *start + 1 == at)
    }

    fn extend_cr_omission(&mut self, at: usize) -> bool {
        if let Some((start, Edit::Omit(len @ 1))) = self.edits.last_mut()
            && *start + 1 == at
        {
            *len = 2;
            true
        } else {
            false
        }
    }

    fn arm_boundary(&mut self, len: usize) {
        self.boundary = self
            .boundary
            .filter(|(at, _)| *at == len)
            .map(|(at, kind)| {
                (
                    at,
                    match kind {
                        Boundary::SourceEnd(tail) => Boundary::Armed(tail),
                        kind => kind,
                    },
                )
            });
    }

    fn insert(
        &mut self,
        at: usize,
        len: usize,
        original_len: usize,
        budget: &RenderBudget,
    ) -> Result<()> {
        self.charge_rebase(budget)?;
        let mut first = self.edits.partition_point(|(offset, _)| *offset < at);
        if let Some(previous) = first.checked_sub(1) {
            let (offset, edit) = &self.edits[previous];
            if matches!(edit, Edit::Omit(bytes) if at - offset < *bytes) {
                // The insertion splits the consumed newline. Keep its bytes
                // instead of replaying an omission that crosses new markup.
                self.edits.remove(previous);
                first = previous;
            }
        }
        for (offset, _) in &mut self.edits[first..] {
            *offset += len;
        }
        self.boundary = self.boundary.and_then(|(end, kind)| {
            let after_cr = matches!(
                kind,
                Boundary::SourceEnd(CloseTail::Lf) | Boundary::Armed(CloseTail::Lf)
            );
            (end == original_len && !(at == end && after_cr)).then_some((end + len, kind))
        });
        Ok(())
    }

    pub(crate) fn break_boundary(&mut self) {
        self.boundary = None;
    }

    pub(crate) fn literal_work(&self, at: usize, html: &str) -> usize {
        if html.is_empty() {
            return 0;
        }
        let Some((_, kind)) = self.boundary.filter(|(end, _)| *end == at) else {
            return 0;
        };
        let omit = match kind {
            Boundary::SourceEnd(_) => 0,
            Boundary::Armed(CloseTail::Newline) => crate::lexer::newline_len(html.as_bytes()),
            Boundary::Armed(CloseTail::Lf) => usize::from(html.starts_with('\n')),
        };
        usize::from(
            omit != 0
                && !(matches!(kind, Boundary::Armed(CloseTail::Lf))
                    && self.can_extend_cr_omission(at)),
        )
    }

    pub(crate) fn apply_literal(&mut self, at: usize, html: &str) {
        if html.is_empty() {
            return;
        }
        let Some((_, kind)) = self.boundary.filter(|(end, _)| *end == at) else {
            self.break_boundary();
            return;
        };
        let omit = match kind {
            Boundary::SourceEnd(_) => 0,
            Boundary::Armed(CloseTail::Newline) => crate::lexer::newline_len(html.as_bytes()),
            Boundary::Armed(CloseTail::Lf) => usize::from(html.starts_with('\n')),
        };
        // A split CRLF has the same edit as an unsplit CRLF. A CR
        // already removed from clean HTML has no omission to extend.
        if omit != 0
            && !(matches!(kind, Boundary::Armed(CloseTail::Lf)) && self.extend_cr_omission(at))
        {
            self.edits.push((at, Edit::Omit(omit)));
        }
        self.boundary = (matches!(kind, Boundary::Armed(CloseTail::Newline)) && html == "\r")
            .then_some((at + 1, Boundary::Armed(CloseTail::Lf)));
    }

    pub(crate) fn literal(
        &mut self,
        at: usize,
        html: &str,
        charge_work: impl FnOnce(usize) -> Result<()>,
    ) -> Result<()> {
        let work = self.literal_work(at, html);
        if work != 0 {
            charge_work(work)?;
        }
        self.apply_literal(at, html);
        Ok(())
    }

    pub(super) fn output_len(&self, len: usize) -> usize {
        self.edits.iter().fold(len, |len, (_, edit)| match edit {
            Edit::Marker(bytes) => len.saturating_add(bytes.len()),
            Edit::Omit(bytes) => len.saturating_sub(*bytes),
            Edit::Retain(text) => len.saturating_add(text.len()),
            Edit::Parent => len,
        })
    }

    pub(super) fn charge_rebase(&self, budget: &RenderBudget) -> Result<()> {
        budget.charge_work(self.edits.len())
    }

    pub(super) fn charge_copy_work(&self, budget: &RenderBudget) -> Result<()> {
        budget.charge_work(self.edits.len().saturating_mul(2))
    }

    pub(super) fn append(target: &mut Option<Box<Self>>, mut from: Box<Self>, offset: usize) {
        for (at, _) in &mut from.edits {
            *at += offset;
        }
        if let Some((end, _)) = &mut from.boundary {
            *end += offset;
        }
        if let Some(target) = target {
            target.edits.append(&mut from.edits);
            target.boundary = from.boundary;
        } else {
            *target = Some(from);
        }
    }

    pub(super) fn strip_parents(&mut self) {
        self.edits.retain(|(_, edit)| !matches!(edit, Edit::Parent));
    }

    pub(crate) fn backfill_parents(
        target: &mut Option<Box<Self>>,
        parents: &[usize],
        budget: &RenderBudget,
    ) -> Result<()> {
        if target.is_none() && !parents.is_empty() {
            budget.charge_work(parents.len())?;
            let ledger = target.get_or_insert_default();
            for &pos in parents {
                ledger.parent_placeholder(pos);
            }
        }
        Ok(())
    }

    pub(crate) fn push_parents(
        target: &mut Option<Box<Self>>,
        parents: &[usize],
        offset: usize,
        budget: &RenderBudget,
    ) -> Result<()> {
        if let Some(ledger) = target {
            if !parents.is_empty() {
                budget.charge_work(parents.len())?;
            }
            ledger.break_boundary();
            for &pos in parents {
                ledger.parent_placeholder(offset + pos);
            }
        }
        Ok(())
    }

    pub(super) fn append_clone(target: &mut Option<Box<Self>>, from: &Self, offset: usize) {
        if let Some(target) = target {
            target.break_boundary();
        }
        let mut cloned = Box::new(from.clone());
        cloned.break_boundary();
        Self::append(target, cloned, offset);
    }

    pub(super) fn append_clone_without_parents(
        target: &mut Option<Box<Self>>,
        from: &Self,
        offset: usize,
    ) {
        if let Some(target) = target {
            target.break_boundary();
        }
        let mut cloned = Box::new(from.clone());
        cloned.break_boundary();
        cloned.strip_parents();
        if !cloned.is_empty() {
            Self::append(target, cloned, offset);
        }
    }

    pub(super) fn append_with_stripped_offsets(
        target: &mut Option<Box<Self>>,
        from: &Self,
        stripped: &[usize],
        offset: usize,
    ) {
        if let Some(target) = target {
            target.break_boundary();
        }
        let mut cloned = Box::new(from.clone());
        cloned.break_boundary();
        cloned.strip_parents();
        if cloned.is_empty() {
            return;
        }
        let mut idx = 0;
        for (at, _) in &mut cloned.edits {
            while idx < stripped.len() && stripped[idx] < *at {
                idx += 1;
            }
            *at -= idx;
        }
        Self::append(target, cloned, offset);
    }

    /// Adjusts sites for stock PHP `trim()` (both leading and trailing whitespace),
    /// matching native `trim(ob_get_clean())` where trimming stops at the outermost markers.
    pub(super) fn trim_both(
        &mut self,
        text: &str,
        start: usize,
        end: usize,
        budget: &RenderBudget,
    ) -> Result<()> {
        self.break_boundary();
        let trailing_retain =
            matches!(self.edits.last(), Some((at, Edit::Retain(_))) if *at >= end);
        if start == 0 && end == text.len() && !trailing_retain {
            return Ok(());
        }
        self.charge_rebase(budget)?;
        if start >= end {
            // The clean buffer is entirely whitespace; retain only edits and
            // un-omitted bytes between the first and last marker.
            let Some(first_marker) = self
                .edits
                .iter()
                .position(|(_, edit)| matches!(edit, Edit::Marker(_)))
            else {
                self.edits.clear();
                return Ok(());
            };
            let last_marker = self
                .edits
                .iter()
                .rposition(|(_, edit)| matches!(edit, Edit::Marker(_)))
                .unwrap_or(first_marker);
            let span_start = self.edits[first_marker].0;
            let span_end = self.edits[last_marker].0;
            budget.charge_work(span_end.saturating_sub(span_start))?;
            let mut cursor = span_start;
            let mut edits = Vec::with_capacity(last_marker - first_marker + 2);
            for (index, (at, edit)) in self.edits.drain(..).enumerate() {
                if index < first_marker {
                    continue;
                }
                if index > last_marker {
                    break;
                }
                if cursor < at {
                    edits.push((0, Edit::Retain(text[cursor..at].to_owned())));
                    cursor = at;
                }
                match edit {
                    Edit::Omit(bytes) => {
                        cursor = cursor.max(at + bytes);
                    }
                    other => edits.push((0, other)),
                }
            }
            self.edits = edits;
            return Ok(());
        }
        // Trim trailing whitespace (and any trailing `Edit::Retain` after the last
        // marker) first, then leading (`0..start`).
        if end < text.len() || trailing_retain {
            let last_marker = self
                .edits
                .iter()
                .rposition(|(at, edit)| *at >= end && matches!(edit, Edit::Marker(_)));
            match last_marker {
                None => {
                    let mut edits = Vec::with_capacity(self.edits.len());
                    for (at, edit) in self.edits.drain(..) {
                        if at < end {
                            match edit {
                                Edit::Omit(bytes) if at + bytes > end => {
                                    edits.push((at, Edit::Omit(end - at)));
                                }
                                other => edits.push((at, other)),
                            }
                        } else if at == end && !matches!(edit, Edit::Omit(_) | Edit::Retain(_)) {
                            edits.push((at, edit));
                        }
                    }
                    self.edits = edits;
                }
                Some(last_marker_idx) => {
                    let last_marker_at = self.edits[last_marker_idx].0;
                    budget.charge_work(last_marker_at.saturating_sub(end))?;
                    let mut cursor = end;
                    let mut edits = Vec::with_capacity(last_marker_idx + 2);
                    for (index, (at, edit)) in self.edits.drain(..).enumerate() {
                        if index > last_marker_idx {
                            break;
                        }
                        if at < end {
                            match edit {
                                Edit::Omit(bytes) if at + bytes > end => {
                                    edits.push((at, Edit::Omit(end - at)));
                                    cursor = cursor.max(at + bytes);
                                }
                                other => edits.push((at, other)),
                            }
                            continue;
                        }
                        if cursor < at {
                            edits.push((end, Edit::Retain(text[cursor..at].to_owned())));
                            cursor = at;
                        }
                        match edit {
                            Edit::Omit(bytes) => {
                                cursor = cursor.max(at + bytes);
                            }
                            other => edits.push((end, other)),
                        }
                    }
                    self.edits = edits;
                }
            }
        }
        if start > 0 {
            self.trim_leading(&text[..end], start, budget, false)?;
        }
        Ok(())
    }

    pub(super) fn split_by_parents(&self, text_len: usize, parents: &[usize]) -> Vec<Self> {
        let mut segments = Vec::with_capacity(parents.len() + 1);
        let mut current = Self::default();
        let mut parent_index = 0;
        let mut seg_start = 0;
        for (at, edit) in &self.edits {
            while parent_index < parents.len() && *at > parents[parent_index] {
                segments.push(std::mem::take(&mut current));
                seg_start = parents[parent_index];
                parent_index += 1;
            }
            if matches!(edit, Edit::Parent) {
                if parent_index < parents.len() && *at == parents[parent_index] {
                    segments.push(std::mem::take(&mut current));
                    seg_start = parents[parent_index];
                    parent_index += 1;
                }
                continue;
            }
            let seg_end = parents.get(parent_index).copied().unwrap_or(text_len);
            let seg_len = seg_end.saturating_sub(seg_start);
            let local_at = at.saturating_sub(seg_start).min(seg_len);
            let clamped = match edit {
                Edit::Omit(bytes) => {
                    let keep = (*bytes).min(seg_len.saturating_sub(local_at));
                    if keep == 0 {
                        continue;
                    }
                    Edit::Omit(keep)
                }
                other => other.clone(),
            };
            current.edits.push((local_at, clamped));
        }
        while segments.len() <= parents.len() {
            segments.push(std::mem::take(&mut current));
        }
        debug_assert!(seg_start <= text_len);
        segments
    }

    pub(super) fn trim(&mut self, text: &str, start: usize, budget: &RenderBudget) -> Result<()> {
        self.trim_leading(text, start, budget, true)
    }

    fn trim_leading(
        &mut self,
        text: &str,
        start: usize,
        budget: &RenderBudget,
        charge_rebase: bool,
    ) -> Result<()> {
        if start == 0 {
            return Ok(());
        }
        if charge_rebase {
            self.charge_rebase(budget)?;
        }
        self.boundary = self
            .boundary
            .and_then(|(end, kind)| end.checked_sub(start).map(|end| (end, kind)));
        let Some(&(first, _)) = self.edits.first() else {
            return Ok(());
        };
        if first >= start {
            for (at, _) in &mut self.edits {
                *at -= start;
            }
            return Ok(());
        }
        // Stock ltrim passes through sites. Native ltrim stops at the first
        // comment, so retain the intervening whitespace at clean offset zero.
        budget.charge_work(start - first)?;
        let mut cursor = 0;
        let mut retain = false;
        let mut edits = Vec::new();
        for (at, edit) in self.edits.drain(..) {
            if at >= start {
                if retain && cursor < start {
                    edits.push((0, Edit::Retain(text[cursor..start].to_owned())));
                    cursor = start;
                }
                edits.push((at - start, edit));
                continue;
            }
            if retain && cursor < at {
                edits.push((0, Edit::Retain(text[cursor..at].to_owned())));
            }
            cursor = at;
            match edit {
                Edit::Omit(bytes) => {
                    cursor += bytes;
                    if cursor > start {
                        edits.push((0, Edit::Omit(cursor - start)));
                    }
                }
                edit @ Edit::Marker(_) => {
                    edits.push((0, edit));
                    retain = true;
                }
                edit @ Edit::Retain(_) if retain => edits.push((0, edit)),
                Edit::Retain(_) => {}
                Edit::Parent => edits.push((0, Edit::Parent)),
            }
        }
        if retain && cursor < start {
            edits.push((0, Edit::Retain(text[cursor..start].to_owned())));
        }
        self.edits = edits;
        Ok(())
    }

    fn materialize(self, text: String) -> Vec<u8> {
        if self.edits.is_empty() {
            return text.into_bytes();
        }
        let mut rendered = Vec::with_capacity(self.output_len(text.len()));
        let mut from = 0;
        for (at, edit) in self.edits {
            rendered.extend_from_slice(&text.as_bytes()[from..at]);
            from = at;
            match edit {
                Edit::Marker(bytes) => rendered.extend_from_slice(bytes.as_bytes()),
                Edit::Retain(text) => rendered.extend_from_slice(text.as_bytes()),
                Edit::Omit(bytes) => from += bytes,
                Edit::Parent => {}
            }
        }
        rendered.extend_from_slice(&text.as_bytes()[from..]);
        rendered
    }
}

// One-time stock trim, also used by the uninstrumented writer.
pub(super) fn trim_start(text: &str) -> usize {
    text.len() - text.trim_start_matches(php_space).len()
}
