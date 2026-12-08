use std::{collections::HashMap, fmt, rc::Rc, str, sync::Arc};

use crate::{
    Html,
    compile::structural::CloseTail,
    encode::JsonKind,
    engine::RenderBudget,
    error::{LimitDiagnostic, Result},
    extend::structural::is_html_comment,
    value::{Object, Value},
};

use super::{Buffer, php_space};

const MARKED_HEADER: &[u8] = b"OXMH\x01";
const MAX_MARKED_RECORD_BYTES: usize = 16 * 1024 * 1024;
const EDIT_MARKER: u8 = 1;
const EDIT_OMIT: u8 = 2;
const EDIT_RETAIN: u8 = 3;
// Each marker table entry is an 8-byte length prefix plus at least `<!---->`.
const MIN_MARKER_ENTRY_BYTES: usize = 8 + 7;
const MIN_EDIT_BYTES: usize = 1 + 8 + 4;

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
    parents: Vec<usize>,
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
        let parent_bytes = self
            .parents
            .len()
            .saturating_mul(std::mem::size_of::<usize>());
        budget.charge_output(self.copy_bytes(true).saturating_add(parent_bytes))?;
        Ok(Self {
            html: self.html.clone(),
            ledger: self.ledger.clone(),
            parents: self.parents.clone(),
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
        budget.charge_work(
            html.len()
                .saturating_add(markup.len())
                .saturating_add(self.parents.len()),
        )?;
        if let Some(ledger) = &mut self.ledger {
            ledger.insert(at, markup.len(), html.len(), budget)?;
        }
        for pos in &mut self.parents {
            if *pos >= at {
                *pos += markup.len();
            }
        }
        let mut html = self.html.into_owned();
        html.insert_str(at, markup);
        self.html = Html::new(html);
        Ok(self)
    }

    /// Encodes this carrier and its deferred structural marker sites in the
    /// stable version-1 binary format.
    ///
    /// Treat the returned bytes as trusted markup plus structural capability
    /// metadata. Keep them in server-side storage or authenticate them inside a
    /// signed snapshot before calling [`Self::from_trusted_bytes`] (which
    /// enforces a 16 MiB record cap). The record ends with a 32-byte BLAKE3
    /// checksum that detects corruption, not forgery.
    ///
    /// In order, with unsigned little-endian integers: ASCII `OXMH`, version
    /// byte `1`, trailing-boundary tag (`0..=4`), clean HTML (`u64` byte length
    /// then UTF-8), deduplicated marker string table (`u64` count, then each
    /// `u64` length + UTF-8 string), edit tape (`u64` count, then tagged edits:
    /// `1` = marker `[offset: u64, table_index: u32]`, `2` = omit
    /// `[offset: u64, len: u64]`, `3` = retain `[offset: u64, len: u64, utf8]`),
    /// and the 32-byte BLAKE3 checksum of all preceding bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let html = self.html.as_str();
        let mut marker_index: HashMap<&str, u32> = HashMap::new();
        let mut marker_table: Vec<&str> = Vec::new();
        let mut edit_count = 0usize;

        if let Some(ledger) = &self.ledger {
            for (_, edit) in &ledger.edits {
                match edit {
                    Edit::Marker(text) => {
                        edit_count += 1;
                        let key = text.as_ref();
                        if !marker_index.contains_key(key) {
                            debug_assert!(marker_table.len() <= u32::MAX as usize);
                            let idx = marker_table.len() as u32;
                            marker_index.insert(key, idx);
                            marker_table.push(key);
                        }
                    }
                    Edit::Omit(_) | Edit::Retain(_) => {
                        edit_count += 1;
                    }
                    Edit::Parent => {}
                }
            }
        }

        let boundary_tag = if edit_count == 0 {
            0u8
        } else {
            match self
                .ledger
                .as_ref()
                .and_then(|ledger| ledger.boundary)
                .filter(|(end, _)| *end == html.len())
            {
                None => 0,
                Some((_, Boundary::SourceEnd(CloseTail::Newline))) => 1,
                Some((_, Boundary::SourceEnd(CloseTail::Lf))) => 2,
                Some((_, Boundary::Armed(CloseTail::Newline))) => 3,
                Some((_, Boundary::Armed(CloseTail::Lf))) => 4,
            }
        };

        let mut bytes = Vec::with_capacity(
            MARKED_HEADER.len() + 1 + 8 + html.len() + 16 + edit_count.saturating_mul(16) + 32,
        );
        bytes.extend_from_slice(MARKED_HEADER);
        bytes.push(boundary_tag);
        write_marked_string(&mut bytes, html);
        bytes.extend_from_slice(&(marker_table.len() as u64).to_le_bytes());
        for marker in &marker_table {
            write_marked_string(&mut bytes, marker);
        }
        bytes.extend_from_slice(&(edit_count as u64).to_le_bytes());
        if let Some(ledger) = &self.ledger {
            for &(at, ref edit) in &ledger.edits {
                match edit {
                    Edit::Marker(text) => {
                        bytes.push(EDIT_MARKER);
                        bytes.extend_from_slice(&(at as u64).to_le_bytes());
                        let idx = marker_index[text.as_ref()];
                        bytes.extend_from_slice(&idx.to_le_bytes());
                    }
                    Edit::Omit(len) => {
                        bytes.push(EDIT_OMIT);
                        bytes.extend_from_slice(&(at as u64).to_le_bytes());
                        bytes.extend_from_slice(&(*len as u64).to_le_bytes());
                    }
                    Edit::Retain(text) => {
                        bytes.push(EDIT_RETAIN);
                        bytes.extend_from_slice(&(at as u64).to_le_bytes());
                        write_marked_string(&mut bytes, text);
                    }
                    Edit::Parent => {}
                }
            }
        }
        let checksum = blake3::hash(&bytes);
        bytes.extend_from_slice(checksum.as_bytes());
        bytes
    }

    /// Restores a [`MarkedHtml`] carrier encoded by [`Self::to_bytes`] from
    /// trusted storage or an already authenticated snapshot.
    ///
    /// Rejects records larger than 16 MiB (16,777,216 bytes) before hashing,
    /// parsing, or allocating. Charges decoding work and restored output bytes
    /// against `budget`.
    ///
    /// Returns `Ok(None)` for oversized, malformed, corrupted, or unsupported
    /// version records, and `Err(_)` when `budget` rejects the work or output
    /// bytes. Success does not establish authenticity: never pass raw request
    /// input.
    ///
    /// The restored carrier keeps its deferred marker sites when forwarded into
    /// a marked render (for example via [`Value::marked_html`](crate::value::Value::marked_html)
    /// or [`MarkedResponse::write_marked`]) and writes only clean HTML in clean
    /// renders.
    pub fn from_trusted_bytes(bytes: &[u8], budget: &RenderBudget) -> Result<Option<Self>> {
        if bytes.len() > MAX_MARKED_RECORD_BYTES {
            return Ok(None);
        }
        let Some(body_len) = bytes.len().checked_sub(32) else {
            return Ok(None);
        };
        let (body, checksum) = bytes.split_at(body_len);
        let Some(payload) = body.strip_prefix(MARKED_HEADER) else {
            return Ok(None);
        };

        budget.charge_work(bytes.len())?;
        if blake3::hash(body).as_bytes() != checksum {
            return Ok(None);
        }

        let mut reader = MarkedReader(payload);
        let Some([boundary_tag]) = reader.take() else {
            return Ok(None);
        };
        let boundary_kind = match boundary_tag {
            0 => None,
            1 => Some(Boundary::SourceEnd(CloseTail::Newline)),
            2 => Some(Boundary::SourceEnd(CloseTail::Lf)),
            3 => Some(Boundary::Armed(CloseTail::Newline)),
            4 => Some(Boundary::Armed(CloseTail::Lf)),
            _ => return Ok(None),
        };
        let Some(html) = reader.string() else {
            return Ok(None);
        };
        let Some(marker_count) = reader.usize() else {
            return Ok(None);
        };
        if marker_count > reader.0.len() / MIN_MARKER_ENTRY_BYTES {
            return Ok(None);
        }
        budget.charge_work(marker_count)?;
        let mut marker_strs = Vec::with_capacity(marker_count);
        let mut marker_table_bytes = 0usize;
        for _ in 0..marker_count {
            let Some(marker) = reader.string() else {
                return Ok(None);
            };
            if !is_html_comment(marker) {
                return Ok(None);
            }
            marker_table_bytes = marker_table_bytes.saturating_add(marker.len());
            marker_strs.push(marker);
        }

        let Some(edit_count) = reader.usize() else {
            return Ok(None);
        };
        if edit_count > reader.0.len() / MIN_EDIT_BYTES {
            return Ok(None);
        }
        if edit_count == 0 && (boundary_kind.is_some() || marker_count != 0) {
            return Ok(None);
        }
        budget.charge_work(edit_count.saturating_mul(2))?;

        enum BorrowedEdit<'a> {
            Marker(usize),
            Omit(usize),
            Retain(&'a str),
        }

        let mut used_markers = vec![false; marker_count];
        let mut raw_edits = Vec::with_capacity(edit_count);
        let mut cursor = 0usize;
        let mut output_len = html.len();
        let mut retain_bytes = 0usize;
        for _ in 0..edit_count {
            let Some([tag]) = reader.take() else {
                return Ok(None);
            };
            let Some(at) = reader.usize() else {
                return Ok(None);
            };
            if at < cursor || at > html.len() || !html.is_char_boundary(at) {
                return Ok(None);
            }
            cursor = at;
            let edit = match tag {
                EDIT_MARKER => {
                    let Some(idx) = reader.u32().and_then(|v| usize::try_from(v).ok()) else {
                        return Ok(None);
                    };
                    let Some(&marker) = marker_strs.get(idx) else {
                        return Ok(None);
                    };
                    used_markers[idx] = true;
                    output_len = output_len
                        .checked_add(marker.len())
                        .ok_or_else(|| LimitDiagnostic::Output.error(None))?;
                    BorrowedEdit::Marker(idx)
                }
                EDIT_OMIT => {
                    let Some(len) = reader.usize() else {
                        return Ok(None);
                    };
                    let Some(end) = at.checked_add(len) else {
                        return Ok(None);
                    };
                    if !matches!(html.get(at..end), Some("\r" | "\n" | "\r\n")) {
                        return Ok(None);
                    }
                    cursor = end;
                    output_len = output_len.saturating_sub(len);
                    BorrowedEdit::Omit(len)
                }
                EDIT_RETAIN => {
                    let Some(text) = reader.string() else {
                        return Ok(None);
                    };
                    if text.is_empty() || !text.chars().all(php_space) {
                        return Ok(None);
                    }
                    retain_bytes = retain_bytes.saturating_add(text.len());
                    output_len = output_len
                        .checked_add(text.len())
                        .ok_or_else(|| LimitDiagnostic::Output.error(None))?;
                    BorrowedEdit::Retain(text)
                }
                _ => return Ok(None),
            };
            raw_edits.push((at, edit));
        }

        if !reader.0.is_empty() || !used_markers.into_iter().all(|seen| seen) {
            return Ok(None);
        }

        let stored_bytes = html
            .len()
            .saturating_add(marker_table_bytes)
            .saturating_add(retain_bytes);
        budget.charge_output(output_len.max(stored_bytes))?;

        let ledger = if raw_edits.is_empty() {
            None
        } else {
            let markers: Vec<Arc<str>> = marker_strs.into_iter().map(Arc::<str>::from).collect();
            let edits = raw_edits
                .into_iter()
                .map(|(at, edit)| {
                    (
                        at,
                        match edit {
                            BorrowedEdit::Marker(idx) => Edit::Marker(Arc::clone(&markers[idx])),
                            BorrowedEdit::Omit(len) => Edit::Omit(len),
                            BorrowedEdit::Retain(text) => Edit::Retain(text.to_owned()),
                        },
                    )
                })
                .collect();
            Some(Box::new(MarkerLedger {
                edits,
                boundary: boundary_kind.map(|kind| (html.len(), kind)),
            }))
        };

        Ok(Some(Self {
            html: Html::new(html.to_owned()),
            ledger,
            parents: Vec::new(),
        }))
    }

    pub(crate) fn strip_parents(&mut self) {
        self.parents.clear();
        if let Some(ledger) = &mut self.ledger {
            ledger.strip_parents();
            if ledger.is_empty() {
                self.ledger = None;
            }
        }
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
        budget.charge_work(content.len().saturating_add(site_work))?;
        let bytes = ledger.map_or(content.len(), |ledger| {
            content.len().max(ledger.output_len(content.len()))
        });
        budget.charge_output(bytes)?;
        let ledger = ledger.map(|ledger| {
            let mut cloned = ledger.clone();
            cloned.break_boundary();
            Box::new(cloned)
        });
        Ok(Self {
            html: Html::new(content.to_owned()),
            ledger,
            parents: Vec::new(),
        })
    }

    pub(crate) fn write_to(
        self,
        text: &mut String,
        target: Option<&mut Option<Box<MarkerLedger>>>,
        budget: &RenderBudget,
    ) -> Result<()> {
        self.write_to_with_parents(text, None, target, budget)
    }

    pub(crate) fn write_to_with_parents(
        mut self,
        text: &mut String,
        out_parents: Option<&mut Vec<usize>>,
        mut target: Option<&mut Option<Box<MarkerLedger>>>,
        budget: &RenderBudget,
    ) -> Result<()> {
        let strip_parents = out_parents.is_none();
        let marked = target.is_some();
        let has_ledger = self.ledger.is_some();
        let backfill_work = if marked
            && !strip_parents
            && has_ledger
            && target.as_deref().is_some_and(Option::is_none)
        {
            out_parents.as_deref().map_or(0, Vec::len)
        } else {
            0
        };
        let push_parent_work = if marked
            && !strip_parents
            && !has_ledger
            && target.as_deref().is_some_and(Option::is_some)
        {
            self.parents.len()
        } else {
            0
        };
        let base_work = if marked {
            self.copy_site_work()
        } else if strip_parents {
            0
        } else {
            self.parents.len()
        };
        budget.charge_work(
            base_work
                .saturating_add(backfill_work)
                .saturating_add(push_parent_work),
        )?;
        let parent_bytes = out_parents
            .as_ref()
            .map_or(0, |_| std::mem::size_of_val(self.parents.as_slice()));
        budget.charge_output(self.copy_bytes(marked).saturating_add(parent_bytes))?;

        if strip_parents {
            if marked {
                self.strip_parents();
            } else {
                self.parents.clear();
            }
        }
        let has_ledger = self.ledger.is_some();
        let offset = text.len();
        if let Some(target) = target.as_deref_mut() {
            if has_ledger
                && target.is_none()
                && let Some(existing) = out_parents.as_deref()
                && !existing.is_empty()
            {
                let ledger = target.get_or_insert_default();
                for &pos in existing {
                    ledger.parent_placeholder(pos);
                }
            } else if !has_ledger
                && let Some(ledger) = target.as_mut()
                && !self.parents.is_empty()
            {
                for &pos in &self.parents {
                    ledger.parent_placeholder(pos + offset);
                }
            }
        }
        let parents = std::mem::take(&mut self.parents);
        self.append_to(text, target);
        if let Some(out_parents) = out_parents {
            out_parents.extend(parents.into_iter().map(|pos| pos + offset));
        }
        Ok(())
    }

    pub(crate) fn copy_site_work(&self) -> usize {
        // One scan to price the output, one traversal to rebase or clone.
        self.ledger
            .as_ref()
            .map_or(0, |ledger| ledger.edits.len().saturating_mul(2))
            .saturating_add(self.parents.len())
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

    pub(crate) fn into_marked(self) -> MarkedHtml {
        self.into_marked_with_parents(Vec::new())
    }

    pub(crate) fn into_marked_with_parents(mut self, parents: Vec<usize>) -> MarkedHtml {
        if self.strip {
            self.ledger = None;
        }
        if parents.is_empty()
            && let Some(ledger) = &mut self.ledger
        {
            ledger.strip_parents();
            if ledger.is_empty() {
                self.ledger = None;
            }
        }
        MarkedHtml {
            html: Html::new(self.text),
            ledger: self.ledger,
            parents,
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
            parents: Vec::new(),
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
        cloned.edits.retain_mut(|(at, edit)| {
            let start = *at;
            while idx < stripped.len() && stripped[idx] < start {
                idx += 1;
            }
            *at -= idx;
            if let Edit::Omit(len) = edit {
                let end = start.saturating_add(*len);
                let mut inside = idx;
                while inside < stripped.len() && stripped[inside] < end {
                    inside += 1;
                }
                *len -= inside - idx;
                idx = inside;
                *len > 0
            } else {
                true
            }
        });
        if !cloned.is_empty() {
            Self::append(target, cloned, offset);
        }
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

fn write_marked_string(bytes: &mut Vec<u8>, value: &str) {
    bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
    bytes.extend_from_slice(value.as_bytes());
}

struct MarkedReader<'a>(&'a [u8]);

impl<'a> MarkedReader<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (field, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*field)
    }

    fn usize(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.take()?)).ok()
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take()?))
    }

    fn string(&mut self) -> Option<&'a str> {
        let length = self.usize()?;
        let (field, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        str::from_utf8(field).ok()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod bytes_tests {
    use super::*;
    use crate::{engine::Limits, error::ErrorKind};

    fn seal(body: &[u8]) -> Vec<u8> {
        let mut out = body.to_vec();
        out.extend_from_slice(blake3::hash(body).as_bytes());
        out
    }

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    #[test]
    fn round_trips_all_edit_kinds_and_boundaries() {
        let mut ledger = MarkerLedger::default();
        ledger
            .edits
            .push((0, Edit::Marker(Arc::from("<!--[if BLOCK]><![endif]-->"))));
        ledger.edits.push((0, Edit::Retain("  ".to_owned())));
        ledger.edits.push((1, Edit::Omit(1)));
        ledger
            .edits
            .push((3, Edit::Marker(Arc::from("<!--[if BLOCK]><![endif]-->"))));
        ledger.edits.push((3, Edit::Parent));
        ledger
            .edits
            .push((4, Edit::Marker(Arc::from("<!--[if ENDBLOCK]><![endif]-->"))));
        ledger.boundary = Some((4, Boundary::Armed(CloseTail::Newline)));

        let original = MarkedHtml {
            html: Html::new("a\ncd".to_owned()),
            ledger: Some(Box::new(ledger)),
            parents: Vec::new(),
        };

        let bytes = original.to_bytes();
        // Verify deduplication: two identical BLOCK markers share 1 table slot.
        let budget = RenderBudget::new(Limits::default()).with_work_limit(10_000);
        let restored = MarkedHtml::from_trusted_bytes(&bytes, &budget)
            .unwrap()
            .expect("valid v1 record");
        assert_eq!(restored.html().as_str(), "a\ncd");
        let restored_ledger = restored.ledger.as_ref().expect("ledger present");
        // Parent placeholder was stripped on encode, leaving 5 edits.
        assert_eq!(restored_ledger.edits.len(), 5);
        assert!(matches!(
            restored_ledger.boundary,
            Some((4, Boundary::Armed(CloseTail::Newline)))
        ));
        // Re-encoding is deterministic.
        assert_eq!(restored.to_bytes(), bytes);

        // Finalizing both produces byte-identical wire output.
        let mut r1 = MarkedResponse::new(&budget);
        r1.write_marked(original).unwrap();
        r1.write_html(&Html::new("\nnext".to_owned())).unwrap();
        let mut r2 = MarkedResponse::new(&budget);
        r2.write_marked(restored).unwrap();
        r2.write_html(&Html::new("\nnext".to_owned())).unwrap();
        assert_eq!(
            r1.into_response().into_response_bytes(),
            r2.into_response().into_response_bytes()
        );
    }

    #[test]
    fn rejects_truncation_bitflips_wrong_version_and_oversized_without_charging_early() {
        let mut ledger = MarkerLedger::default();
        ledger
            .edits
            .push((0, Edit::Marker(Arc::from("<!--[if BLOCK]><![endif]-->"))));
        ledger
            .edits
            .push((3, Edit::Marker(Arc::from("<!--[if ENDBLOCK]><![endif]-->"))));
        let original = MarkedHtml {
            html: Html::new("é!".to_owned()),
            ledger: Some(Box::new(ledger)),
            parents: Vec::new(),
        };
        let bytes = original.to_bytes();

        let budget = RenderBudget::new(Limits::default());
        for i in 0..bytes.len() {
            assert!(
                MarkedHtml::from_trusted_bytes(&bytes[..i], &budget)
                    .unwrap()
                    .is_none(),
                "truncated at {i} must fail"
            );
            let mut flipped = bytes.clone();
            flipped[i] ^= 1;
            assert!(
                MarkedHtml::from_trusted_bytes(&flipped, &budget)
                    .unwrap()
                    .is_none(),
                "bitflip at {i} must fail"
            );
        }

        // Wrong version / magic and oversized payloads fail before charging work.
        let tracked = RenderBudget::new(Limits::default()).with_work_limit(100);
        let before = tracked.remaining_work();
        let mut bad_ver = bytes[..bytes.len() - 32].to_vec();
        bad_ver[4] = 2;
        assert!(
            MarkedHtml::from_trusted_bytes(&seal(&bad_ver), &tracked)
                .unwrap()
                .is_none()
        );
        assert_eq!(tracked.remaining_work(), before);

        let oversized = vec![0u8; MAX_MARKED_RECORD_BYTES + 1];
        assert!(
            MarkedHtml::from_trusted_bytes(&oversized, &tracked)
                .unwrap()
                .is_none()
        );
        assert_eq!(tracked.remaining_work(), before);
    }

    #[test]
    fn rejects_crafted_structural_violations_even_with_valid_checksum() {
        let budget = RenderBudget::new(Limits::default());

        // Helper to build a valid-checksum v1 record with arbitrary parts.
        let make =
            |boundary: u8, html: &[u8], markers: &[&[u8]], edits: &[Vec<u8>], tail: &[u8]| {
                let mut body = MARKED_HEADER.to_vec();
                body.push(boundary);
                body.extend_from_slice(&(html.len() as u64).to_le_bytes());
                body.extend_from_slice(html);
                body.extend_from_slice(&(markers.len() as u64).to_le_bytes());
                for m in markers {
                    body.extend_from_slice(&(m.len() as u64).to_le_bytes());
                    body.extend_from_slice(m);
                }
                body.extend_from_slice(&(edits.len() as u64).to_le_bytes());
                for e in edits {
                    body.extend_from_slice(e);
                }
                body.extend_from_slice(tail);
                seal(&body)
            };
        let marker_edit = |at: u64, idx: u32| {
            let mut e = vec![EDIT_MARKER];
            e.extend_from_slice(&at.to_le_bytes());
            e.extend_from_slice(&idx.to_le_bytes());
            e
        };
        let omit_edit = |at: u64, len: u64| {
            let mut e = vec![EDIT_OMIT];
            e.extend_from_slice(&at.to_le_bytes());
            e.extend_from_slice(&len.to_le_bytes());
            e
        };
        let retain_edit = |at: u64, text: &[u8]| {
            let mut e = vec![EDIT_RETAIN];
            e.extend_from_slice(&at.to_le_bytes());
            e.extend_from_slice(&(text.len() as u64).to_le_bytes());
            e.extend_from_slice(text);
            e
        };

        let cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "bad boundary tag",
                make(5, b"hi", &[b"<!--m-->"], &[marker_edit(0, 0)], &[]),
            ),
            ("boundary with 0 edits", make(1, b"hi", &[], &[], &[])),
            (
                "unreferenced marker with 0 edits",
                make(0, b"hi", &[b"<!--m-->"], &[], &[]),
            ),
            (
                "unreferenced second marker",
                make(
                    0,
                    b"hi",
                    &[b"<!--a-->", b"<!--b-->"],
                    &[marker_edit(0, 0)],
                    &[],
                ),
            ),
            (
                "empty marker string",
                make(0, b"hi", &[b""], &[marker_edit(0, 0)], &[]),
            ),
            (
                "non-comment marker string",
                make(0, b"hi", &[b"<script>"], &[marker_edit(0, 0)], &[]),
            ),
            (
                "malformed comment marker string",
                make(0, b"hi", &[b"<!--a--b-->"], &[marker_edit(0, 0)], &[]),
            ),
            ("invalid utf8 html", make(0, &[0xff, 0xfe], &[], &[], &[])),
            (
                "invalid utf8 marker",
                make(0, b"hi", &[&[0xff]], &[marker_edit(0, 0)], &[]),
            ),
            (
                "invalid utf8 retain",
                make(0, b"hi", &[], &[retain_edit(0, &[0xff])], &[]),
            ),
            (
                "empty retain",
                make(0, b"hi", &[], &[retain_edit(0, b"")], &[]),
            ),
            (
                "non-whitespace retain",
                make(0, b"hi", &[], &[retain_edit(0, b"x")], &[]),
            ),
            (
                "out of bounds marker idx",
                make(0, b"hi", &[b"<!--m-->"], &[marker_edit(0, 1)], &[]),
            ),
            (
                "offset past html len",
                make(0, b"hi", &[b"<!--m-->"], &[marker_edit(3, 0)], &[]),
            ),
            (
                "offset mid utf8 char",
                make(0, "é".as_bytes(), &[b"<!--m-->"], &[marker_edit(1, 0)], &[]),
            ),
            (
                "non-monotonic offset",
                make(
                    0,
                    b"hi",
                    &[b"<!--m-->"],
                    &[marker_edit(2, 0), marker_edit(1, 0)],
                    &[],
                ),
            ),
            (
                "omit zero len",
                make(0, b"\n", &[], &[omit_edit(0, 0)], &[]),
            ),
            (
                "omit non-newline text",
                make(0, b"@@parent", &[], &[omit_edit(0, 8)], &[]),
            ),
            (
                "omit past html len",
                make(0, b"\r\n", &[], &[omit_edit(1, 2)], &[]),
            ),
            (
                "omit ends mid utf8 char",
                make(0, "é".as_bytes(), &[], &[omit_edit(0, 1)], &[]),
            ),
            (
                "edit overlaps prior omit",
                make(
                    0,
                    b"a\r\nb",
                    &[b"<!--m-->"],
                    &[omit_edit(1, 2), marker_edit(2, 0)],
                    &[],
                ),
            ),
            (
                "unknown edit tag",
                make(
                    0,
                    b"hi",
                    &[],
                    &[vec![9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]],
                    &[],
                ),
            ),
            (
                "trailing bytes",
                make(0, b"hi", &[b"<!--m-->"], &[marker_edit(0, 0)], &[0]),
            ),
        ];

        for (label, record) in cases {
            assert!(
                MarkedHtml::from_trusted_bytes(&record, &budget)
                    .unwrap()
                    .is_none(),
                "case `{label}` must be rejected"
            );
        }

        // Amplification attack: tiny record with 1 comment marker referenced many times
        // must hit output limit even without a work limit.
        let mut amp_body = MARKED_HEADER.to_vec();
        amp_body.push(0);
        push_str(&mut amp_body, "");
        amp_body.extend_from_slice(&1u64.to_le_bytes());
        push_str(&mut amp_body, &format!("<!--{}-->", "X".repeat(93)));
        amp_body.extend_from_slice(&20u64.to_le_bytes());
        for _ in 0..20 {
            amp_body.push(EDIT_MARKER);
            amp_body.extend_from_slice(&0u64.to_le_bytes());
            amp_body.extend_from_slice(&0u32.to_le_bytes());
        }
        let amp_record = seal(&amp_body);
        assert!(amp_record.len() < 500);
        let tight_output = RenderBudget::new(Limits {
            output: 1_000,
            ..Limits::default()
        });
        let err = MarkedHtml::from_trusted_bytes(&amp_record, &tight_output)
            .err()
            .expect("amplified output must exceed output budget");
        assert_eq!(err.kind, ErrorKind::Limit);

        // Defense-in-depth: append_with_stripped_offsets adjusts Omit spans covering stripped bytes.
        let mut ledger = MarkerLedger::default();
        ledger.edits.push((0, Edit::Omit(3)));
        ledger.edits.push((3, Edit::Marker(Arc::from("<!--m-->"))));
        let mut target = None;
        MarkerLedger::append_with_stripped_offsets(&mut target, &ledger, &[1], 0);
        let rebased = target.expect("target ledger created");
        assert_eq!(rebased.edits.len(), 2);
        assert!(matches!(rebased.edits[0], (0, Edit::Omit(2))));
        assert!(matches!(rebased.edits[1], (2, Edit::Marker(_))));
        assert_eq!(
            String::from_utf8(rebased.materialize("abX".to_owned())).unwrap(),
            "<!--m-->X"
        );
    }
}
