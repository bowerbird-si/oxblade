use std::borrow::Cow;

use crate::{error::Result, library::CallLimits};
use laravel_rust_format_core::php::{
    self, AsPhpValue, PhpArray, PhpKey, PhpKeyRef, PhpKind, PhpValue,
};

use super::{strings, upstream};

fn text(value: &(impl AsPhpValue + ?Sized)) -> Cow<'_, str> {
    match value.kind() {
        PhpKind::String(text) => Cow::Borrowed(text),
        _ => Cow::Owned(php::strval(value)),
    }
}

pub(super) fn replace(
    search: &super::php_values::PhpView<'_>,
    replacement: &super::php_values::PhpView<'_>,
    subject: &super::php_values::PhpView<'_>,
    insensitive: bool,
    limits: CallLimits<'_>,
) -> Result<PhpValue> {
    let search_is_list = matches!(search.kind(), PhpKind::Array(_));
    let replace_is_list = matches!(replacement.kind(), PhpKind::Array(_));
    if limits.work.is_none() || (!search_is_list && replace_is_list) {
        return upstream_replace(search, replacement, subject, insensitive);
    }

    let searches = if let PhpKind::Array(count) = search.kind() {
        limits.charge_work(count)?;
        search.entries().map(|(_, item)| text(item)).collect()
    } else {
        vec![text(search)]
    };
    let replacements: Vec<_> = if let PhpKind::Array(count) = replacement.kind() {
        limits.charge_work(count.min(searches.len()))?;
        replacement
            .entries()
            .take(searches.len())
            .map(|(_, item)| text(item))
            .collect()
    } else {
        vec![text(replacement)]
    };
    // Pair before filtering so an empty term still consumes its replacement.
    limits.charge_work(searches.len())?;
    let rules = searches
        .iter()
        .enumerate()
        .filter_map(|(index, search)| {
            if search.is_empty() {
                return None;
            }
            let replacement = replacements
                .get(if replace_is_list { index } else { 0 })
                .map_or("", |text| text.as_ref());
            Some((search.as_ref(), replacement))
        })
        .collect::<Vec<_>>();
    let apply = |value: &super::php_values::PhpView<'_>| -> Result<PhpValue> {
        let mut current = text(value);
        for &(search, replacement) in &rules {
            limits.charge_work(1)?;
            if search.len() > current.len() {
                continue;
            }
            let matcher = crate::library::text_work::Search::new(search, insensitive, limits)?;
            let mut rest = current.as_ref();
            let mut output = String::new();
            while let Some(index) = matcher.find(rest)? {
                limits.charge_work(index.saturating_add(replacement.len()))?;
                output.push_str(&rest[..index]);
                output.push_str(replacement);
                rest = &rest[index + search.len()..];
            }
            limits.charge_work(rest.len())?;
            output.push_str(rest);
            current = Cow::Owned(output);
        }
        limits.charge_work(current.len())?;
        Ok(PhpValue::String(current.into_owned()))
    };

    if matches!(subject.kind(), PhpKind::Array(_)) {
        let mut output = PhpArray::default();
        for (key, value) in subject.entries() {
            let key = match key {
                PhpKeyRef::Int(key) => PhpKey::Int(key),
                PhpKeyRef::String(key) => {
                    limits.charge_work(key.len())?;
                    PhpKey::String(key.into())
                }
            };
            output.insert(key, apply(value)?);
        }
        Ok(PhpValue::Array(output))
    } else {
        apply(subject)
    }
}

pub(super) fn translate(
    subject: &str,
    pairs: &super::php_values::PhpView<'_>,
    limits: CallLimits<'_>,
) -> Result<String> {
    if limits.work.is_none() || !matches!(pairs.kind(), PhpKind::Array(_)) {
        return upstream(php::strtr(subject, pairs));
    }
    let rules: Vec<_> = pairs
        .entries()
        .map(|(key, value)| {
            let key = match key {
                PhpKeyRef::Int(key) => Cow::Owned(key.to_string()),
                PhpKeyRef::String(key) => Cow::Borrowed(key),
            };
            (key, text(value))
        })
        .collect();
    let rules: Vec<_> = rules
        .iter()
        .map(|(key, value)| (key.as_ref(), value.as_ref()))
        .collect();
    strings::swap(&rules, subject, limits)
}

fn upstream_replace(
    search: &(impl AsPhpValue + ?Sized),
    replacement: &(impl AsPhpValue + ?Sized),
    subject: &(impl AsPhpValue + ?Sized),
    insensitive: bool,
) -> Result<PhpValue> {
    let output = if insensitive {
        php::str_ireplace(search, replacement, subject)
    } else {
        php::str_replace(search, replacement, subject)
    };
    upstream(output).map(|(value, _)| value)
}
