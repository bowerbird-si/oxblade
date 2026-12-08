use std::{collections::HashSet, fmt, fmt::Write as _, ops};

use super::html::decode_utf8;
use crate::error::LimitDiagnostic;

/// Options accepted by PHP's `json_encode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JsonFlags(u32);

impl JsonFlags {
    /// Escape angle brackets.
    pub const HEX_TAG: Self = Self(1);
    /// Escape ampersands.
    pub const HEX_AMP: Self = Self(2);
    /// Escape apostrophes.
    pub const HEX_APOS: Self = Self(4);
    /// Escape double quotes as Unicode escapes.
    pub const HEX_QUOT: Self = Self(8);
    /// Encode arrays as objects.
    pub const FORCE_OBJECT: Self = Self(16);
    /// Convert numeric string values to numbers.
    pub const NUMERIC_CHECK: Self = Self(32);
    /// Indent containers with four spaces.
    pub const PRETTY_PRINT: Self = Self(128);
    /// Leave forward slashes unescaped.
    pub const UNESCAPED_SLASHES: Self = Self(64);
    /// Leave non-ASCII text unescaped.
    pub const UNESCAPED_UNICODE: Self = Self(256);
    /// Substitute invalid values and encode past the requested depth.
    pub const PARTIAL_OUTPUT_ON_ERROR: Self = Self(512);
    /// Keep a fractional part when serializing an integral float.
    pub const PRESERVE_ZERO_FRACTION: Self = Self(1024);
    /// Leave U+2028 and U+2029 unescaped with `UNESCAPED_UNICODE`.
    pub const UNESCAPED_LINE_TERMINATORS: Self = Self(2048);
    /// Drop malformed UTF-8 sequences.
    pub const INVALID_UTF8_IGNORE: Self = Self(1 << 20);
    /// Replace malformed UTF-8 sequences with U+FFFD.
    pub const INVALID_UTF8_SUBSTITUTE: Self = Self(1 << 21);
    /// Request PHP's exception mode. Rust reports encoding errors through `Result`.
    pub const THROW_ON_ERROR: Self = Self(1 << 22);
    /// Blade's default `@json` flags, replaced by an explicit flag list.
    pub const BLADE_DEFAULT: Self = Self(15);

    /// Look up the snake_case flag name used in oxblade templates.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "hex_tag" => Self::HEX_TAG,
            "hex_amp" => Self::HEX_AMP,
            "hex_apos" => Self::HEX_APOS,
            "hex_quot" => Self::HEX_QUOT,
            "force_object" => Self::FORCE_OBJECT,
            "numeric_check" => Self::NUMERIC_CHECK,
            "pretty_print" => Self::PRETTY_PRINT,
            "unescaped_slashes" => Self::UNESCAPED_SLASHES,
            "unescaped_unicode" => Self::UNESCAPED_UNICODE,
            "partial_output_on_error" => Self::PARTIAL_OUTPUT_ON_ERROR,
            "preserve_zero_fraction" => Self::PRESERVE_ZERO_FRACTION,
            "unescaped_line_terminators" => Self::UNESCAPED_LINE_TERMINATORS,
            "invalid_utf8_ignore" => Self::INVALID_UTF8_IGNORE,
            "invalid_utf8_substitute" => Self::INVALID_UTF8_SUBSTITUTE,
            "throw_on_error" => Self::THROW_ON_ERROR,
            _ => return None,
        })
    }

    /// Check whether all the given flags are present.
    pub fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    /// Combine the flags in a template flag list, returning the first unknown name as an error.
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<Self, &'a str> {
        names.into_iter().try_fold(Self::default(), |flags, name| {
            Self::from_name(name).map(|flag| flags | flag).ok_or(name)
        })
    }
}

impl ops::BitOr for JsonFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// A key in an insertion-ordered PHP array or JSON object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArrayKey<'a> {
    /// A signed integer key.
    Integer(i64),
    /// A string key as UTF-8 bytes.
    String(&'a [u8]),
}

impl<'a> From<&'a str> for ArrayKey<'a> {
    fn from(value: &'a str) -> Self {
        Self::String(value.as_bytes())
    }
}

/// Owned array key used by interior-mutable engine containers during JSON encoding.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedArrayKey {
    /// A signed integer key.
    Integer(i64),
    /// A string key as UTF-8 bytes.
    String(Vec<u8>),
}

/// One step of an owned JSON value consumed lazily by the iterative JSON encoder.
#[doc(hidden)]
pub enum OwnedJsonStep<'a> {
    Null,
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Float(f64),
    String(std::borrow::Cow<'a, [u8]>),
    Container {
        force_object: bool,
        entries: Vec<(OwnedArrayKey, Box<dyn OwnedJsonNode<'a> + 'a>)>,
    },
}

/// Crate-internal owned JSON node for interior-mutable containers (such as PHP collections).
#[doc(hidden)]
pub trait OwnedJsonNode<'a> {
    /// Returns a stable handle identity only for interior-mutable handles that stay alive across
    /// the encode; owned acyclic values return `None` so freed-`Box` addresses are never tracked.
    fn identity(&self) -> Option<usize>;
    fn into_step(
        self: Box<Self>,
        max_entries: usize,
        max_output: usize,
        at_max_depth: bool,
    ) -> Result<OwnedJsonStep<'a>, EncodeError>;
}

/// An iterator in the order keys were inserted.
pub type Entries<'a> = Box<dyn Iterator<Item = (ArrayKey<'a>, &'a dyn JsonValue)> + 'a>;

/// A borrowed view of a value that the encoders can consume.
#[non_exhaustive]
pub enum JsonKind<'a> {
    /// The null value.
    Null,
    /// A Boolean value.
    Bool(bool),
    /// A signed PHP integer.
    Integer(i64),
    /// A JSON integer above the signed 64-bit range.
    Unsigned(u64),
    /// A double-precision PHP float.
    Float(f64),
    /// A string as UTF-8 bytes.
    String(&'a [u8]),
    /// An ordered array. Contiguous integer keys starting at zero produce a JSON list.
    Array(Entries<'a>),
    /// An ordered object with the public members to encode, always as a JSON object.
    Object(Entries<'a>),
}

/// Owned snapshot of an interior-mutable JSON container's entries.
#[doc(hidden)]
pub type OwnedJsonContainer<'a> = (bool, Vec<(OwnedArrayKey, Box<dyn OwnedJsonNode<'a> + 'a>)>);

/// Provide a value to Blade's encoders without converting ordered PHP keys to JSON strings.
pub trait JsonValue {
    /// Borrow the value's encoding representation.
    fn json_kind(&self) -> JsonKind<'_>;

    /// Stable identity for cycle detection during JSON encoding.
    #[doc(hidden)]
    fn json_identity(&self) -> usize {
        std::ptr::from_ref(self) as *const () as usize
    }

    /// Deferred serialization or limit error to surface before reading `json_kind()`.
    #[doc(hidden)]
    fn json_error(&self) -> Option<EncodeError> {
        None
    }

    /// Snapshots entries for interior-mutable containers (such as PHP collection handles).
    #[doc(hidden)]
    fn json_owned_container<'a>(
        &'a self,
        _max_entries: usize,
        _max_output: usize,
    ) -> Option<Result<OwnedJsonContainer<'a>, EncodeError>> {
        None
    }
}

impl JsonValue for serde_json::Value {
    fn json_kind(&self) -> JsonKind<'_> {
        match self {
            Self::Null => JsonKind::Null,
            Self::Bool(value) => JsonKind::Bool(*value),
            Self::Number(value) => {
                if let Some(integer) = value.as_i64() {
                    JsonKind::Integer(integer)
                } else if let Some(integer) = value.as_u64() {
                    JsonKind::Unsigned(integer)
                } else {
                    JsonKind::Float(value.as_f64().unwrap_or(f64::INFINITY))
                }
            }
            Self::String(value) => JsonKind::String(value.as_bytes()),
            Self::Array(values) => {
                JsonKind::Array(Box::new(values.iter().zip(0..).map(|(value, index)| {
                    (ArrayKey::Integer(index), value as &dyn JsonValue)
                })))
            }
            Self::Object(values) => {
                JsonKind::Object(Box::new(values.iter().map(|(key, value)| {
                    (ArrayKey::from(key.as_str()), value as &dyn JsonValue)
                })))
            }
        }
    }
}

/// An encoding failure reported by PHP's JSON encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// A container exceeds the requested depth.
    Depth,
    /// A string or key contains invalid UTF-8.
    InvalidUtf8,
    /// A float is NaN or infinite.
    NonFiniteFloat,
    /// A container recursively references itself.
    Recursion,
    /// Encoding would exceed the available output bytes.
    OutputLimit,
    /// Encoding would expand too many collection entries.
    ExpansionLimit,
    /// Encoding would exceed the available evaluation work.
    WorkLimit,
    /// A lazily projected native receiver could not be serialized to JSON.
    Serialize,
}

impl EncodeError {
    fn diagnostic(&self) -> Result<LimitDiagnostic, &'static str> {
        match self {
            Self::Depth => Ok(LimitDiagnostic::JsonEncodingDepth),
            Self::OutputLimit => Ok(LimitDiagnostic::JsonOutput),
            Self::WorkLimit => Ok(LimitDiagnostic::Work),
            Self::ExpansionLimit => Ok(LimitDiagnostic::JsonExpansion),
            Self::InvalidUtf8 => Err("Malformed UTF-8 characters, possibly incorrectly encoded"),
            Self::NonFiniteFloat => Err("Inf and NaN cannot be JSON encoded"),
            Self::Recursion => Err("Recursion detected"),
            Self::Serialize => Err("Value could not be serialized to JSON"),
        }
    }

    pub(crate) fn limit_diagnostic(&self) -> Option<LimitDiagnostic> {
        self.diagnostic().ok()
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            self.diagnostic()
                .map_or_else(|message| message, LimitDiagnostic::message),
        )
    }
}

impl std::error::Error for EncodeError {}

/// Encode a value as Blade's `@json`. Omit flags and depth for the Blade defaults.
///
/// Encoding failures return an error so the caller can attach template context. PHP's
/// non-throwing `@json` prints an empty string on failure.
pub fn json(
    value: &dyn JsonValue,
    flags: Option<JsonFlags>,
    depth: Option<i32>,
) -> Result<String, EncodeError> {
    encode_json(value, flags, depth, EncodingLimits::UNBOUNDED).map(|(text, _)| text)
}

/// Encodes an adapter fact while charging the selected render's work allowance.
#[doc(hidden)]
pub fn json_with_work(
    value: &dyn JsonValue,
    budget: &crate::engine::RenderBudget,
) -> Result<String, EncodeError> {
    encode_json(
        value,
        None,
        None,
        EncodingLimits {
            work: Some(budget),
            ..EncodingLimits::UNBOUNDED
        },
    )
    .map(|(text, _)| text)
}

/// Encode a value as Laravel's `Js::from` (Blade's `@js`).
///
/// Caller flags augment Laravel's required flags. Strings use single quotes, and
/// nonempty arrays and objects use `JSON.parse('…')`.
pub fn js(
    value: &dyn JsonValue,
    flags: JsonFlags,
    depth: Option<i32>,
) -> Result<String, EncodeError> {
    encode_js(value, flags, depth, EncodingLimits::UNBOUNDED).map(|(text, _)| text)
}

#[derive(Clone, Copy)]
pub(crate) struct EncodingLimits<'b> {
    pub(crate) output: usize,
    pub(crate) expansion: usize,
    pub(crate) work: Option<&'b crate::engine::RenderBudget>,
}

impl EncodingLimits<'_> {
    pub(crate) const UNBOUNDED: Self = Self {
        output: usize::MAX,
        expansion: usize::MAX,
        work: None,
    };
}

pub(crate) fn encode_json(
    value: &dyn JsonValue,
    flags: Option<JsonFlags>,
    depth: Option<i32>,
    limits: EncodingLimits<'_>,
) -> Result<(String, usize), EncodeError> {
    let flags = flags.unwrap_or(JsonFlags::BLADE_DEFAULT);
    let mut encoder = Encoder::new(flags, depth, limits);
    encoder.value(value, value.json_kind())?;
    Ok((
        encoder.output.text,
        limits.expansion - encoder.remaining_entries,
    ))
}

pub(crate) fn encode_js(
    value: &dyn JsonValue,
    flags: JsonFlags,
    depth: Option<i32>,
    limits: EncodingLimits<'_>,
) -> Result<(String, usize), EncodeError> {
    let required =
        flags | JsonFlags::BLADE_DEFAULT | JsonFlags::UNESCAPED_UNICODE | JsonFlags::THROW_ON_ERROR;
    let mut encoder = Encoder::new(required | JsonFlags::INVALID_UTF8_SUBSTITUTE, depth, limits);
    let kind = value.json_kind();
    let is_string = matches!(kind, JsonKind::String(_));
    if is_string && flags.contains(JsonFlags::NUMERIC_CHECK) {
        // Laravel drops the two outside bytes after numeric conversion.
        encoder.output.limit = limits.output.saturating_add(2);
    }
    encoder.value(value, kind)?;
    let encoded = encoder.output.text;
    let entries = limits.expansion - encoder.remaining_entries;
    let mut output = Sink::new(limits.output, limits.work);
    if is_string {
        let end = encoded.len().saturating_sub(1);
        let contents = encoded.get(1..end).unwrap_or_default();
        output.push('\'')?;
        output.push_str(contents)?;
        output.push('\'')?;
    } else if encoded != "[]" && encoded != "{}" && encoded.starts_with(['"', '{', '[']) {
        output.push_str("JSON.parse('")?;
        write_string(&mut output, &encoded, required, false)?;
        output.push_str("')")?;
    } else {
        return Ok((encoded, entries));
    }
    Ok((output.text, entries))
}

struct Sink<'b> {
    text: String,
    limit: usize,
    work: Option<&'b crate::engine::RenderBudget>,
    work_failed: bool,
}

impl<'b> Sink<'b> {
    fn new(limit: usize, work: Option<&'b crate::engine::RenderBudget>) -> Self {
        Self {
            text: String::new(),
            limit,
            work,
            work_failed: false,
        }
    }

    fn remaining(&self) -> usize {
        self.limit - self.text.len()
    }

    fn charge_work(&mut self, amount: usize) -> Result<(), EncodeError> {
        if let Some(budget) = self.work
            && budget.charge_work(amount).is_err()
        {
            self.work_failed = true;
            return Err(EncodeError::WorkLimit);
        }
        Ok(())
    }

    fn push_str(&mut self, text: &str) -> Result<(), EncodeError> {
        if text.len() > self.remaining() {
            return Err(EncodeError::OutputLimit);
        }
        self.charge_work(text.len())?;
        self.text.push_str(text);
        Ok(())
    }

    fn push(&mut self, ch: char) -> Result<(), EncodeError> {
        self.push_str(ch.encode_utf8(&mut [0; 4]))
    }

    fn formatted(&mut self, args: fmt::Arguments<'_>) -> Result<(), EncodeError> {
        self.write_fmt(args).map_err(|_| {
            if self.work_failed {
                EncodeError::WorkLimit
            } else {
                EncodeError::OutputLimit
            }
        })
    }
}

impl fmt::Write for Sink<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text).map_err(|_| fmt::Error)
    }
}

struct Encoder<'b> {
    flags: JsonFlags,
    max_depth: usize,
    remaining_entries: usize,
    output: Sink<'b>,
}

enum EntrySource<'a> {
    Borrowed(Entries<'a>),
    Owned(std::vec::IntoIter<(OwnedArrayKey, Box<dyn OwnedJsonNode<'a> + 'a>)>),
}

struct Container<'a> {
    entries: EntrySource<'a>,
    list: bool,
    first: bool,
    entries_reserved: bool,
}

impl<'b> Encoder<'b> {
    fn new(flags: JsonFlags, depth: Option<i32>, limits: EncodingLimits<'b>) -> Self {
        Self {
            flags,
            max_depth: depth.unwrap_or(512).try_into().unwrap_or(0),
            remaining_entries: limits.expansion,
            output: Sink::new(limits.output, limits.work),
        }
    }

    fn charge_entry(&mut self) -> Result<(), EncodeError> {
        self.output.charge_work(1)?;
        self.remaining_entries = self
            .remaining_entries
            .checked_sub(1)
            .ok_or(EncodeError::ExpansionLimit)?;
        Ok(())
    }

    fn array<'a>(&mut self, entries: Entries<'a>) -> Result<Container<'a>, EncodeError> {
        if self.flags.contains(JsonFlags::FORCE_OBJECT) {
            return Ok(Container {
                entries: EntrySource::Borrowed(entries),
                list: false,
                first: true,
                entries_reserved: false,
            });
        }
        let mut items = Vec::new();
        let mut list = true;
        for (key, value) in entries {
            self.charge_entry()?;
            // Even the shortest JSON representation needs a byte per entry.
            if items.len() >= self.output.remaining() {
                return Err(EncodeError::OutputLimit);
            }
            list &= key == ArrayKey::Integer(items.len() as i64);
            items.push((key, value));
        }
        Ok(Container {
            entries: EntrySource::Borrowed(Box::new(items.into_iter())),
            list,
            first: true,
            entries_reserved: true,
        })
    }

    fn owned_container<'a>(
        &mut self,
        force_object: bool,
        items: Vec<(OwnedArrayKey, Box<dyn OwnedJsonNode<'a> + 'a>)>,
        depth: usize,
    ) -> Result<Container<'a>, EncodeError> {
        if depth >= self.max_depth && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
            return Err(EncodeError::Depth);
        }
        let is_object = force_object || self.flags.contains(JsonFlags::FORCE_OBJECT);
        let mut list = !is_object;
        for (index, (key, _)) in items.iter().enumerate() {
            self.charge_entry()?;
            if !is_object {
                if index >= self.output.remaining() {
                    return Err(EncodeError::OutputLimit);
                }
                list &= *key == OwnedArrayKey::Integer(index as i64);
            }
        }
        self.output.push(if list { '[' } else { '{' })?;
        Ok(Container {
            entries: EntrySource::Owned(items.into_iter()),
            list,
            first: true,
            entries_reserved: true,
        })
    }

    fn write_owned_value<'a>(
        &mut self,
        value: Box<dyn OwnedJsonNode<'a> + 'a>,
        depth: usize,
    ) -> Result<Option<Container<'a>>, EncodeError> {
        let at_max_depth =
            depth >= self.max_depth && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR);
        match value.into_step(
            self.remaining_entries,
            self.output.remaining(),
            at_max_depth,
        )? {
            OwnedJsonStep::Null => {
                self.output.push_str("null")?;
                Ok(None)
            }
            OwnedJsonStep::Bool(value) => {
                self.output.push_str(if value { "true" } else { "false" })?;
                Ok(None)
            }
            OwnedJsonStep::Integer(value) => {
                self.output.formatted(format_args!("{value}"))?;
                Ok(None)
            }
            OwnedJsonStep::Unsigned(value) => {
                self.output.formatted(format_args!("{value}"))?;
                Ok(None)
            }
            OwnedJsonStep::Float(value) => self.float(value).map(|()| None),
            OwnedJsonStep::String(bytes) => self.string(&bytes, false).map(|()| None),
            OwnedJsonStep::Container {
                force_object,
                entries,
            } => self.owned_container(force_object, entries, depth).map(Some),
        }
    }

    fn write_key(&mut self, key: ArrayKey<'_>) -> Result<(), EncodeError> {
        match key {
            ArrayKey::Integer(key) => {
                self.output.formatted(format_args!("\"{key}\""))?;
            }
            ArrayKey::String(key) => self.string(key, true)?,
        }
        self.output.push(':')?;
        if self.flags.contains(JsonFlags::PRETTY_PRINT) {
            self.output.push(' ')?;
        }
        Ok(())
    }

    fn value<'a>(
        &mut self,
        value: &'a dyn JsonValue,
        kind: JsonKind<'a>,
    ) -> Result<(), EncodeError> {
        if let Some(error) = value.json_error() {
            return Err(error);
        }
        let container = if let Some(owned) =
            value.json_owned_container(self.remaining_entries, self.output.remaining())
        {
            if self.max_depth == 0 && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
                return Err(EncodeError::Depth);
            }
            let (force_object, items) = owned?;
            Some(self.owned_container(force_object, items, 0)?)
        } else {
            self.write_value(kind, 0)?
        };
        let Some(container) = container else {
            return Ok(());
        };
        let root = value.json_identity();
        let mut ancestors = HashSet::from([root]);
        let mut containers: Vec<(Option<usize>, Container<'a>)> = vec![(Some(root), container)];
        while let Some(depth) = containers.len().checked_sub(1) {
            enum Next<'a> {
                Borrowed(&'a dyn JsonValue),
                Owned(Box<dyn OwnedJsonNode<'a> + 'a>),
                Done(Option<usize>, bool, bool),
            }
            let next = {
                let (origin, frame) = &mut containers[depth];
                match &mut frame.entries {
                    EntrySource::Borrowed(entries) => match entries.next() {
                        Some((key, child)) => {
                            let reserved = frame.entries_reserved;
                            let first = frame.first;
                            let list = frame.list;
                            frame.first = false;
                            if !reserved {
                                self.charge_entry()?;
                            }
                            if !first {
                                self.output.push(',')?;
                            }
                            self.indent(depth + 1)?;
                            if !list {
                                self.write_key(key)?;
                            }
                            Next::Borrowed(child)
                        }
                        None => Next::Done(*origin, frame.first, frame.list),
                    },
                    EntrySource::Owned(entries) => match entries.next() {
                        Some((key, child)) => {
                            let reserved = frame.entries_reserved;
                            let first = frame.first;
                            let list = frame.list;
                            frame.first = false;
                            if !reserved {
                                self.charge_entry()?;
                            }
                            if !first {
                                self.output.push(',')?;
                            }
                            self.indent(depth + 1)?;
                            if !list {
                                match &key {
                                    OwnedArrayKey::Integer(n) => {
                                        self.write_key(ArrayKey::Integer(*n))?;
                                    }
                                    OwnedArrayKey::String(bytes) => {
                                        self.write_key(ArrayKey::String(bytes))?;
                                    }
                                }
                            }
                            Next::Owned(child)
                        }
                        None => Next::Done(*origin, frame.first, frame.list),
                    },
                }
            };
            match next {
                Next::Borrowed(child) => {
                    let origin = child.json_identity();
                    if ancestors.contains(&origin) {
                        if !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
                            return Err(EncodeError::Recursion);
                        }
                        self.output.push_str("null")?;
                    } else if let Some(error) = child.json_error() {
                        return Err(error);
                    } else if depth + 1 >= self.max_depth
                        && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR)
                        && child.json_owned_container(0, 0).is_some()
                    {
                        return Err(EncodeError::Depth);
                    } else if let Some(owned) =
                        child.json_owned_container(self.remaining_entries, self.output.remaining())
                    {
                        let (force_object, items) = owned?;
                        let container = self.owned_container(force_object, items, depth + 1)?;
                        ancestors.insert(origin);
                        containers.push((Some(origin), container));
                    } else if let Some(container) =
                        self.write_value(child.json_kind(), depth + 1)?
                    {
                        ancestors.insert(origin);
                        containers.push((Some(origin), container));
                    }
                }
                Next::Owned(child) => {
                    let origin = child.identity();
                    if let Some(id) = origin
                        && ancestors.contains(&id)
                    {
                        if !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
                            return Err(EncodeError::Recursion);
                        }
                        self.output.push_str("null")?;
                    } else if let Some(container) = self.write_owned_value(child, depth + 1)? {
                        if let Some(id) = origin {
                            ancestors.insert(id);
                        }
                        containers.push((origin, container));
                    }
                }
                Next::Done(origin, first, list) => {
                    if !first {
                        self.indent(depth)?;
                    }
                    self.output.push(if list { ']' } else { '}' })?;
                    if let Some(id) = origin {
                        ancestors.remove(&id);
                    }
                    containers.pop();
                }
            }
        }
        Ok(())
    }

    fn write_value<'a>(
        &mut self,
        kind: JsonKind<'a>,
        depth: usize,
    ) -> Result<Option<Container<'a>>, EncodeError> {
        if matches!(kind, JsonKind::Array(_) | JsonKind::Object(_))
            && depth >= self.max_depth
            && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR)
        {
            return Err(EncodeError::Depth);
        }
        let container = match kind {
            JsonKind::Null => {
                self.output.push_str("null")?;
                return Ok(None);
            }
            JsonKind::Bool(value) => {
                self.output.push_str(if value { "true" } else { "false" })?;
                return Ok(None);
            }
            JsonKind::Integer(value) => {
                self.output.formatted(format_args!("{value}"))?;
                return Ok(None);
            }
            JsonKind::Unsigned(value) => {
                self.output.formatted(format_args!("{value}"))?;
                return Ok(None);
            }
            JsonKind::Float(value) => return self.float(value).map(|()| None),
            JsonKind::String(value) => return self.string(value, false).map(|()| None),
            JsonKind::Array(entries) => self.array(entries)?,
            JsonKind::Object(entries) => Container {
                list: false,
                first: true,
                entries: EntrySource::Borrowed(entries),
                entries_reserved: false,
            },
        };
        self.output.push(if container.list { '[' } else { '{' })?;
        Ok(Some(container))
    }

    fn indent(&mut self, depth: usize) -> Result<(), EncodeError> {
        if self.flags.contains(JsonFlags::PRETTY_PRINT) {
            self.output.push('\n')?;
            for _ in 0..depth {
                self.output.push_str("    ")?;
            }
        }
        Ok(())
    }

    fn string(&mut self, input: &[u8], key: bool) -> Result<(), EncodeError> {
        let replacement = if self.flags.contains(JsonFlags::INVALID_UTF8_IGNORE) {
            Some('\0')
        } else if self.flags.contains(JsonFlags::INVALID_UTF8_SUBSTITUTE) {
            Some('\u{fffd}')
        } else {
            None
        };
        if (key || !self.flags.contains(JsonFlags::NUMERIC_CHECK))
            && !self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR)
            && replacement != Some('\0')
            && input.len() / 4 > self.output.remaining()
        {
            return Err(EncodeError::OutputLimit);
        }
        self.output.charge_work(input.len())?;
        let Some(text) = decode_utf8(input, replacement) else {
            if self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
                self.output.push_str(if key { "\"\"" } else { "null" })?;
                return Ok(());
            }
            return Err(EncodeError::InvalidUtf8);
        };
        if !key
            && self.flags.contains(JsonFlags::NUMERIC_CHECK)
            && let Some(number) = numeric_string(input)
        {
            return match number {
                Numeric::Integer(value) => {
                    self.output.formatted(format_args!("{value}"))?;
                    Ok(())
                }
                Numeric::Float(value) => self.float(value),
            };
        }
        write_string(&mut self.output, &text, self.flags, true)
    }

    fn float(&mut self, value: f64) -> Result<(), EncodeError> {
        if !value.is_finite() {
            if self.flags.contains(JsonFlags::PARTIAL_OUTPUT_ON_ERROR) {
                self.output.push('0')?;
                return Ok(());
            }
            return Err(EncodeError::NonFiniteFloat);
        }
        let shortest = format!("{value:e}");
        let (mantissa, _) = shortest.split_once('e').unwrap_or((&shortest, "0"));
        let fraction_digits = mantissa
            .split_once('.')
            .map_or(0, |(_, fraction)| fraction.len());
        // Rust's shortest formatter rounds midpoint ties up. Formatting to the
        // same precision rounds ties to even, which is what PHP's JSON encoder uses.
        let rounded = format!("{value:.fraction_digits$e}");
        let (mantissa, exponent) = rounded.split_once('e').unwrap_or((&rounded, "0"));
        let exponent = exponent.parse::<i32>().unwrap_or(0);
        if !(-4..17).contains(&exponent) {
            self.output.push_str(mantissa)?;
            if fraction_digits == 0 {
                self.output.push_str(".0")?;
            }
            self.output.formatted(format_args!("e{exponent:+}"))?;
        } else {
            self.decimal(mantissa, exponent)?;
        }
        Ok(())
    }

    fn decimal(&mut self, mantissa: &str, exponent: i32) -> Result<(), EncodeError> {
        let mantissa = match mantissa.strip_prefix('-') {
            Some(mantissa) => {
                self.output.push('-')?;
                mantissa
            }
            None => mantissa,
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if exponent < 0 {
            self.output.push_str("0.")?;
            for _ in 0..(-exponent - 1) {
                self.output.push('0')?;
            }
            self.output.push_str(whole)?;
            self.output.push_str(fraction)?;
        } else {
            let places = exponent as usize;
            self.output.push_str(whole)?;
            if places < fraction.len() {
                let (integer, decimals) = fraction.split_at(places);
                self.output.push_str(integer)?;
                self.output.push('.')?;
                self.output.push_str(decimals)?;
            } else {
                self.output.push_str(fraction)?;
                for _ in fraction.len()..places {
                    self.output.push('0')?;
                }
                if self.flags.contains(JsonFlags::PRESERVE_ZERO_FRACTION) {
                    self.output.push_str(".0")?;
                }
            }
        }
        Ok(())
    }
}

enum Numeric {
    Integer(i64),
    Float(f64),
}

fn numeric_string(input: &[u8]) -> Option<Numeric> {
    let text = std::str::from_utf8(input)
        .ok()?
        .trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    if let Ok(value) = text.parse::<i64>() {
        return Some(Numeric::Integer(value));
    }
    let value = text.parse::<f64>().ok()?;
    value.is_finite().then_some(Numeric::Float(value))
}

fn write_string(
    output: &mut Sink<'_>,
    text: &str,
    flags: JsonFlags,
    quotes: bool,
) -> Result<(), EncodeError> {
    if quotes {
        output.push('"')?;
    }
    for ch in text.chars() {
        let escaped = match ch {
            '"' if flags.contains(JsonFlags::HEX_QUOT) => "\\u0022",
            '"' => "\\\"",
            '\\' => "\\\\",
            '/' if !flags.contains(JsonFlags::UNESCAPED_SLASHES) => "\\/",
            '<' if flags.contains(JsonFlags::HEX_TAG) => "\\u003C",
            '>' if flags.contains(JsonFlags::HEX_TAG) => "\\u003E",
            '&' if flags.contains(JsonFlags::HEX_AMP) => "\\u0026",
            '\'' if flags.contains(JsonFlags::HEX_APOS) => "\\u0027",
            '\u{8}' => "\\b",
            '\u{c}' => "\\f",
            '\t' => "\\t",
            '\n' => "\\n",
            '\r' => "\\r",
            '\0'..='\u{1f}' => {
                output.formatted(format_args!("\\u{:04x}", ch as u32))?;
                continue;
            }
            _ if !ch.is_ascii()
                && (!flags.contains(JsonFlags::UNESCAPED_UNICODE)
                    || (matches!(ch, '\u{2028}' | '\u{2029}')
                        && !flags.contains(JsonFlags::UNESCAPED_LINE_TERMINATORS))) =>
            {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    output.formatted(format_args!("\\u{unit:04x}"))?;
                }
                continue;
            }
            _ => {
                output.push(ch)?;
                continue;
            }
        };
        output.push_str(escaped)?;
    }
    if quotes {
        output.push('"')?;
    }
    Ok(())
}
