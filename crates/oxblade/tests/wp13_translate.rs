//! Compares the translator with Laravel 13 on the fixtures of `conformance/translate/`. Its
//! `generate.php` records them with PHP 8.4 and Laravel's own `Translator` and `MessageSelector`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
};

use oxblade::translate::{JsonTranslator, MessageSelector, Number, Translator};
use serde_json::Value;

/// The line whose index is the plural form: Laravel returns the form's own letter.
const FORMS: &str = "a|b|c|d|e|f|g";

macro_rules! records {
    ($file:literal) => {
        include_str!(concat!("../../../conformance/translate/", $file))
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a fixture record"))
            .collect::<Vec<_>>()
    };
}

/// A recorded number: an integer stays an integer, so that `:count` prints it as PHP does.
fn number(value: &Value) -> Number {
    if let Some(marker) = value.as_str() {
        return Number::Float(match marker {
            "NAN" => f64::NAN,
            "INF" => f64::INFINITY,
            "-INF" => f64::NEG_INFINITY,
            _ => panic!("unknown non-finite number: {marker}"),
        });
    }
    let number = value.as_number().expect("a number");
    match (number.as_i64(), number.as_u64()) {
        (Some(int), _) => Number::Int(int),
        (_, Some(int)) => Number::from(int),
        _ => Number::Float(number.as_f64().expect("a float")),
    }
}

/// The recorded replacement pairs, in their order.
fn replace(record: &Value) -> Vec<(&str, &str)> {
    record["replace"]
        .as_object()
        .map(|replace| {
            replace
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str(),
                        value.as_str().expect("a replacement is a string"),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Compares bytes: a fixture holds exactly what Laravel returned.
fn assert_same(actual: &str, expected: &str, what: &dyn fmt::Display) {
    assert!(
        actual.as_bytes() == expected.as_bytes(),
        "{what}\n  oxblade:  {actual:?}\n  laravel: {expected:?}"
    );
}

#[test]
fn selector_matches_laravel() {
    let selector = MessageSelector;
    let records = records!("selector.jsonl");
    for (index, record) in records.iter().enumerate() {
        let what = format!("record {index}: {record}");
        let locale = record["locale"].as_str().expect("a locale");
        let actual = selector.choose(
            record["line"].as_str().expect("a line"),
            number(&record["number"]),
            locale,
        );
        assert_same(
            &actual,
            record["expected"].as_str().expect("a string"),
            &what,
        );
    }
    // Every locale of Laravel's plural table is among them: the 280 it lists, and three it does not.
    let locales = records
        .iter()
        .filter(|record| record["line"] == FORMS)
        .map(|record| record["locale"].as_str().expect("a locale"))
        .collect::<BTreeSet<_>>();
    assert_eq!(locales.len(), 280 + 3);
}

#[derive(serde::Deserialize)]
struct TranslationSet {
    locale: String,
    fallback: Option<String>,
}

#[test]
fn translator_matches_laravel() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/translate/lang");
    let sets: BTreeMap<String, TranslationSet> =
        serde_json::from_str(include_str!("../../../conformance/translate/sets.json"))
            .expect("sets.json");
    let translators = sets
        .into_iter()
        .map(|(name, set)| {
            let translator =
                JsonTranslator::load(root.join(&name), set.locale).expect("the set's files load");
            let translator = match set.fallback {
                Some(fallback) => translator.with_fallback(fallback),
                None => translator,
            };
            (name, translator)
        })
        .collect::<BTreeMap<_, _>>();

    let records = records!("translator.jsonl");
    for (index, record) in records.iter().enumerate() {
        let translator = &translators[record["set"].as_str().expect("a set")];
        let key = record["key"].as_str().expect("a key");
        let locale = record["locale"].as_str();
        let replace = replace(record);
        let expected = &record["expected"];
        let what = format!("record {index}: {record}");
        match record["op"].as_str().expect("an operation") {
            "get" => assert_same(
                &translator.get(key, &replace, locale),
                expected.as_str().expect("a string"),
                &what,
            ),
            "choice" => {
                let actual = translator.choice(key, number(&record["number"]), &replace, locale);
                assert_same(&actual, expected.as_str().expect("a string"), &what);
            }
            "has" => assert_eq!(
                translator.has(key, locale),
                expected.as_bool().expect("a boolean"),
                "{what}"
            ),
            "has_for_locale" => {
                assert_eq!(
                    translator.has_for_locale(key, locale),
                    expected.as_bool().expect("a boolean"),
                    "{what}"
                );
            }
            operation => panic!("unknown operation {operation}"),
        }
    }
    // Every set's files are read.
    for name in translators.keys() {
        assert!(
            records.iter().any(|record| record["set"] == *name),
            "no record uses the set {name}"
        );
    }
}
