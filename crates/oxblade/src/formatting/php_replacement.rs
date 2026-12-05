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

    let searches = if search_is_list {
        search.entries().map(|(_, item)| text(item)).collect()
    } else {
        vec![text(search)]
    };
    let replacements: Vec<_> = if replace_is_list {
        replacement
            .entries()
            .take(searches.len())
            .map(|(_, item)| text(item))
            .collect()
    } else {
        vec![text(replacement)]
    };
    let apply = |value: &super::php_values::PhpView<'_>| -> Result<PhpValue> {
        let mut current = text(value);
        for (index, search) in searches.iter().enumerate() {
            if search.is_empty() {
                continue;
            }
            let replacement = replacements
                .get(if replace_is_list { index } else { 0 })
                .map_or("", |text| text.as_ref());
            let scan = || limits.charge_work(current.len().saturating_add(search.len()));
            scan()?;
            if !replacement.is_empty() {
                // A short replacement lets the upstream matcher count the
                // case-insensitive hits without growing the subject.
                let matches = if insensitive {
                    upstream(php::str_ireplace(search.as_ref(), "", current.as_ref()))?.1
                } else {
                    current.matches(search.as_ref()).count()
                };
                scan()?;
                limits.charge_work(
                    current
                        .len()
                        .saturating_sub(matches.saturating_mul(search.len()))
                        .saturating_add(matches.saturating_mul(replacement.len())),
                )?;
            }
            let PhpValue::String(updated) =
                upstream_replace(search.as_ref(), replacement, current.as_ref(), insensitive)?
            else {
                return Err(super::render_error("expected a string replacement result"));
            };
            current = Cow::Owned(updated);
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
