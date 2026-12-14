//! Blade's insertion-ordered component attribute bag.
//!
//! The merge and rendering rules follow Laravel's MIT-licensed
//! `Illuminate\View\ComponentAttributeBag` and `AppendableAttributeValue`.
//!
//! ```
//! use oxblade::attributes::{AttributeBag, AttributeValue, Attributes, CssEntry};
//!
//! let mut supplied = Attributes::new();
//! supplied.insert("class".into(), AttributeValue::from("featured"));
//! supplied.insert("data-id".into(), AttributeValue::from("42"));
//! supplied.insert("type".into(), AttributeValue::from("submit"));
//!
//! let bag = AttributeBag::new(supplied)
//!     .class(&[CssEntry::Always("btn"), CssEntry::If("btn-primary", true)])?
//!     .except(&["type"]);
//!
//! assert_eq!(bag.to_html()?, r#"class="btn btn-primary featured" data-id="42""#);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::error::LimitDiagnostic;
use std::{borrow::Cow, fmt, ops::Index};

use indexmap::IndexMap;

use crate::encode::{ArrayKey, Entries, JsonKind, JsonValue, e};

/// The raw attributes in insertion order.
pub type Attributes = IndexMap<String, AttributeValue>;

/// Values accepted by the attribute bag.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum AttributeValue {
    /// An absent value, omitted from HTML.
    #[default]
    Null,
    /// A Boolean attribute.
    Bool(bool),
    /// An integer.
    Integer(i64),
    /// A floating-point number.
    Float(f64),
    /// Plain text, with escaping determined by the entry path.
    Text(String),
    /// Trusted HTML, corresponding to Laravel's `Htmlable`.
    Html(String),
    /// An object with an untrusted string representation.
    Stringable(String),
    /// An object implementing Laravel's escape-on-cast contract.
    Escapable {
        /// The unescaped string representation.
        text: String,
        /// Whether the string representation is escaped on display.
        escape: bool,
    },
    /// Structured data. Access and filtering preserve it, and HTML rendering rejects it.
    Array(Attributes),
    /// A default that prepends to the supplied value on merge.
    Prepended(Box<AttributeValue>),
}

impl From<&str> for AttributeValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for AttributeValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl AttributeValue {
    pub(crate) fn depth_within(&self, remaining: usize) -> bool {
        match self {
            Self::Array(values) => {
                remaining > 0
                    && values
                        .values()
                        .all(|value| value.depth_within(remaining - 1))
            }
            Self::Prepended(value) => remaining > 0 && value.depth_within(remaining - 1),
            _ => true,
        }
    }

    fn php_string(&self) -> Result<Cow<'_, str>, AttributeError> {
        Ok(match self {
            Self::Text(text) | Self::Html(text) | Self::Stringable(text) => Cow::Borrowed(text),
            Self::Escapable { text, escape: true } => Cow::Owned(e(text)),
            Self::Escapable {
                text,
                escape: false,
            } => Cow::Borrowed(text),
            Self::Null | Self::Bool(false) => Cow::Borrowed(""),
            Self::Bool(true) => Cow::Borrowed("1"),
            Self::Integer(number) => Cow::Owned(number.to_string()),
            Self::Float(number) => Cow::Owned(php_float(*number)),
            Self::Prepended(value) => value.php_string()?,
            Self::Array(_) => return Err(AttributeError::ArrayAsText),
        })
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Null | Self::Bool(false) | Self::Integer(0) => false,
            Self::Float(value) => *value != 0.0,
            Self::Text(value) => !matches!(value.as_str(), "" | "0"),
            Self::Array(values) => !values.is_empty(),
            _ => true,
        }
    }

    fn escape_default(&self, escape: bool) -> Result<Self, AttributeError> {
        Ok(match self {
            Self::Text(_) | Self::Integer(_) | Self::Float(_) | Self::Array(_) if escape => {
                Self::Text(e(&self.php_string()?))
            }
            value => value.clone(),
        })
    }
}

/// A value that cannot be printed as an HTML attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttributeError {
    /// Arrays have no scalar representation in HTML attributes.
    ArrayAsText,
    /// A name contains a character that cannot appear in HTML attribute syntax.
    InvalidName,
    /// Rendering these attributes would exceed the available HTML bytes.
    OutputLimit,
}

impl fmt::Display for AttributeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ArrayAsText => "an array cannot be printed as an HTML attribute",
            Self::InvalidName => "invalid attribute name",
            Self::OutputLimit => LimitDiagnostic::AttributeOutput.message(),
        })
    }
}

impl std::error::Error for AttributeError {}

/// One item in a Blade class or style list.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum CssEntry<'a> {
    /// Always include the given class or declaration.
    Always(&'a str),
    /// Include the given class or declaration if the condition holds.
    If(&'a str, bool),
}

/// An ordered collection of attributes supplied to a component or slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttributeBag {
    attributes: Attributes,
}

impl Drop for AttributeBag {
    fn drop(&mut self) {
        if self.attributes.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for (_, value) in std::mem::take(&mut self.attributes) {
            match value {
                AttributeValue::Array(values) => pending.extend(values.into_values()),
                AttributeValue::Prepended(value) => pending.push(*value),
                _ => {}
            }
        }
        while let Some(value) = pending.pop() {
            match value {
                AttributeValue::Array(values) => pending.extend(values.into_values()),
                AttributeValue::Prepended(value) => pending.push(*value),
                _ => {}
            }
        }
    }
}

impl AttributeBag {
    pub(crate) fn depth_within(&self, remaining: usize) -> bool {
        self.attributes
            .values()
            .all(|value| value.depth_within(remaining))
    }

    pub(crate) fn check_data_depth(&mut self) -> crate::error::Result<()> {
        if self.depth_within(crate::value::MAX_OWNED_DATA_DEPTH) {
            return Ok(());
        }
        let mut pending = std::mem::take(&mut self.attributes)
            .into_values()
            .collect::<Vec<_>>();
        while let Some(value) = pending.pop() {
            match value {
                AttributeValue::Array(values) => pending.extend(values.into_values()),
                AttributeValue::Prepended(value) => pending.push(*value),
                _ => {}
            }
        }
        Err(crate::library::data_depth_error())
    }

    /// Create a bag from raw attributes. Each value retains its current escaping.
    pub fn new(attributes: Attributes) -> Self {
        Self { attributes }
    }

    /// The raw attributes, including null values and omitted Boolean attributes.
    pub fn all(&self) -> &Attributes {
        &self.attributes
    }

    /// Return the raw attributes for the requested keys in their original order.
    pub fn all_for(&self, keys: &[&str]) -> Attributes {
        std::mem::take(&mut self.only(keys).attributes)
    }

    /// The first value, if the first entry exists and is non-null.
    pub fn first(&self) -> Option<&AttributeValue> {
        self.attributes
            .first()
            .map(|(_, value)| value)
            .filter(|value| !matches!(value, AttributeValue::Null))
    }

    /// Look up an exact key. Null values take the default path, as in Laravel.
    pub fn get(&self, key: &str) -> Option<&AttributeValue> {
        self.attributes
            .get(key)
            .filter(|value| !matches!(value, AttributeValue::Null))
    }

    /// Find a value or lazily compute a fallback.
    pub fn get_or_else(
        &self,
        key: &str,
        default: impl FnOnce() -> AttributeValue,
    ) -> AttributeValue {
        self.get(key).cloned().unwrap_or_else(default)
    }

    /// Retrieve the first value or lazily compute a fallback.
    pub fn first_or_else(&self, default: impl FnOnce() -> AttributeValue) -> AttributeValue {
        self.first().cloned().unwrap_or_else(default)
    }

    /// Retain the requested keys, in bag order.
    pub fn only(&self, keys: &[&str]) -> Self {
        self.filter(|_, key| keys.contains(&key))
    }

    /// Exclude the requested keys. Dotted names can also remove nested array entries.
    pub fn except(&self, keys: &[&str]) -> Self {
        let mut attributes = self.attributes.clone();
        for key in keys {
            remove_path(&mut attributes, key);
        }
        Self::new(attributes)
    }

    /// Retain entries whose value and key pass the callback.
    pub fn filter(&self, mut predicate: impl FnMut(&AttributeValue, &str) -> bool) -> Self {
        Self::new(
            self.attributes
                .iter()
                .filter(|(key, value)| predicate(value, key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    /// Retain keys that begin with any nonempty prefix.
    pub fn where_starts_with(&self, prefixes: &[&str]) -> Self {
        self.filter(|_, key| starts_with(key, prefixes))
    }

    /// Retain keys that begin with none of the nonempty prefixes.
    pub fn where_doesnt_start_with(&self, prefixes: &[&str]) -> Self {
        self.filter(|_, key| !starts_with(key, prefixes))
    }

    /// Alias for `where_starts_with`.
    pub fn that_start_with(&self, prefixes: &[&str]) -> Self {
        self.where_starts_with(prefixes)
    }

    /// Expand template-facing prop names to include the name and Laravel's kebab-case spelling.
    pub fn extract_prop_names(names: &[&str]) -> Vec<String> {
        names
            .iter()
            .flat_map(|name| [(*name).to_owned(), kebab(name)])
            .collect()
    }

    /// Retain prop attributes by their declared or kebab-case name.
    pub fn only_props(&self, names: &[&str]) -> Self {
        let props = Self::extract_prop_names(names);
        self.filter(|_, key| props.iter().any(|prop| prop == key))
    }

    /// Exclude prop attributes by their declared or kebab-case name.
    pub fn except_props(&self, names: &[&str]) -> Self {
        let props = Self::extract_prop_names(names);
        self.except(&props.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Whether all keys exist, including keys with null values and nested array paths.
    pub fn has(&self, keys: &[&str]) -> bool {
        keys.iter().all(|key| has_path(&self.attributes, key))
    }

    /// Whether any key exists, including keys with null values and nested array paths.
    pub fn has_any(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| has_path(&self.attributes, key))
    }

    /// Whether at least one of the requested keys is missing.
    pub fn missing(&self, keys: &[&str]) -> bool {
        !self.has(keys)
    }

    /// Apply a transformation when the Boolean condition holds.
    ///
    /// The result can be a bag or a caller's runtime value that can also hold the fallback bag.
    pub fn when<T: From<Self>>(
        &self,
        condition: bool,
        callback: impl FnOnce(&Self, bool) -> Option<T>,
    ) -> T {
        self.when_else(condition, callback, |_, _| None)
    }

    /// Apply a transformation when the Boolean condition is false.
    pub fn unless<T: From<Self>>(
        &self,
        condition: bool,
        callback: impl FnOnce(&Self, bool) -> Option<T>,
    ) -> T {
        self.unless_else(condition, callback, |_, _| None)
    }

    /// Apply either branch, falling back to the original bag if the selected callback returns null.
    pub fn when_else<T: From<Self>>(
        &self,
        condition: bool,
        callback: impl FnOnce(&Self, bool) -> Option<T>,
        default: impl FnOnce(&Self, bool) -> Option<T>,
    ) -> T {
        let result = if condition {
            callback(self, condition)
        } else {
            default(self, condition)
        };
        result.unwrap_or_else(|| self.clone().into())
    }

    /// Apply either branch, running the main callback when the condition is false.
    pub fn unless_else<T: From<Self>>(
        &self,
        condition: bool,
        callback: impl FnOnce(&Self, bool) -> Option<T>,
        default: impl FnOnce(&Self, bool) -> Option<T>,
    ) -> T {
        self.when_else(condition, default, callback)
    }

    /// Construct a default value which appends the provided attribute after the default.
    pub fn prepends(&self, value: impl Into<AttributeValue>) -> AttributeValue {
        match value.into() {
            value @ AttributeValue::Prepended(_) => value,
            value => AttributeValue::Prepended(Box::new(value)),
        }
    }

    /// Merge a class list through the same escaped-default path as `merge`.
    pub fn class(&self, entries: &[CssEntry<'_>]) -> Result<Self, AttributeError> {
        self.merge_css("class", entries)
    }

    /// Merge a style list, finishing each style with a semicolon.
    pub fn style(&self, entries: &[CssEntry<'_>]) -> Result<Self, AttributeError> {
        self.merge_css("style", entries)
    }

    fn merge_css(&self, key: &str, entries: &[CssEntry<'_>]) -> Result<Self, AttributeError> {
        let parts: Vec<_> = entries
            .iter()
            .filter_map(|entry| match entry {
                CssEntry::If(_, false) => None,
                CssEntry::Always(text) | CssEntry::If(text, true) if key == "style" => {
                    Some(finish_style(text))
                }
                CssEntry::Always(text) | CssEntry::If(text, true) => Some(Cow::Borrowed(*text)),
            })
            .collect();
        self.merge(&[(key.to_owned(), parts.join(" ").into())].into(), true)
    }

    /// Add defaults in their supplied order, optionally escaping them. Class, style and
    /// prepended defaults are joined with supplied values rather than being replaced.
    pub fn merge(&self, defaults: &Attributes, escape: bool) -> Result<Self, AttributeError> {
        let defaults: Attributes = defaults
            .iter()
            .map(|(key, value)| {
                validate_name(key)?;
                let value = match value {
                    AttributeValue::Prepended(value) => {
                        AttributeValue::Prepended(Box::new(value.escape_default(escape)?))
                    }
                    value => value.escape_default(escape)?,
                };
                Ok((key.clone(), value))
            })
            .collect::<Result<_, AttributeError>>()?;
        let (appendable, ordinary): (Vec<_>, Vec<_>) =
            self.attributes.iter().partition(|(key, _)| {
                matches!(key.as_str(), "class" | "style")
                    || matches!(defaults.get(*key), Some(AttributeValue::Prepended(_)))
            });
        let mut result = Attributes::with_capacity(defaults.len() + self.attributes.len());
        let mut next_index = 0;
        for (key, value) in &defaults {
            insert_merged(&mut result, key, value.clone(), &mut next_index);
        }
        for (key, value) in appendable {
            let default = match defaults.get(key) {
                Some(AttributeValue::Prepended(value)) => value.as_ref().clone(),
                Some(value) => value.clone(),
                None => AttributeValue::Null,
            };
            let merged = append_attribute(key, &default, value)?;
            insert_merged(&mut result, key, merged.into(), &mut next_index);
        }
        for (key, value) in ordinary {
            insert_merged(&mut result, key, value.clone(), &mut next_index);
        }
        Ok(Self::new(result))
    }

    pub(crate) fn forward_recording(
        &self,
        parent: &Self,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<(Self, std::collections::BTreeSet<String>)> {
        parent.merge_recording(&self.attributes, false, budget)
    }

    fn merge_recording(
        &self,
        defaults: &Attributes,
        escape: bool,
        budget: &crate::engine::RenderBudget,
    ) -> crate::error::Result<(Self, std::collections::BTreeSet<String>)> {
        let fault_attr = |error: AttributeError| crate::library::fault(error.to_string());
        let defaults: Attributes = defaults
            .iter()
            .map(|(key, value)| {
                validate_name(key).map_err(fault_attr)?;
                let value = match value {
                    AttributeValue::Prepended(value) => AttributeValue::Prepended(Box::new(
                        value.escape_default(escape).map_err(fault_attr)?,
                    )),
                    value => value.escape_default(escape).map_err(fault_attr)?,
                };
                Ok((key.clone(), value))
            })
            .collect::<crate::error::Result<_>>()?;
        let (appendable, ordinary): (Vec<_>, Vec<_>) =
            self.attributes.iter().partition(|(key, _)| {
                matches!(key.as_str(), "class" | "style")
                    || matches!(defaults.get(*key), Some(AttributeValue::Prepended(_)))
            });
        let mut result = Attributes::with_capacity(defaults.len() + self.attributes.len());
        let mut next_index = 0;
        for (key, value) in &defaults {
            insert_merged(&mut result, key, value.clone(), &mut next_index);
        }
        let mut recorded = std::collections::BTreeSet::new();
        let log_factor =
            (usize::BITS - self.attributes.len().max(1).leading_zeros()).max(1) as usize;
        let mut record_key = |key: &str| -> crate::error::Result<()> {
            let cost = log_factor.saturating_mul(1usize.saturating_add(key.len()));
            budget.charge_work(cost)?;
            recorded.insert(key.to_owned());
            Ok(())
        };
        for (key, value) in appendable {
            let default = match defaults.get(key) {
                Some(AttributeValue::Prepended(value)) => value.as_ref().clone(),
                Some(value) => value.clone(),
                None => AttributeValue::Null,
            };
            let merged = append_attribute(key, &default, value).map_err(fault_attr)?;
            let inserted = insert_merged(&mut result, key, merged.into(), &mut next_index);
            record_key(inserted)?;
        }
        for (key, value) in ordinary {
            let inserted = insert_merged(&mut result, key, value.clone(), &mut next_index);
            record_key(inserted)?;
        }
        Ok((Self::new(result), recorded))
    }

    /// Insert a compiler literal. An interpolated literal must already contain escaped echoes.
    /// The literal fragments and the rendered echoes retain their exact bytes here.
    pub fn insert_literal(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.attributes
            .insert(name.into(), AttributeValue::Text(value.into()));
    }

    /// Insert a bound attribute, applying Laravel's `sanitizeComponentAttribute` rules.
    pub fn insert_bound(&mut self, name: impl Into<String>, value: impl Into<AttributeValue>) {
        self.attributes
            .insert(name.into(), sanitize_component_attribute(value.into()));
    }

    /// Forward a parent bag. Local attributes act as its unescaped defaults.
    pub fn forward(&self, parent: &Self) -> Result<Self, AttributeError> {
        parent.merge(&self.attributes, false)
    }

    /// Read the underlying attributes, including omitted values.
    pub fn get_attributes(&self) -> &Attributes {
        self.all()
    }

    /// Replace the raw attributes without escaping them.
    pub fn set_attributes(&mut self, attributes: Attributes) {
        self.attributes = attributes;
    }

    /// Whether an offset is set and non-null, following PHP's `isset`.
    pub fn offset_exists(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Access a non-null value by its exact key.
    pub fn offset_get(&self, key: &str) -> Option<&AttributeValue> {
        self.get(key)
    }

    /// Set an offset without sanitizing the value.
    pub fn offset_set(&mut self, key: impl Into<String>, value: impl Into<AttributeValue>) {
        self.attributes.insert(key.into(), value.into());
    }

    /// Remove an offset, preserving the order of the remaining entries.
    pub fn offset_unset(&mut self, key: &str) {
        self.attributes.shift_remove(key);
    }

    /// Iterate over the raw values in insertion order.
    pub fn get_iterator(&self) -> indexmap::map::Iter<'_, String, AttributeValue> {
        self.attributes.iter()
    }

    /// Return the raw map as a serialization input.
    pub fn json_serialize(&self) -> &Attributes {
        self.all()
    }

    /// Return the raw attributes as an ordered map.
    pub fn to_array(&self) -> Attributes {
        self.attributes.clone()
    }

    /// Merge escaped defaults and render the result, as when a Blade bag is called.
    pub fn invoke(&self, defaults: &Attributes) -> Result<String, AttributeError> {
        self.merge(defaults, true)?.to_html()
    }

    /// Whether the bag renders to an empty string.
    pub fn is_empty(&self) -> Result<bool, AttributeError> {
        Ok(self.to_html()?.is_empty())
    }

    /// Whether the bag renders any HTML attributes.
    pub fn is_not_empty(&self) -> Result<bool, AttributeError> {
        Ok(!self.is_empty()?)
    }

    /// Render the attributes using HTML encoding, preserving existing entities.
    pub fn to_html(&self) -> Result<String, AttributeError> {
        self.to_html_bounded(usize::MAX)
    }

    pub(crate) fn to_html_bounded(&self, max_bytes: usize) -> Result<String, AttributeError> {
        let mut html = String::new();
        let mut first = true;
        let mut push = |text: &str| {
            if text.len() > max_bytes.saturating_sub(html.len()) {
                return Err(AttributeError::OutputLimit);
            }
            html.push_str(text);
            Ok(())
        };
        for (key, value) in &self.attributes {
            validate_name(key)?;
            let text = match value {
                AttributeValue::Null | AttributeValue::Bool(false) => continue,
                AttributeValue::Bool(true) if key == "x-data" || key.starts_with("wire:") => {
                    Cow::Borrowed("")
                }
                AttributeValue::Bool(true) => Cow::Borrowed(key.as_str()),
                value => value.php_string()?,
            };
            if !first {
                push(" ")?;
            }
            first = false;
            push(key)?;
            push("=\"")?;
            crate::encode::escape_attribute_parts(php_trim(&text), &mut push)?;
            push("\"")?;
        }
        Ok(html)
    }

    pub(crate) fn to_html_metered(
        &self,
        max_bytes: usize,
        max_entries: usize,
        budget: Option<&crate::engine::RenderBudget>,
    ) -> crate::error::Result<String> {
        if !self.depth_within(crate::value::MAX_OWNED_DATA_DEPTH) {
            return Err(crate::value::owned_data_depth_error());
        }
        if self.attributes.len() > max_entries {
            return Err(crate::value::expansion_error());
        }
        let mut html = String::new();
        let mut first = true;
        let mut push = |text: &str| {
            if text.len() > max_bytes.saturating_sub(html.len()) {
                return Err(AttributeError::OutputLimit);
            }
            html.push_str(text);
            Ok(())
        };
        for (key, value) in &self.attributes {
            if matches!(value, AttributeValue::Null | AttributeValue::Bool(false)) {
                if let Some(budget) = budget {
                    budget.charge_work(1 + key.len())?;
                }
                validate_name(key).map_err(|error| crate::library::fault(error.to_string()))?;
                continue;
            }
            validate_name(key).map_err(|error| crate::library::fault(error.to_string()))?;
            let text = match value {
                AttributeValue::Bool(true) if key == "x-data" || key.starts_with("wire:") => {
                    Cow::Borrowed("")
                }
                AttributeValue::Bool(true) => Cow::Borrowed(key.as_str()),
                value => value
                    .php_string()
                    .map_err(|error| crate::library::fault(error.to_string()))?,
            };
            let mut write_entry = || -> Result<(), AttributeError> {
                if !first {
                    push(" ")?;
                }
                first = false;
                push(key)?;
                push("=\"")?;
                crate::encode::escape_attribute_parts(php_trim(&text), &mut push)?;
                push("\"")?;
                Ok(())
            };
            write_entry().map_err(|error| {
                if error == AttributeError::OutputLimit {
                    LimitDiagnostic::AttributeOutput.error(None)
                } else {
                    crate::library::fault(error.to_string())
                }
            })?;
        }
        Ok(html)
    }

    pub(crate) fn meter(
        &self,
        remaining_depth: usize,
        remaining_expansion: &mut usize,
        remaining_bytes: Option<&mut usize>,
        budget: Option<&crate::engine::RenderBudget>,
        charge_strings: bool,
    ) -> crate::error::Result<()> {
        meter_attributes(
            &self.attributes,
            remaining_depth,
            remaining_expansion,
            remaining_bytes,
            budget,
            charge_strings,
        )
    }
}

#[cfg(feature = "check")]
pub(crate) fn render_single_entry(
    key: &str,
    value: &AttributeValue,
    max_bytes: usize,
    budget: &crate::engine::RenderBudget,
) -> crate::error::Result<String> {
    budget.charge_work(1usize.saturating_add(key.len()))?;
    validate_name(key).map_err(|error| crate::library::fault(error.to_string()))?;
    if matches!(value, AttributeValue::Null | AttributeValue::Bool(false)) {
        return Ok(String::new());
    }
    let mut html = String::new();
    let mut push = |part: &str| -> crate::error::Result<()> {
        if part.len() > max_bytes.saturating_sub(html.len()) {
            return Err(LimitDiagnostic::AttributeOutput.error(None));
        }
        budget.charge_work(part.len())?;
        html.push_str(part);
        Ok(())
    };
    if matches!(value, AttributeValue::Bool(true)) {
        let text = if key == "x-data" || key.starts_with("wire:") {
            ""
        } else {
            key
        };
        push(key)?;
        push("=\"")?;
        crate::encode::escape_attribute_parts(php_trim(text), &mut push)?;
        push("\"")?;
        return Ok(html);
    }
    let mut current = value;
    let mut remaining_depth = crate::value::MAX_OWNED_DATA_DEPTH;
    while let AttributeValue::Prepended(inner) = current {
        remaining_depth = remaining_depth
            .checked_sub(1)
            .ok_or_else(crate::value::owned_data_depth_error)?;
        budget.charge_work(1)?;
        current = inner;
    }
    match current {
        AttributeValue::Array(_) => {
            return Err(crate::library::fault(
                AttributeError::ArrayAsText.to_string(),
            ));
        }
        AttributeValue::Escapable { text, escape: true } => {
            budget.charge_work(text.len())?;
            push(key)?;
            push("=\"")?;
            crate::encode::escape_parts(php_trim(text), true, &mut push)?;
            push("\"")?;
            return Ok(html);
        }
        AttributeValue::Text(text)
        | AttributeValue::Html(text)
        | AttributeValue::Stringable(text)
        | AttributeValue::Escapable {
            text,
            escape: false,
        } => {
            budget.charge_work(text.len())?;
            push(key)?;
            push("=\"")?;
            crate::encode::escape_attribute_parts(php_trim(text), &mut push)?;
            push("\"")?;
            return Ok(html);
        }
        AttributeValue::Null
        | AttributeValue::Bool(_)
        | AttributeValue::Integer(_)
        | AttributeValue::Float(_)
        | AttributeValue::Prepended(_) => {}
    }
    let text = current
        .php_string()
        .map_err(|error| crate::library::fault(error.to_string()))?;
    push(key)?;
    push("=\"")?;
    crate::encode::escape_attribute_parts(php_trim(&text), &mut push)?;
    push("\"")?;
    Ok(html)
}

pub(crate) fn meter_attributes(
    attributes: &Attributes,
    remaining_depth: usize,
    remaining_expansion: &mut usize,
    mut remaining_bytes: Option<&mut usize>,
    budget: Option<&crate::engine::RenderBudget>,
    charge_strings: bool,
) -> crate::error::Result<()> {
    *remaining_expansion = remaining_expansion
        .checked_sub(attributes.len())
        .ok_or_else(crate::value::expansion_error)?;
    for (key, value) in attributes {
        if let Some(budget) = budget {
            let cost = 1usize.saturating_add(if charge_strings { key.len() } else { 0 });
            budget.charge_work(cost)?;
        }
        if let Some(bytes) = remaining_bytes.as_deref_mut() {
            *bytes = bytes
                .checked_sub(key.len())
                .ok_or_else(|| LimitDiagnostic::TextOutput.error(None))?;
        }
        meter_attribute_value(
            value,
            remaining_depth,
            remaining_expansion,
            remaining_bytes.as_deref_mut(),
            budget,
            charge_strings,
        )?;
    }
    Ok(())
}

pub(crate) fn meter_attribute_value(
    value: &AttributeValue,
    remaining_depth: usize,
    remaining_expansion: &mut usize,
    mut remaining_bytes: Option<&mut usize>,
    budget: Option<&crate::engine::RenderBudget>,
    charge_strings: bool,
) -> crate::error::Result<()> {
    match value {
        AttributeValue::Null
        | AttributeValue::Bool(_)
        | AttributeValue::Integer(_)
        | AttributeValue::Float(_) => Ok(()),
        AttributeValue::Text(text)
        | AttributeValue::Html(text)
        | AttributeValue::Stringable(text)
        | AttributeValue::Escapable { text, .. } => {
            if charge_strings && let Some(budget) = budget {
                budget.charge_work(text.len())?;
            }
            if let Some(bytes) = remaining_bytes.as_deref_mut() {
                *bytes = bytes
                    .checked_sub(text.len())
                    .ok_or_else(|| LimitDiagnostic::TextOutput.error(None))?;
            }
            Ok(())
        }
        AttributeValue::Prepended(inner) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(crate::value::owned_data_depth_error)?;
            if let Some(budget) = budget {
                budget.charge_work(1)?;
            }
            meter_attribute_value(
                inner,
                next_depth,
                remaining_expansion,
                remaining_bytes,
                budget,
                charge_strings,
            )
        }
        AttributeValue::Array(nested) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(crate::value::owned_data_depth_error)?;
            if let Some(budget) = budget {
                budget.charge_work(1)?;
            }
            meter_attributes(
                nested,
                next_depth,
                remaining_expansion,
                remaining_bytes,
                budget,
                charge_strings,
            )
        }
    }
}

impl Index<&str> for AttributeBag {
    type Output = AttributeValue;

    fn index(&self, key: &str) -> &Self::Output {
        self.get(key).unwrap_or(&AttributeValue::Null)
    }
}

impl<'a> IntoIterator for &'a AttributeBag {
    type Item = (&'a String, &'a AttributeValue);
    type IntoIter = indexmap::map::Iter<'a, String, AttributeValue>;

    fn into_iter(self) -> Self::IntoIter {
        self.get_iterator()
    }
}

impl JsonValue for AttributeValue {
    fn json_kind(&self) -> JsonKind<'_> {
        match self {
            Self::Null => JsonKind::Null,
            Self::Bool(value) => JsonKind::Bool(*value),
            Self::Integer(value) => JsonKind::Integer(*value),
            Self::Float(value) => JsonKind::Float(*value),
            Self::Text(value) => JsonKind::String(value.as_bytes()),
            Self::Html(_) | Self::Stringable(_) | Self::Escapable { .. } => {
                JsonKind::Object(Box::new(std::iter::empty()))
            }
            Self::Array(values) => JsonKind::Array(json_entries(values)),
            Self::Prepended(value) => JsonKind::Object(Box::new(std::iter::once((
                ArrayKey::from("value"),
                value.as_ref() as &dyn JsonValue,
            )))),
        }
    }
}

impl JsonValue for AttributeBag {
    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Array(json_entries(&self.attributes))
    }
}

fn json_entries(values: &Attributes) -> Entries<'_> {
    Box::new(values.iter().map(|(key, value)| {
        let key = integer_key(key).map_or_else(|| ArrayKey::from(key.as_str()), ArrayKey::Integer);
        (key, value as &dyn JsonValue)
    }))
}

/// Escape plain bound text and untrusted stringable objects. Trusted HTML is
/// converted to text as-is. Escape-on-cast objects are marked for later escaping.
/// Other bound values retain their original representation.
pub fn sanitize_component_attribute(value: AttributeValue) -> AttributeValue {
    match value {
        AttributeValue::Text(text) | AttributeValue::Stringable(text) => {
            AttributeValue::Text(e(&text))
        }
        AttributeValue::Html(text) => AttributeValue::Text(text),
        AttributeValue::Escapable { text, .. } => AttributeValue::Escapable { text, escape: true },
        AttributeValue::Prepended(value) => {
            AttributeValue::Prepended(Box::new(sanitize_component_attribute(*value)))
        }
        value => value,
    }
}

pub(crate) fn validate_name(name: &str) -> Result<(), AttributeError> {
    if name.is_empty()
        || name.bytes().any(|byte| {
            byte.is_ascii_control() || byte.is_ascii_whitespace() || b"/=\"'<>".contains(&byte)
        })
    {
        return Err(AttributeError::InvalidName);
    }
    Ok(())
}

fn append_attribute(
    key: &str,
    default: &AttributeValue,
    value: &AttributeValue,
) -> Result<String, AttributeError> {
    let default = match default {
        AttributeValue::Text(text) if key == "style" && !text.is_empty() => {
            Some(finish_style(text))
        }
        value if value.truthy() => Some(value.php_string()?),
        _ => None,
    };
    let value = if key == "style" {
        Some(Cow::Owned(finish_style(&value.php_string()?).into_owned()))
    } else if value.truthy() {
        Some(value.php_string()?)
    } else {
        None
    };
    Ok(match (default, value) {
        (Some(default), Some(value)) if default != value => format!("{default} {value}"),
        (Some(text), _) | (_, Some(text)) => text.into_owned(),
        (None, None) => String::new(),
    })
}

fn finish_style(value: &str) -> Cow<'_, str> {
    if value.ends_with(';') && !value.ends_with(";;") {
        Cow::Borrowed(value)
    } else {
        Cow::Owned(format!("{};", value.trim_end_matches(';')))
    }
}

fn php_trim(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\n', '\r', '\0', '\u{b}'])
}

fn starts_with(key: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|prefix| !prefix.is_empty() && key.starts_with(prefix))
}

fn has_path(attributes: &Attributes, key: &str) -> bool {
    if attributes.contains_key(key) {
        return true;
    }
    let mut segments = key.split('.').peekable();
    let mut current = attributes;
    while let Some(segment) = segments.next() {
        match current.get(segment) {
            Some(_) if segments.peek().is_none() => return true,
            Some(AttributeValue::Array(values)) => current = values,
            _ => return false,
        }
    }
    false
}

fn remove_path(attributes: &mut Attributes, key: &str) {
    if attributes.shift_remove(key).is_some() {
        return;
    }
    let mut segments = key.split('.').peekable();
    let mut current = attributes;
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            current.shift_remove(segment);
            return;
        }
        match current.get_mut(segment) {
            Some(AttributeValue::Array(values)) => current = values,
            _ => return,
        }
    }
}

fn insert_merged<'a>(
    attributes: &'a mut Attributes,
    key: &str,
    value: AttributeValue,
    next_index: &mut usize,
) -> &'a str {
    let key = if integer_key(key).is_some() {
        let key = next_index.to_string();
        *next_index += 1;
        key
    } else {
        key.to_owned()
    };
    let (index, _) = attributes.insert_full(key, value);
    attributes
        .get_index(index)
        .map_or("", |(inserted, _)| inserted.as_str())
}

/// Whether Laravel treats this string key as positional in a CSS class or style list.
///
/// Uses the PHP `is_numeric` grammar: optional surrounding ASCII whitespace, an
/// optional sign, a decimal mantissa with at least one ASCII digit, and an optional
/// decimal exponent. This is not PHP array-key coercion. For example, `"00"` and
/// `"1e3"` are positional CSS keys but remain strings when used as PHP array keys.
/// No integer range or digit-count restriction applies.
pub fn is_numeric_css_key(key: &str) -> bool {
    crate::php_compat::PhpNumber::from_numeric_str(key).is_some()
}

pub(crate) fn integer_key(key: &str) -> Option<i64> {
    let index = key.parse::<i64>().ok()?;
    (index.to_string() == key).then_some(index)
}

fn kebab(value: &str) -> String {
    let mut result = String::new();
    let mut word_start = true;
    for ch in value.chars() {
        if ch.is_whitespace() {
            word_start |= matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{b}' | '\u{c}');
            continue;
        }
        let ch = if word_start {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        if !result.is_empty() && ch.is_ascii_uppercase() {
            result.push('-');
        }
        result.push(ch);
        word_start = false;
    }
    result.to_lowercase()
}

pub(crate) fn php_float(number: f64) -> String {
    if number.is_nan() {
        return "NAN".to_owned();
    }
    if !number.is_finite() {
        return if number.is_sign_negative() {
            "-INF"
        } else {
            "INF"
        }
        .to_owned();
    }
    let scientific = format!("{number:.13e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    if (-4..14).contains(&exponent) {
        let decimal = format!("{number:.precision$}", precision = (13 - exponent) as usize);
        decimal
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        let truncated = mantissa.trim_end_matches('0').trim_end_matches('.');
        let fraction = if truncated.contains('.') { "" } else { ".0" };
        format!("{truncated}{fraction}E{exponent:+}")
    }
}
