//! Translations: Laravel's translator, ported from `illuminate/translation` (MIT).
//!
//! [`Translator`] is what the template helpers call: `__()`, `trans()` and `@lang` for
//! [`get`](Translator::get), `trans_choice()` and `@choice` for [`choice`](Translator::choice), and
//! `Lang::has()` for [`has`](Translator::has). Laravel for Rust has no translator, so the engine
//! ships [`JsonTranslator`], which reads a `lang` directory of JSON files where Laravel reads PHP
//! arrays. [`MessageSelector`] chooses the plural form by Laravel's rules for every locale it lists.
//!
//! PHP's casing, number printing and `==` come from `laravel-rust-format-core`.
//!
//! `conformance/translate/` proves the behaviour against Laravel 13: its generator runs PHP 8.4
//! with Laravel's own `Translator` and `MessageSelector`, and `tests/wp13_translate.rs` compares
//! the recorded output byte for byte.

mod replacements;
pub(crate) use replacements::MIN_MATCHER_STATES;
mod selector;
mod table;

use std::{
    borrow::Cow,
    path::Path,
    sync::{Arc, LazyLock},
};

use indexmap::IndexMap;
use laravel_rust_format_core::{PhpNumber, php};
use serde_json::Value;

use crate::{
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    value::{MAX_OWNED_DATA_DEPTH, Value as RuntimeValue, expansion_error, owned_data_depth_error},
};
use table::{Line, Table};

pub use selector::MessageSelector;

/// The number a plural form is chosen for, represented as a PHP `int` or `float`.
///
/// They are kept apart because Laravel treats them differently: a fraction never matches `{1}`, an
/// integer keeps every digit where a float would round, and `abs(PHP_INT_MIN)` becomes a float.
///
/// ```
/// use oxblade::translate::{MessageSelector, Number};
///
/// let selector = MessageSelector;
/// assert_eq!(selector.choose("{1} one|other", Number::from(1.0), "en"), "one");
/// assert_eq!(selector.choose("{1} one|other", Number::from(1.5), "en"), "other");
/// assert_eq!(selector.choose("{1} one|[2,4] few|other", Number::from(2), "ru"), "few");
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    /// A PHP `int`: a signed 64-bit integer.
    Int(i64),
    /// A PHP `float`: an IEEE 754 double.
    Float(f64),
}

impl Number {
    /// The number as PHP holds it.
    pub(crate) fn php(self) -> PhpNumber {
        match self {
            Self::Int(value) => PhpNumber::Int(value),
            Self::Float(value) => PhpNumber::Float(value),
        }
    }
}

impl From<i32> for Number {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<i64> for Number {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<u32> for Number {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u64> for Number {
    /// A value above `i64::MAX` becomes a float, as integer overflow does in PHP.
    fn from(value: u64) -> Self {
        match i64::try_from(value) {
            Ok(value) => Self::Int(value),
            Err(_) => Self::Float(value as f64),
        }
    }
}

impl From<usize> for Number {
    fn from(value: usize) -> Self {
        Self::from(value as u64)
    }
}

impl From<f32> for Number {
    fn from(value: f32) -> Self {
        Self::Float(f64::from(value))
    }
}

impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

/// A translation returned to the template evaluator.
pub enum TranslationLine {
    /// Ordinary text, escaped in a Blade escaped echo.
    Text(String),
    /// An explicitly trusted static line supplied by the application's translator.
    Trusted(&'static str),
}

/// A translation value returned to the template evaluator.
///
/// In addition to plain text and trusted static markup, Laravel's `trans()` and `__()` return
/// structured maps or lists when a key names a whole translation group or a nested object.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TranslationValue {
    /// Ordinary text, escaped in a Blade escaped echo.
    Text(String),
    /// An explicitly trusted static line supplied by the application's translator.
    Trusted(&'static str),
    /// A null leaf inside a structured translation.
    Null,
    /// A boolean leaf inside a structured translation.
    Bool(bool),
    /// A signed 64-bit integer leaf inside a structured translation.
    Int(i64),
    /// A 64-bit floating-point leaf inside a structured translation.
    Float(f64),
    /// An insertion-ordered translation map (a whole group or nested object).
    Map(IndexMap<String, TranslationValue>),
    /// A structured translation list.
    List(Vec<TranslationValue>),
}

impl From<TranslationLine> for TranslationValue {
    fn from(line: TranslationLine) -> Self {
        match line {
            TranslationLine::Text(text) => Self::Text(text),
            TranslationLine::Trusted(text) => Self::Trusted(text),
        }
    }
}

impl Drop for TranslationValue {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        let take_children = |value: &mut Self, stack: &mut Vec<Self>| match value {
            Self::Map(entries) => {
                let entries = std::mem::take(entries);
                stack.extend(entries.into_values());
            }
            Self::List(items) => {
                let items = std::mem::take(items);
                stack.extend(items);
            }
            _ => {}
        };
        take_children(self, &mut stack);
        while let Some(mut item) = stack.pop() {
            take_children(&mut item, &mut stack);
        }
    }
}

impl TranslationValue {
    pub(crate) fn into_value<'a>(mut self) -> RuntimeValue<'a> {
        match &mut self {
            Self::Text(text) => RuntimeValue::string(std::mem::take(text)),
            Self::Trusted(text) => RuntimeValue::html(*text),
            Self::Null => RuntimeValue::Null,
            Self::Bool(value) => RuntimeValue::Bool(*value),
            Self::Int(value) => RuntimeValue::Int(*value),
            Self::Float(value) => RuntimeValue::Float(*value),
            Self::Map(entries) => RuntimeValue::Map(
                std::mem::take(entries)
                    .into_iter()
                    .map(|(key, value)| (key, value.into_value()))
                    .collect(),
            ),
            Self::List(items) => RuntimeValue::List(
                std::mem::take(items)
                    .into_iter()
                    .map(Self::into_value)
                    .collect(),
            ),
        }
    }
}

/// Laravel's translator contract, as far as templates use it.
///
/// `replace` holds the `(name, value)` pairs of Laravel's `$replace` array, in its order. A `locale`
/// of `None` uses the default locale.
pub trait Translator {
    /// Laravel's `trans()` and `__()`: the translation of `key` with the placeholders replaced.
    /// A missing key is its own translation, placeholders replaced.
    fn get(&self, key: &str, replace: &[(&str, &str)], locale: Option<&str>) -> String;

    /// Laravel's `trans_choice()`: [`get`](Self::get) for `key`, with the form for `number` and
    /// `:count` replaced by it, unless `replace` has a `count`.
    fn choice(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
    ) -> String;

    /// Looks up a line for a template with an output byte limit.
    ///
    /// The default treats every line as plain text. Override to enforce the limit during
    /// allocation, or to return explicitly trusted, application-owned static markup.
    fn get_for_template(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<TranslationLine> {
        let text = self.get(key, replace, locale);
        check_bytes(text.len(), max_bytes)?;
        Ok(TranslationLine::Text(text))
    }

    /// Chooses a plural form for a template with an output byte limit.
    ///
    /// Override to enforce the limit during allocation.
    fn choice_for_template(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<String> {
        let text = self.choice(key, number, replace, locale);
        check_bytes(text.len(), max_bytes)?;
        Ok(text)
    }

    /// Looks up a template translation with the active evaluation budget.
    #[doc(hidden)]
    fn get_metered(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<TranslationLine> {
        let line = self.get_for_template(key, replace, locale, max_bytes)?;
        if let Some(work) = work {
            work.charge_work(match &line {
                TranslationLine::Text(text) => text.len(),
                TranslationLine::Trusted(text) => text.len(),
            })?;
        }
        Ok(line)
    }

    /// Chooses a template plural with the active evaluation budget.
    #[doc(hidden)]
    fn choice_metered(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<String> {
        let line = self.choice_for_template(key, number, replace, locale, max_bytes)?;
        if let Some(work) = work {
            work.charge_work(line.len())?;
        }
        Ok(line)
    }

    /// Looks up a translation value for a template with an output byte limit.
    ///
    /// Unlike [`get_for_template`](Self::get_for_template), this can return structured maps or
    /// lists when `key` names a whole translation group or a nested object, matching Laravel's
    /// `Lang::get()`. The default delegates to [`get_for_template`](Self::get_for_template).
    fn get_value_for_template(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<TranslationValue> {
        self.get_for_template(key, replace, locale, max_bytes)
            .map(TranslationValue::from)
    }

    /// Looks up a template translation value with the active evaluation budget.
    #[doc(hidden)]
    fn get_value_metered(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        max_expansion: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<TranslationValue> {
        let value = self.get_value_for_template(key, replace, locale, max_bytes)?;
        meter_translation_value(&value, max_bytes, max_expansion, work)?;
        Ok(value)
    }

    /// Laravel's `Lang::has()`: whether a translation exists for `key` in the locale or, when it
    /// has one, the fallback locale.
    fn has(&self, key: &str, locale: Option<&str>) -> bool;
}

/// Laravel's translator over a `lang` directory of JSON files.
///
/// Where Laravel reads PHP arrays, this reads JSON with the same keys, values and nesting:
///
/// | File | Laravel reads | Looked up by |
/// | --- | --- | --- |
/// | `lang/<locale>.json` | `lang/<locale>.json` | the key itself: `__('Welcome back, :name')` |
/// | `lang/<locale>/<group>.json` | `lang/<locale>/<group>.php` | `<group>.<item>`: `__('messages.welcome')`, nested groups as `auth/passwords.reset` |
///
/// Lookup follows Laravel's `Translator`:
///
/// - The JSON file of the requested locale is checked first and is never taken from the fallback
///   locale. Then the group file of the requested locale, then that of the fallback locale.
/// - A missing key is its own translation, with its placeholders replaced.
/// - In a group file only a string is a translation. A number, a boolean or an empty array counts
///   as missing, as in Laravel.
/// - In a JSON file `null` counts as absent. An empty string, `"0"`, `0`, `false` or `[]` gives
///   the key, yet counts as present for [`has`](Translator::has) and hides the group files, as in
///   Laravel. A number or `true` prints as PHP prints it.
/// - Where Laravel returns an array, which a template cannot print, [`get`](Translator::get) gives
///   the key and [`has`](Translator::has) is `true`.
///
/// Every file is read once, by [`load`](Self::load): nothing is read while templates render.
///
/// ```
/// use oxblade::translate::{JsonTranslator, Number, Translator};
///
/// # fn main() -> Result<(), oxblade::error::Error> {
/// let translator = JsonTranslator::load("lang", "en")?.with_fallback("en");
/// let name = "Ana";
/// assert_eq!(translator.get("Welcome back, :name", &[("name", name)], None), "Welcome back, Ana");
/// let line = "{0} No cities|{1} One city|[2,*] :count cities";
/// assert_eq!(translator.choice(line, Number::from(14), &[], None), "14 cities");
/// assert_eq!(translator.choice(line, Number::from(1), &[], None), "One city");
/// // A directory that is not there holds no lines, as in Laravel.
/// assert!(!translator.has("messages.welcome", None));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct JsonTranslator {
    /// The lines, shared by every locale of one directory.
    table: Arc<Table>,
    /// The default locale: Laravel's `$locale`.
    locale: String,
    /// Laravel's `$fallback`, which Laravel leaves unset until `setFallback`.
    fallback: Option<String>,
}

pub(crate) static EMPTY: LazyLock<JsonTranslator> = LazyLock::new(|| JsonTranslator {
    table: Arc::default(),
    locale: "en".into(),
    fallback: Some("en".into()),
});

fn check_bytes(size: usize, max_bytes: usize) -> Result<()> {
    if size > max_bytes {
        return Err(LimitDiagnostic::TranslationOutput.error(None));
    }
    Ok(())
}

impl JsonTranslator {
    /// Reads every translation file under `dir`, for the default `locale`.
    ///
    /// A directory that does not exist holds no lines, as in Laravel. A file that is not valid
    /// JSON, or whose top level is not an array or an object, is an error. The scan reads regular
    /// files and directories and skips symlinks below `dir`. As in Laravel's
    /// `setLocale`, the locale may not contain `/`, `\`, `..` or a NUL byte.
    pub fn load(dir: impl AsRef<Path>, locale: impl Into<String>) -> Result<Self> {
        let locale = check_locale(&locale.into())?;
        Ok(Self {
            table: Arc::new(Table::load(dir.as_ref())?),
            locale,
            fallback: None,
        })
    }

    /// The same lines with another default locale: Laravel's `setLocale`, on a copy, so a
    /// request can use its own locale while the translator is shared.
    pub fn with_locale(self, locale: impl Into<String>) -> Result<Self> {
        Ok(Self {
            locale: check_locale(&locale.into())?,
            ..self
        })
    }

    /// The same lines with Laravel's fallback locale, `setFallback`.
    pub fn with_fallback(self, locale: impl Into<String>) -> Self {
        Self {
            fallback: Some(locale.into()),
            ..self
        }
    }

    /// The default locale.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// The fallback locale.
    pub fn fallback(&self) -> Option<&str> {
        self.fallback.as_deref()
    }

    /// Laravel's `hasForLocale`: [`has`](Translator::has) for the locale alone, without the
    /// fallback locale.
    pub fn has_for_locale(&self, key: &str, locale: Option<&str>) -> bool {
        self.exists(key, locale, false)
    }

    /// Checks whether a dictionary supplies a line, even when its text equals the key.
    pub fn contains_line(&self, key: &str, locale: Option<&str>) -> bool {
        !matches!(self.resolve(key, locale, true).source, LineSource::Missing)
    }

    /// Laravel's `has`: [`get`](Self::get) with the fallback locale, then the JSON check.
    fn exists(&self, key: &str, locale: Option<&str>, fallback: bool) -> bool {
        let resolved = self.resolve(key, locale, fallback);
        matches!(resolved.source, LineSource::Json)
            || !matches!(resolved.value, ResolvedValue::Text(ref text) if text == key)
    }

    /// Laravel's `Translator::choice`.
    fn choose(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: Option<usize>,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<String> {
        // `localeForChoice`: the fallback locale pluralizes a key the requested locale lacks.
        let requested = self.locale_or_default(locale);
        let locale = if self.has_for_locale(key, Some(requested)) {
            Some(requested)
        } else {
            self.fallback_locale()
        };
        let resolved = self.resolve(key, locale, true);
        let line = resolved.text_or(key);
        if let Some(work) = work {
            work.charge_work(line.len())?;
        }
        let chosen = selector::select(line, number, locale);
        if !chosen.contains(':') {
            check_bytes(chosen.len(), max_bytes.unwrap_or(usize::MAX))?;
            if let Some(work) = work {
                work.charge_work(chosen.len())?;
            }
            return Ok(chosen.to_owned());
        }
        let count = php::echo(number.php());
        replacements::make_with_count(chosen, replace, &count, max_bytes, work).map(Cow::into_owned)
    }

    fn translated(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: Option<usize>,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<String> {
        let resolved = self.resolve(key, locale, true);
        replacements::make(resolved.text_or(key), replace, max_bytes, work).map(Cow::into_owned)
    }

    fn translated_value(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        max_expansion: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<TranslationValue> {
        let resolved = self.resolve(key, locale, true);
        match resolved.value {
            ResolvedValue::Text(text) => replacements::make(&text, replace, Some(max_bytes), work)
                .map(|text| TranslationValue::Text(text.into_owned())),
            ResolvedValue::Table(value) => {
                let matcher = (!replace.is_empty())
                    .then(|| replacements::Compiled::new(replace, Some(max_bytes), work))
                    .transpose()?;
                let mut budget = MaterializeBudget {
                    remaining_bytes: max_bytes,
                    remaining_expansion: max_expansion,
                    work,
                };
                materialize_value(value, matcher.as_ref(), MAX_OWNED_DATA_DEPTH, &mut budget)
            }
        }
    }

    /// `Translator::get` for one locale, keeping structured tables intact for template values.
    fn resolve<'a>(&'a self, key: &'a str, locale: Option<&str>, fallback: bool) -> Resolved<'a> {
        let locale = self.locale_or_default(locale);
        // JSON translations are checked for the requested locale only: they never fall back.
        if let Some(value) = self.table.json_line(locale, key) {
            let value = if table::is_table(value) {
                ResolvedValue::Table(value)
            } else {
                ResolvedValue::Text(json_text(value).unwrap_or(Cow::Borrowed(key)))
            };
            return Resolved {
                value,
                source: LineSource::Json,
            };
        }
        if let Some((group, item)) = parse_key(key) {
            let locales = [Some(locale), self.fallback_for(locale).filter(|_| fallback)];
            for locale in locales.into_iter().flatten() {
                match self.table.group(group, locale, item) {
                    Line::Text(line) => {
                        return Resolved {
                            value: ResolvedValue::Text(Cow::Borrowed(line)),
                            source: LineSource::Group,
                        };
                    }
                    // Laravel returns the array and stops looking.
                    Line::Table(value) => {
                        return Resolved {
                            value: ResolvedValue::Table(value),
                            source: LineSource::Group,
                        };
                    }
                    Line::Missing => {}
                }
            }
        }
        Resolved {
            value: ResolvedValue::Text(Cow::Borrowed(key)),
            source: LineSource::Missing,
        }
    }

    /// `$locale ?: $this->locale`: Laravel treats an empty locale and `"0"` as not given.
    fn locale_or_default<'a>(&'a self, locale: Option<&'a str>) -> &'a str {
        locale
            .filter(|locale| !matches!(*locale, "" | "0"))
            .unwrap_or(&self.locale)
    }

    /// The fallback locale as `array_filter` keeps it: Laravel drops an empty one.
    fn fallback_locale(&self) -> Option<&str> {
        self.fallback
            .as_deref()
            .filter(|fallback| !matches!(*fallback, "" | "0"))
    }

    /// `localeArray`: the fallback locale, unless it is the locale being tried.
    fn fallback_for<'a>(&'a self, locale: &str) -> Option<&'a str> {
        self.fallback_locale()
            .filter(|fallback| *fallback != locale)
    }
}

impl Translator for JsonTranslator {
    fn get(&self, key: &str, replace: &[(&str, &str)], locale: Option<&str>) -> String {
        self.translated(key, replace, locale, None, None)
            .unwrap_or_default()
    }

    fn choice(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
    ) -> String {
        self.choose(key, number, replace, locale, None, None)
            .unwrap_or_default()
    }

    fn get_for_template(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<TranslationLine> {
        self.translated(key, replace, locale, Some(max_bytes), None)
            .map(TranslationLine::Text)
    }

    fn choice_for_template(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<String> {
        self.choose(key, number, replace, locale, Some(max_bytes), None)
    }

    fn get_metered(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<TranslationLine> {
        self.translated(key, replace, locale, Some(max_bytes), work)
            .map(TranslationLine::Text)
    }

    fn choice_metered(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<String> {
        self.choose(key, number, replace, locale, Some(max_bytes), work)
    }

    fn get_value_for_template(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<TranslationValue> {
        self.translated_value(key, replace, locale, max_bytes, usize::MAX, None)
    }

    fn get_value_metered(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        max_expansion: usize,
        work: Option<&crate::engine::RenderBudget>,
    ) -> Result<TranslationValue> {
        self.translated_value(key, replace, locale, max_bytes, max_expansion, work)
    }

    fn has(&self, key: &str, locale: Option<&str>) -> bool {
        self.exists(key, locale, true)
    }
}

/// What Laravel's `Translator::get` returns for one lookup.
struct Resolved<'a> {
    value: ResolvedValue<'a>,
    source: LineSource,
}

impl<'a> Resolved<'a> {
    fn text_or<'b>(&'b self, fallback: &'b str) -> &'b str {
        match &self.value {
            ResolvedValue::Text(text) => text.as_ref(),
            ResolvedValue::Table(_) => fallback,
        }
    }
}

enum ResolvedValue<'a> {
    Text(Cow<'a, str>),
    Table(&'a Value),
}

struct MaterializeBudget<'a> {
    remaining_bytes: usize,
    remaining_expansion: usize,
    work: Option<&'a crate::engine::RenderBudget>,
}

impl MaterializeBudget<'_> {
    fn charge_work(&self, amount: usize) -> Result<()> {
        self.work
            .map_or(Ok(()), |budget| budget.charge_work(amount))
    }

    fn deduct_bytes(&mut self, bytes: usize) -> Result<()> {
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(bytes)
            .ok_or_else(|| LimitDiagnostic::TranslationOutput.error(None))?;
        Ok(())
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<()> {
        self.deduct_bytes(bytes)?;
        self.charge_work(bytes)
    }

    fn charge_entries(&mut self, count: usize) -> Result<()> {
        self.remaining_expansion = self
            .remaining_expansion
            .checked_sub(count)
            .ok_or_else(expansion_error)?;
        self.charge_work(count)
    }
}

fn materialize_value(
    value: &Value,
    replacements: Option<&replacements::Compiled<'_>>,
    remaining_depth: usize,
    budget: &mut MaterializeBudget<'_>,
) -> Result<TranslationValue> {
    match value {
        Value::Object(entries) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(owned_data_depth_error)?;
            budget.charge_entries(entries.len())?;
            let mut map = IndexMap::with_capacity(entries.len());
            for (key, item) in entries {
                budget.charge_bytes(key.len())?;
                let value = materialize_value(item, replacements, next_depth, budget)?;
                map.insert(key.clone(), value);
            }
            Ok(TranslationValue::Map(map))
        }
        Value::Array(items) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(owned_data_depth_error)?;
            budget.charge_entries(items.len())?;
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                list.push(materialize_value(item, replacements, next_depth, budget)?);
            }
            Ok(TranslationValue::List(list))
        }
        Value::String(text) => match replacements {
            None => {
                budget.charge_bytes(text.len())?;
                Ok(TranslationValue::Text(text.clone()))
            }
            Some(compiled) => {
                let replaced = compiled.apply(text, budget.remaining_bytes, budget.work)?;
                budget.deduct_bytes(replaced.len())?;
                Ok(TranslationValue::Text(replaced.into_owned()))
            }
        },
        // Laravel's `getLine` runs `array_walk_recursive` + `makeReplacements`. When `$replace` is
        // empty, `makeReplacements` returns leaves unchanged; otherwise `strtr` coerces scalars.
        Value::Null => {
            budget.charge_work(1)?;
            Ok(if replacements.is_none() {
                TranslationValue::Null
            } else {
                TranslationValue::Text(String::new())
            })
        }
        Value::Bool(flag) => match (flag, replacements) {
            (_, None) => {
                budget.charge_work(1)?;
                Ok(TranslationValue::Bool(*flag))
            }
            (false, Some(_)) => {
                budget.charge_work(1)?;
                Ok(TranslationValue::Text(String::new()))
            }
            (true, Some(compiled)) => {
                let replaced = compiled.apply("1", budget.remaining_bytes, budget.work)?;
                budget.deduct_bytes(replaced.len())?;
                Ok(TranslationValue::Text(replaced.into_owned()))
            }
        },
        Value::Number(number) => match replacements {
            None => {
                budget.charge_work(1)?;
                Ok(match number.as_i64() {
                    Some(int) => TranslationValue::Int(int),
                    None => TranslationValue::Float(number.as_f64().unwrap_or(f64::NAN)),
                })
            }
            Some(compiled) => {
                let text = php::echo(php_number(number));
                let replaced = compiled.apply(&text, budget.remaining_bytes, budget.work)?;
                budget.deduct_bytes(replaced.len())?;
                Ok(TranslationValue::Text(replaced.into_owned()))
            }
        },
    }
}

fn meter_translation_value(
    value: &TranslationValue,
    max_bytes: usize,
    max_expansion: usize,
    work: Option<&crate::engine::RenderBudget>,
) -> Result<()> {
    let mut budget = MaterializeBudget {
        remaining_bytes: max_bytes,
        remaining_expansion: max_expansion,
        work,
    };
    meter_walk(value, MAX_OWNED_DATA_DEPTH, &mut budget)
}

fn meter_walk(
    value: &TranslationValue,
    remaining_depth: usize,
    budget: &mut MaterializeBudget<'_>,
) -> Result<()> {
    match value {
        TranslationValue::Text(text) => budget.charge_bytes(text.len()),
        TranslationValue::Trusted(text) => budget.charge_bytes(text.len()),
        TranslationValue::Null
        | TranslationValue::Bool(_)
        | TranslationValue::Int(_)
        | TranslationValue::Float(_) => budget.charge_work(1),
        TranslationValue::Map(entries) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(owned_data_depth_error)?;
            budget.charge_entries(entries.len())?;
            for (key, item) in entries {
                budget.charge_bytes(key.len())?;
                meter_walk(item, next_depth, budget)?;
            }
            Ok(())
        }
        TranslationValue::List(items) => {
            let next_depth = remaining_depth
                .checked_sub(1)
                .ok_or_else(owned_data_depth_error)?;
            budget.charge_entries(items.len())?;
            for item in items {
                meter_walk(item, next_depth, budget)?;
            }
            Ok(())
        }
    }
}

enum LineSource {
    /// Laravel's `has` reports a JSON line as present even when it returns the key.
    Json,
    Group,
    Missing,
}

/// Laravel's `$line ?: $key` for a value of a JSON file, as far as a string goes: a falsy value
/// gives the key (`None`), a truthy number or `true` prints as PHP prints it, and an array is
/// never a string.
fn json_text(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::String(text) if !text.is_empty() && text != "0" => Some(Cow::Borrowed(text)),
        Value::Number(number) => {
            let number = php_number(number);
            (number.as_f64() != 0.0).then(|| Cow::Owned(php::echo(number)))
        }
        Value::Bool(true) => Some(Cow::Borrowed("1")),
        _ => None,
    }
}

/// A decoded JSON number as PHP decoded it: an integer that fits in `i64`, otherwise a float.
fn php_number(number: &serde_json::Number) -> PhpNumber {
    match number.as_i64() {
        Some(value) => PhpNumber::Int(value),
        None => PhpNumber::Float(number.as_f64().unwrap_or(f64::NAN)),
    }
}

/// Laravel's `Translator::parseKey`: the group and the item of a key. A key of one segment names
/// a whole group, so it has an item of `None`. `None` altogether for a namespaced key:
/// `JsonTranslator` loads no namespace, so those have no lines. `*::` is Laravel's spelling of no
/// namespace.
fn parse_key(key: &str) -> Option<(&str, Option<&str>)> {
    let key = match key.split_once("::") {
        Some(("*", rest)) => rest.split_once("::").map_or(rest, |(second, _)| second),
        Some(_) => return None,
        None => key,
    };
    match key.split_once('.') {
        Some((group, item)) => Some((group, Some(item))),
        None => Some((key, None)),
    }
}

/// Laravel's `setLocale`: the characters it refuses in a locale.
fn check_locale(locale: &str) -> Result<String> {
    if locale.contains(['/', '\\', '\0']) || locale.contains("..") {
        return Err(Error::new(
            ErrorKind::Load,
            "Invalid characters present in locale.",
            None,
        ));
    }
    Ok(locale.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLES: &str = "{0} No apples|{1} One apple|[2,*] :count apples";

    fn with_files(files: &[(&str, &str)], locale: &str, fallback: Option<&str>) -> JsonTranslator {
        let dir = table::TempDir::new("translator");
        for (file, contents) in files {
            dir.write(file, contents);
        }
        let translator = JsonTranslator::load(dir.path(), locale).expect("the files load");
        match fallback {
            Some(fallback) => translator.with_fallback(fallback),
            None => translator,
        }
    }

    /// The files of an application: English with a Dutch group.
    fn app(fallback: Option<&str>) -> JsonTranslator {
        with_files(
            &[
                (
                    "en.json",
                    r#"{"Welcome back, :name": "Welcome back, :name", "messages.welcome": "JSON :name", "empty": "", "zero": "0", "number": 5, "real": 1.5, "yes": true, "no": false, "nothing": null, "list": [], "table": {"a": 1}, "same": "same", "big": 9223372036854775808}"#,
                ),
                (
                    "en/messages.json",
                    r#"{"welcome": "Hello :name", "only_en": "English", "count": 7, "flag": true, "none": [], "table": {"a": "x"}, "apples": "{0} none|{1} one|[2,*] :count many", "pears": "{0} none|{1} one|[2,*] :count many", "plums": "one|many", "counts": ":count and :Count and :COUNT"}"#,
                ),
                (
                    "nl/messages.json",
                    r#"{"welcome": "Hallo :name", "apples": "{0} geen appel|{1} één appel|[2,*] :count appels"}"#,
                ),
                (
                    "ru/messages.json",
                    r#"{"apples": "{0} нет|{1} яблоко|[2,*] :count яблок", "pears": "нет|груша|груш"}"#,
                ),
                ("en/auth/passwords.json", r#"{"reset": "Reset :name"}"#),
                ("vendor/pkg/en/messages.json", r#"{"welcome": "Package"}"#),
            ],
            "en",
            fallback,
        )
    }

    #[test]
    fn the_spec_example() {
        let translator = app(Some("en"));
        assert_eq!(
            translator.get("Welcome back, :name", &[("name", "Ana")], None),
            "Welcome back, Ana"
        );
        assert_eq!(
            translator.choice(APPLES, Number::from(14), &[], None),
            "14 apples"
        );
        assert_eq!(
            translator.choice(APPLES, Number::from(1), &[], None),
            "One apple"
        );
        assert_eq!(
            translator.choice(APPLES, Number::from(0), &[], None),
            "No apples"
        );
        assert!(!translator.has(APPLES, None));
        assert_eq!(translator.locale(), "en");
        assert_eq!(translator.fallback(), Some("en"));
    }

    #[test]
    fn json_wins_over_the_groups_and_never_falls_back() {
        let translator = app(Some("en"));
        assert_eq!(
            translator.get("messages.welcome", &[("name", "Ana")], None),
            "JSON Ana"
        );
        assert_eq!(
            translator.get("messages.welcome", &[("name", "Ana")], Some("nl")),
            "Hallo Ana"
        );
        // The Dutch JSON file is not there and is not taken from English: the group file is used.
        assert_eq!(translator.get("empty", &[], Some("nl")), "empty");
        assert!(
            translator.has("empty", None),
            "an empty JSON translation is set"
        );
        assert!(!translator.has_for_locale("empty", Some("nl")));
        assert_eq!(
            translator.get("vendor/pkg/en/messages.welcome", &[], None),
            "vendor/pkg/en/messages.welcome"
        );
    }

    #[test]
    fn groups_fall_back_to_the_fallback_locale() {
        let translator = app(Some("en"));
        assert_eq!(
            translator.get("messages.only_en", &[], Some("nl")),
            "English"
        );
        assert!(translator.has("messages.only_en", Some("nl")));
        assert!(!translator.has_for_locale("messages.only_en", Some("nl")));
        assert!(translator.has_for_locale("messages.welcome", Some("nl")));
        assert_eq!(
            translator.get("messages.only_en", &[], Some("nl")),
            "English"
        );
        // Without a fallback, the other locale has nothing.
        let translator = app(None);
        assert_eq!(
            translator.get("messages.only_en", &[], Some("nl")),
            "messages.only_en"
        );
        assert_eq!(translator.fallback(), None);
        assert_eq!(
            translator.get("auth/passwords.reset", &[("name", "Bo")], None),
            "Reset Bo"
        );
    }

    #[test]
    fn a_missing_key_is_its_own_translation() {
        let translator = app(Some("en"));
        assert_eq!(
            translator.get("Missing :name", &[("name", "ana")], None),
            "Missing ana"
        );
        assert_eq!(
            translator.get("messages.missing", &[("name", "ana")], None),
            "messages.missing"
        );
        assert_eq!(
            translator.get("messages.welcome.", &[], None),
            "messages.welcome."
        );
        assert_eq!(
            translator.get("MESSAGES.welcome", &[], None),
            "MESSAGES.welcome"
        );
        assert_eq!(
            translator.get("en/messages.welcome", &[], None),
            "en/messages.welcome"
        );
        assert_eq!(
            translator.get("../messages.welcome", &[], None),
            "../messages.welcome"
        );
        assert_eq!(
            translator.get("mes\\sages.welcome", &[], None),
            "mes\\sages.welcome"
        );
        assert_eq!(
            translator.get("messages\0welcome", &[], None),
            "messages\0welcome"
        );
        assert_eq!(translator.get("", &[("name", "ana")], None), "");
        assert_eq!(translator.get(".", &[], None), ".");
        assert!(!translator.has("messages.missing", None));
        // Laravel looks up the group `messages` of a namespaced key only for `*::`.
        assert_eq!(
            translator.get("ns::messages.welcome", &[], None),
            "ns::messages.welcome"
        );
        assert!(!translator.has("ns::messages.welcome", None));
        assert_eq!(
            translator.get("*::messages.welcome", &[("name", "Ana")], None),
            "Hello Ana"
        );
        assert_eq!(
            translator.get("*.messages.welcome", &[], None),
            "JSON :name"
        );
    }

    #[test]
    fn values_that_are_not_strings() {
        let translator = app(Some("en"));
        // In a group file only a string is a translation.
        assert_eq!(
            translator.get("messages.count", &[], None),
            "messages.count"
        );
        assert_eq!(translator.get("messages.flag", &[], None), "messages.flag");
        assert_eq!(translator.get("messages.none", &[], None), "messages.none");
        assert_eq!(
            translator.get("messages.table", &[], None),
            "messages.table"
        );
        assert!(!translator.has("messages.count", None));
        assert!(
            translator.has("messages.table", None),
            "an array is not the key"
        );
        assert!(
            translator.has("messages", None),
            "a key of one segment gives the whole group"
        );
        assert_eq!(translator.get("messages", &[], None), "messages");
        // In a JSON file a falsy value gives the key and still hides the group file.
        assert_eq!(translator.get("empty", &[], None), "empty");
        assert_eq!(translator.get("zero", &[], None), "zero");
        assert_eq!(translator.get("no", &[], None), "no");
        assert_eq!(translator.get("list", &[], None), "list");
        assert_eq!(translator.get("table", &[], None), "table");
        assert_eq!(translator.get("nothing", &[], None), "nothing");
        assert!(!translator.has("nothing", None), "null is not set");
        assert!(translator.has("list", None));
        // A number or `true` in a JSON file prints as PHP prints it.
        assert_eq!(translator.get("number", &[], None), "5");
        assert_eq!(translator.get("real", &[], None), "1.5");
        assert_eq!(translator.get("yes", &[], None), "1");
        assert_eq!(translator.get("big", &[], None), "9.2233720368548E+18");
        // A line equal to its key is not `has`, unless the JSON file holds it.
        assert_eq!(translator.get("same", &[], None), "same");
        assert!(translator.has("same", None));
        let translator = with_files(
            &[(
                "en/messages.json",
                r#"{"messages.welcome": "messages.welcome"}"#,
            )],
            "en",
            None,
        );
        assert_eq!(
            translator.get("messages.welcome", &[], None),
            "messages.welcome"
        );
        assert!(!translator.has("messages.welcome", None));
    }

    #[test]
    fn choice_follows_laravel() {
        let translator = app(Some("en"));
        assert_eq!(
            translator.choice("messages.apples", Number::from(1), &[], Some("nl")),
            "één appel"
        );
        assert_eq!(
            translator.choice("messages.apples", Number::from(2), &[], Some("nl")),
            "2 appels"
        );
        assert_eq!(
            translator.choice("messages.apples", Number::from(2.5), &[], Some("nl")),
            "2.5 appels"
        );
        assert_eq!(
            translator.choice("messages.apples", Number::from(1.0), &[], None),
            "one"
        );
        // The conditions of the line come first, whatever the locale's rule says.
        assert_eq!(
            translator.choice("messages.apples", Number::from(21), &[], Some("ru")),
            "21 яблок"
        );
        assert_eq!(
            translator.choice("messages.apples", Number::from(2), &[], Some("ru")),
            "2 яблок"
        );
        assert_eq!(
            translator.choice("messages.apples", Number::from(21), &[], Some("de")),
            "21 many"
        );
        // A line without conditions takes the rule of the locale that holds it.
        assert_eq!(
            translator.choice("messages.pears", Number::from(21), &[], Some("ru")),
            "нет"
        );
        assert_eq!(
            translator.choice("messages.pears", Number::from(2), &[], Some("ru")),
            "груша"
        );
        assert_eq!(
            translator.choice("messages.pears", Number::from(5), &[], Some("ru")),
            "груш"
        );
        // That is the fallback locale for a key it lacks, not the requested one.
        assert_eq!(
            translator.choice("messages.plums", Number::from(21), &[], Some("ru")),
            "many"
        );
        assert_eq!(
            translator.choice("messages.plums", Number::from(1), &[], Some("ru")),
            "one"
        );
        // Without the key anywhere the key is the line.
        assert_eq!(
            translator.choice("{1} one|many", Number::from(21), &[], Some("ru")),
            "many"
        );
        assert_eq!(
            translator.choice("{1} one|many", Number::from(21), &[], None),
            "many"
        );
        let translator = app(None);
        // Without a fallback locale, Laravel pluralizes by index 0.
        assert_eq!(
            translator.choice("{1} one|many", Number::from(21), &[], None),
            " one"
        );
        assert_eq!(
            translator.choice("one|many", Number::from(21), &[], None),
            "one"
        );
        // `:count` is the number as PHP prints it, unless `replace` has a `count`.
        assert_eq!(
            translator.choice("messages.counts", Number::from(3), &[], None),
            "3 and 3 and 3"
        );
        assert_eq!(
            translator.choice("messages.counts", Number::from(3), &[("count", "X")], None),
            "X and X and X"
        );
        assert_eq!(
            translator.choice("messages.counts", Number::from(3), &[("Count", "X")], None),
            "3 and 3 and 3"
        );
        assert_eq!(
            translator.choice("messages.counts", Number::from(1e15), &[], None),
            "1.0E+15 and 1.0E+15 and 1.0E+15"
        );
        assert_eq!(
            translator.choice("messages.counts", Number::from(2.0), &[], None),
            "2 and 2 and 2"
        );
    }

    #[test]
    fn locales() {
        let translator = app(Some("en"));
        // Laravel treats an empty locale and `"0"` as not given.
        assert_eq!(
            translator.get("messages.welcome", &[], Some("")),
            "JSON :name"
        );
        assert_eq!(
            translator.get("messages.welcome", &[], Some("0")),
            "JSON :name"
        );
        assert_eq!(
            translator.get("messages.welcome", &[], Some("nl")),
            "Hallo :name"
        );
        assert_eq!(
            translator.get("messages.welcome", &[], Some("NL")),
            "Hello :name"
        );
        // A fallback equal to the locale is tried once; an empty fallback is none.
        assert_eq!(
            translator
                .clone()
                .with_fallback("nl")
                .get("messages.only_en", &[], None),
            "English"
        );
        assert_eq!(
            translator
                .clone()
                .with_fallback("")
                .get("messages.only_en", &[], Some("nl")),
            "messages.only_en"
        );
        assert_eq!(translator.clone().with_fallback("0").fallback(), Some("0"));
        // Another default locale reads the same lines.
        let dutch = translator
            .clone()
            .with_locale("nl")
            .expect("a valid locale");
        assert_eq!(dutch.locale(), "nl");
        assert_eq!(dutch.get("messages.welcome", &[], None), "Hallo :name");
        assert_eq!(translator.locale(), "en");
    }

    #[test]
    fn invalid_locales_are_errors() {
        let missing = table::TempDir::new("no-lang");
        for locale in ["en/nl", "a\\b", "..", "a..b", "en\0"] {
            assert!(
                JsonTranslator::load(missing.path(), locale).is_err(),
                "{locale:?}"
            );
            assert!(
                JsonTranslator::load(missing.path(), "en")
                    .expect("valid")
                    .with_locale(locale)
                    .is_err(),
                "{locale:?}"
            );
        }
        // A directory that is not there holds no lines: every key is its own translation.
        let translator = JsonTranslator::load(missing.path(), "en").expect("a valid locale");
        assert_eq!(
            translator.get("Welcome, :name", &[("name", "Ana")], None),
            "Welcome, Ana"
        );
        assert!(!translator.has("messages.welcome", None));
        assert_eq!(
            translator.choice("{1} one|many", Number::from(1), &[], None),
            "one"
        );
    }

    #[test]
    fn the_trait_is_object_safe_and_the_translator_is_shared() {
        fn render(translator: &dyn Translator) -> String {
            translator.get("messages.welcome", &[("name", "Ana")], None)
        }
        let translator = app(Some("en"));
        assert_eq!(render(&translator), "JSON Ana");
        fn assert_shared<T: Send + Sync>() {}
        fn assert_unwind_safe<
            T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe,
        >() {
        }
        assert_unwind_safe::<JsonTranslator>();
        assert_unwind_safe::<TranslationLine>();
        assert_unwind_safe::<TranslationValue>();
        assert_shared::<Box<dyn Translator + Send + Sync>>();
        assert_eq!(Number::from(3usize), Number::Int(3));
        assert_eq!(
            Number::from(u64::MAX),
            Number::Float(18446744073709551616.0)
        );
        assert_eq!(Number::from(2.5_f32), Number::Float(2.5));
    }

    #[test]
    fn get_value_returns_structured_groups_nested_maps_and_replaces_leaves() {
        let translator = with_files(
            &[
                (
                    "en/editor.json",
                    r#"{"z_first": "First :name", "a_second": "Second :Name", "nested": {"b": "EN B :NAME", "a": "EN A :name", "count": 42, "flag": true, "off": false, "nil": null, "empty": [], "list": ["item :name", 7]}}"#,
                ),
                (
                    "nl/editor.json",
                    r#"{"title": "Bewerker :name", "empty_sub": []}"#,
                ),
                (
                    "en/settings.json",
                    r#"{"language_select": {"nl": "Dutch (:code)", "en": "English (:Code)"}}"#,
                ),
            ],
            "nl",
            Some("en"),
        );

        // Whole group preserves insertion order and does not merge with fallback.
        let nl = translator
            .get_value_for_template("editor", &[("name", "ada")], None, usize::MAX)
            .expect("group map");
        let TranslationValue::Map(nl_map) = &nl else {
            panic!("expected map, got {nl:?}");
        };
        assert_eq!(
            nl_map.keys().map(String::as_str).collect::<Vec<_>>(),
            ["title", "empty_sub"]
        );
        assert_eq!(
            nl_map["title"],
            TranslationValue::Text("Bewerker ada".into())
        );
        assert_eq!(nl_map["empty_sub"], TranslationValue::List(Vec::new()));

        // Nested map in fallback locale with replacements applied recursively.
        let langs = translator
            .get_value_for_template(
                "settings.language_select",
                &[("code", "iso")],
                None,
                usize::MAX,
            )
            .expect("nested map");
        let TranslationValue::Map(lang_map) = &langs else {
            panic!("expected map, got {langs:?}");
        };
        assert_eq!(
            lang_map.keys().map(String::as_str).collect::<Vec<_>>(),
            ["nl", "en"]
        );
        assert_eq!(lang_map["nl"], TranslationValue::Text("Dutch (iso)".into()));
        assert_eq!(
            lang_map["en"],
            TranslationValue::Text("English (Iso)".into())
        );

        // Native scalar types stay intact when `replace` is empty.
        let raw_nested = translator
            .get_value_for_template("editor.nested", &[], Some("en"), usize::MAX)
            .expect("raw nested map");
        let TranslationValue::Map(raw) = &raw_nested else {
            panic!("expected map");
        };
        assert_eq!(raw["count"], TranslationValue::Int(42));
        assert_eq!(raw["flag"], TranslationValue::Bool(true));
        assert_eq!(raw["off"], TranslationValue::Bool(false));
        assert_eq!(raw["nil"], TranslationValue::Null);
        assert_eq!(raw["empty"], TranslationValue::List(Vec::new()));

        // Non-empty `replace` coerces non-array leaves as Laravel's `array_walk_recursive` does.
        let replaced_nested = translator
            .get_value_for_template("editor.nested", &[("name", "ada")], Some("en"), usize::MAX)
            .expect("replaced nested map");
        let TranslationValue::Map(rep) = &replaced_nested else {
            panic!("expected map");
        };
        assert_eq!(rep["b"], TranslationValue::Text("EN B ADA".into()));
        assert_eq!(rep["a"], TranslationValue::Text("EN A ada".into()));
        assert_eq!(rep["count"], TranslationValue::Text("42".into()));
        assert_eq!(rep["flag"], TranslationValue::Text("1".into()));
        assert_eq!(rep["off"], TranslationValue::Text(String::new()));
        assert_eq!(rep["nil"], TranslationValue::Text(String::new()));
        assert_eq!(rep["empty"], TranslationValue::List(Vec::new()));
        assert_eq!(
            rep["list"],
            TranslationValue::List(vec![
                TranslationValue::Text("item ada".into()),
                TranslationValue::Text("7".into()),
            ])
        );

        // Missing key returns the key with replacements applied.
        assert_eq!(
            translator
                .get_value_for_template("missing :name", &[("name", "ada")], None, usize::MAX)
                .expect("missing key"),
            TranslationValue::Text("missing ada".into())
        );
    }

    #[test]
    fn get_value_metered_enforces_bytes_expansion_and_work_limits() {
        use crate::engine::{Limits, RenderBudget};

        let translator = with_files(
            &[(
                "en/editor.json",
                r#"{"a": "alpha", "b": "beta", "c": "gamma"}"#,
            )],
            "en",
            None,
        );

        let bytes_err = translator
            .get_value_metered("editor", &[], None, 8, 100, None)
            .unwrap_err();
        assert_eq!(bytes_err.kind, ErrorKind::Limit);
        assert_eq!(
            bytes_err.limit_kind(),
            Some(crate::error::LimitKind::Output)
        );

        let exp_err = translator
            .get_value_metered("editor", &[], None, 1024, 2, None)
            .unwrap_err();
        assert_eq!(exp_err.kind, ErrorKind::Limit);
        assert_eq!(
            exp_err.limit_kind(),
            Some(crate::error::LimitKind::Expansion)
        );

        let budget = RenderBudget::new(Limits::default()).with_work_limit(5);
        let work_err = translator
            .get_value_metered("editor", &[], None, 1024, 100, Some(&budget))
            .unwrap_err();
        assert_eq!(work_err.kind, ErrorKind::Limit);
        assert_eq!(work_err.limit_kind(), Some(crate::error::LimitKind::Work));

        // Default trait implementation forwards Trusted lines and meters custom maps.
        struct CustomMapTranslator;
        impl Translator for CustomMapTranslator {
            fn get(&self, key: &str, _: &[(&str, &str)], _: Option<&str>) -> String {
                key.to_owned()
            }
            fn choice(&self, key: &str, _: Number, _: &[(&str, &str)], _: Option<&str>) -> String {
                key.to_owned()
            }
            fn has(&self, _: &str, _: Option<&str>) -> bool {
                true
            }
            fn get_for_template(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: Option<&str>,
                _: usize,
            ) -> Result<TranslationLine> {
                Ok(TranslationLine::Trusted("<b>trusted</b>"))
            }
        }
        assert_eq!(
            CustomMapTranslator
                .get_value_metered("k", &[], None, 100, 0, None)
                .expect("default forwards Trusted"),
            TranslationValue::Trusted("<b>trusted</b>")
        );
    }

    #[test]
    fn deeply_nested_translation_value_drops_iteratively_after_depth_rejection() {
        struct DeepTranslator {
            use_map: bool,
        }
        impl Translator for DeepTranslator {
            fn get(&self, key: &str, _: &[(&str, &str)], _: Option<&str>) -> String {
                key.to_owned()
            }
            fn choice(&self, key: &str, _: Number, _: &[(&str, &str)], _: Option<&str>) -> String {
                key.to_owned()
            }
            fn has(&self, _: &str, _: Option<&str>) -> bool {
                true
            }
            fn get_value_for_template(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: Option<&str>,
                _: usize,
            ) -> Result<TranslationValue> {
                let mut current = TranslationValue::Text("leaf".into());
                for _ in 0..50_000 {
                    current = if self.use_map {
                        let mut map = IndexMap::with_capacity(1);
                        map.insert("a".into(), current);
                        TranslationValue::Map(map)
                    } else {
                        TranslationValue::List(vec![current])
                    };
                }
                Ok(current)
            }
        }

        for use_map in [false, true] {
            let err = DeepTranslator { use_map }
                .get_value_metered("deep", &[], None, usize::MAX, usize::MAX, None)
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Limit);
            assert_eq!(
                err.limit_kind(),
                Some(crate::error::LimitKind::NestingDepth)
            );
        }
    }

    #[test]
    fn group_replacements_build_matcher_once_with_initial_max_bytes() {
        use crate::engine::{Limits, RenderBudget};

        // 100 leaves consuming ~1,800 bytes out of a 2,000-byte limit; by the last leaves
        // remaining_bytes drops below the ~200 matcher states, which would fail if the matcher
        // were rebuilt per leaf against the shrinking remaining_bytes budget.
        let mut entries = String::from("{");
        for i in 0..100 {
            if i > 0 {
                entries.push(',');
            }
            entries.push_str(&format!("\"k{i:03}\":\"val {i:03} :name\""));
        }
        entries.push('}');
        let translator = with_files(&[("en/big.json", &entries)], "en", None);

        let keys: Vec<String> = (0..40).map(|i| format!("placeholder_{i:02}")).collect();
        let mut replace: Vec<(&str, &str)> = keys.iter().map(|k| (k.as_str(), "v")).collect();
        replace.push(("name", "ada"));

        let budget = RenderBudget::new(Limits::default()).with_work_limit(20_000);
        let value = translator
            .get_value_metered("big", &replace, None, 2_000, 1_000, Some(&budget))
            .expect("hoisted matcher succeeds across all 100 leaves");
        let TranslationValue::Map(map) = &value else {
            panic!("expected map");
        };
        assert_eq!(map.len(), 100);
        assert_eq!(map["k000"], TranslationValue::Text("val 000 ada".into()));
        assert_eq!(map["k099"], TranslationValue::Text("val 099 ada".into()));
    }
}
