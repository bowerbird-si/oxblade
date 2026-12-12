#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::formatting::{function, function_with_clock, method, property};
use oxblade::value::{Arg, Value};

#[cfg(feature = "markdown")]
#[path = "../../../conformance/markdown/check.rs"]
mod markdown_corpus;

fn call<'a>(name: &str, values: Vec<Value<'a>>) -> Value<'a> {
    function(name, values.into_iter().map(Arg::Value).collect())
        .unwrap_or_else(|| panic!("missing formatting function {name}"))
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn invoke<'a>(receiver: &Value<'a>, name: &str, values: Vec<Value<'a>>) -> Value<'a> {
    method(name, receiver, values.into_iter().map(Arg::Value).collect())
        .unwrap_or_else(|| panic!("missing formatting method {name}"))
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn str(value: &str) -> Value<'_> {
    Value::string(value)
}

fn assert_text(value: Value<'_>, expected: &str) {
    match value {
        Value::Str(value) => assert_eq!(value, expected),
        other => panic!("expected {expected:?}; got {other:?}"),
    }
}

#[test]
fn number_examples_and_php_oracle_fixture() {
    use Value::{Float, Int};
    for (name, args, expected) in [
        ("number_format", vec![Int(1_234_567)], "1,234,567"),
        ("number_format", vec![Float(1999.5), Int(2)], "1,999.50"),
        (
            "number_format",
            vec![Float(1999.5), Int(2), str(","), str(".")],
            "1.999,50",
        ),
        ("number_format", vec![Float(2.675), Int(2)], "2.68"),
        ("number_format", vec![Float(1.005), Int(2)], "1.01"),
        // laravel-rust-format/conformance/expected/php8.4-icu76/php.json, number_format-default
        (
            "number_format",
            vec![Float(f64::from_bits(0x4004_0000_0000_0000))],
            "3",
        ),
        ("php::number_format", vec![Int(1234), Int(-2)], "1,200"),
        (
            "php::number_format_with",
            vec![Float(3.2), Int(1), str(":")],
            "3:2",
        ),
        ("number::format", vec![Float(12.3456)], "12.346"),
        ("number::format_with", vec![Float(12.3), Int(2)], "12.30"),
        ("number::file_size", vec![Int(1_048_576)], "1 MB"),
        (
            "number::file_size_with",
            vec![Int(1_048_576), Int(1)],
            "1.0 MB",
        ),
        ("number::percentage", vec![Float(12.34), Int(1)], "12.3%"),
        (
            "number::percentage_with",
            vec![Float(12.34), Value::Null, Int(1)],
            "12.3%",
        ),
        ("number::abbreviate", vec![Int(545_923)], "546K"),
        (
            "number::abbreviate_with",
            vec![Int(545_923), Int(1)],
            "545.9K",
        ),
        ("number::for_humans", vec![Int(1000)], "1 thousand"),
        (
            "number::for_humans_with",
            vec![Int(1000), Value::Null, Value::Null, Value::Bool(true)],
            "1K",
        ),
        (
            "number::currency",
            vec![Float(1234.5), str("JPY")],
            "¥1,234",
        ),
        (
            "number::currency_with",
            vec![Float(1234.5), str("USD"), Int(1), Int(76)],
            "$1,234.5",
        ),
        ("number::ordinal", vec![Int(23)], "23rd"),
    ] {
        assert_text(call(name, args), expected);
    }
    assert!(matches!(
        call("round", vec![Float(7.66), Int(1)]),
        Float(7.7)
    ));
    assert!(matches!(call("php::round", vec![Float(-2.5)]), Float(-3.0)));
    assert_text(invoke(&Int(1_048_576), "file_size", vec![]), "1 MB");
    assert_text(invoke(&Float(12.34), "percentage", vec![Int(1)]), "12.3%");
    assert!(matches!(call("number::trim", vec![Float(12.0)]), Int(12)));
    assert!(matches!(
        call("number::clamp", vec![Int(25), Int(0), Float(10.0)]),
        Float(10.0)
    ));
    for name in ["number::pairs", "number::pairs_with"] {
        let result = call(name, vec![Int(10), Int(5)]);
        let Value::List(pairs) = result else {
            panic!("{result:?}")
        };
        assert_eq!(pairs.len(), 3);
        assert!(
            matches!(&pairs[1], Value::List(pair) if matches!(pair.as_slice(), [Int(5), Int(9)]))
        );
    }
}

#[test]
fn str_examples_and_fluent_replacement() {
    let title = "The 25 best cities for remote work in 2027";
    assert_text(
        call("str::limit", vec![str(title), Value::Int(30)]),
        "The 25 best cities for remote...",
    );
    assert_text(
        call("str::words", vec![str(title), Value::Int(4)]),
        "The 25 best cities...",
    );
    assert_text(
        invoke(&str(title), "slug", vec![]),
        "the-25-best-cities-for-remote-work-in-2027",
    );
    assert_text(call("str::title", vec![str("são paulo")]), "São Paulo");
    assert_text(
        call("str::headline", vec![str("cost_of_living")]),
        "Cost Of Living",
    );
    assert_text(
        call("str::plural", vec![str("city"), Value::Int(1234)]),
        "cities",
    );
    let slug = str("public-library-card");
    let spaced = invoke(&slug, "replace", vec![str("-"), str(" ")]);
    assert_text(invoke(&spaced, "title", vec![]), "Public Library Card");
    assert_text(
        call("str::replace", vec![str("-"), str(" "), slug]),
        "public library card",
    );
}

#[test]
fn str_transforms() {
    use Value::{Bool, Int, List, Map, Null};
    let word_map = || {
        Map([("a".into(), str("x")), ("b".into(), str("y"))]
            .into_iter()
            .collect())
    };
    for (name, args, expected) in [
        ("upper", vec![str("straße")], "STRASSE"),
        ("lower", vec![str("ÉCOLE")], "école"),
        ("ucfirst", vec![str("école")], "École"),
        ("lcfirst", vec![str("ÉCOLE")], "éCOLE"),
        ("ucwords", vec![str("hello world")], "Hello World"),
        (
            "ucwords_with",
            vec![str("hello-world"), str("-")],
            "Hello-World",
        ),
        ("ascii", vec![str("Café")], "Cafe"),
        ("ascii_with", vec![str("Schröder"), str("de")], "Schroeder"),
        ("slug", vec![str("Café Mañana & Co.")], "cafe-manana-co"),
        (
            "slug_with",
            vec![str("Café Mañana"), str("_")],
            "cafe_manana",
        ),
        ("limit_with", vec![str("東京"), Int(2), str("!")], "東!"),
        (
            "words_with",
            vec![str("one two three"), Int(2), str("!")],
            "one two!",
        ),
        ("plural_with_count", vec![str("city"), Int(2)], "2 cities"),
        ("pluralize", vec![str("criterion")], "criteria"),
        ("singular", vec![str("cities")], "city"),
        ("plural_studly", vec![str("UserCity"), Int(2)], "UserCities"),
        ("plural_pascal", vec![str("UserCity"), Int(2)], "UserCities"),
        ("camel", vec![str("user_name")], "userName"),
        ("kebab", vec![str("UserName")], "user-name"),
        ("snake", vec![str("UserName")], "user_name"),
        ("snake_with", vec![str("UserName"), str(".")], "user.name"),
        ("studly", vec![str("user_name")], "UserName"),
        (
            "studly_with",
            vec![str("user name"), Bool(false)],
            "UserName",
        ),
        ("pascal", vec![str("user-name")], "UserName"),
        (
            "pascal_with",
            vec![str("user name"), Bool(false)],
            "UserName",
        ),
        ("convert_case", vec![str("Straße")], "strasse"),
        ("convert_case_with", vec![str("Straße"), Int(4)], "STRAßE"),
        ("initials", vec![str("Ana Silva")], "AS"),
        ("initials_with", vec![str("ana silva"), Bool(true)], "AS"),
        ("apa", vec![str("war and peace")], "War and Peace"),
        ("deduplicate", vec![str("a   b")], "a b"),
        ("deduplicate_with", vec![str("a---b"), str("-")], "a-b"),
        (
            "replace_with",
            vec![str("ABC"), str("x"), str("Abc"), Bool(false)],
            "x",
        ),
        (
            "replace_many",
            vec![
                List(vec![str("a"), str("b")]),
                List(vec![str("b"), str("c")]),
                str("aba"),
            ],
            "ccc",
        ),
        (
            "replace_array",
            vec![str("?"), List(vec![str("a"), str("b")]), str("?+?")],
            "a+b",
        ),
        ("replace_first", vec![str("a"), str("b"), str("aa")], "ba"),
        ("replace_last", vec![str("a"), str("b"), str("aa")], "ab"),
        ("replace_start", vec![str("a"), str("b"), str("aa")], "ba"),
        ("replace_end", vec![str("a"), str("b"), str("aa")], "ab"),
        ("remove", vec![str("-"), str("a-b")], "ab"),
        (
            "remove_with",
            vec![List(vec![str("-"), str("!")]), str("a-b!")],
            "ab",
        ),
        ("swap", vec![word_map(), str("abab")], "xyxy"),
        ("to_base64", vec![str("hello")], "aGVsbG8="),
        ("from_base64", vec![str("aGVsbG8=")], "hello"),
        (
            "from_base64_with",
            vec![str("aGVsbG8="), Bool(true)],
            "hello",
        ),
        ("transliterate", vec![str("Café")], "Cafe"),
        ("transliterate_with", vec![str("Café"), Null], "Cafe"),
        ("trim", vec![str(" a ")], "a"),
        ("ltrim", vec![str(" a ")], "a "),
        ("rtrim", vec![str(" a ")], " a"),
        ("trim_with", vec![str("-a-"), str("-")], "a"),
        ("ltrim_with", vec![str("-a-"), str("-")], "a-"),
        ("rtrim_with", vec![str("-a-"), str("-")], "-a"),
        ("squish", vec![str(" a   b ")], "a b"),
        ("numbers", vec![str("a1b2")], "12"),
        ("reverse", vec![str("aé")], "éa"),
        ("mask", vec![str("abc"), str("*"), Int(1)], "a**"),
        (
            "mask_with",
            vec![str("abc"), str("*"), Int(1), Int(1)],
            "a*c",
        ),
        ("pad_both", vec![str("x"), Int(3)], " x "),
        ("pad_both_with", vec![str("x"), Int(3), str("-")], "-x-"),
        ("pad_left", vec![str("x"), Int(2)], " x"),
        ("pad_left_with", vec![str("x"), Int(2), str("-")], "-x"),
        ("pad_right", vec![str("x"), Int(2)], "x "),
        ("pad_right_with", vec![str("x"), Int(2), str("-")], "x-"),
        ("repeat", vec![str("ab"), Int(2)], "abab"),
        ("word_wrap", vec![str("one two")], "one two"),
        (
            "word_wrap_with",
            vec![str("one two"), Int(3), str("|")],
            "one|two",
        ),
    ] {
        let path = format!("str::{name}");
        let result = call(&path, args);
        assert!(
            matches!(&result, Value::Str(actual) if actual == expected),
            "{path}: {result:?} != {expected:?}"
        );
    }
    assert!(matches!(call("str::ucsplit", vec![str("FooBar")]), List(parts) if parts.len() == 2));
    assert!(matches!(
        call("str::word_count", vec![str("one two")]),
        Int(2)
    ));
    assert!(matches!(
        call("str::word_count_with", vec![str("one two"), str("-")]),
        Int(2)
    ));
    assert!(matches!(call("str::flush_cache", vec![]), Null));
}

#[test]
fn php_casts_sprintf_and_ordered_arrays() {
    use Value::{Bool, Float, Int, List, Map, Null};
    assert_text(call("php::echo", vec![Float(0.1 + 0.2)]), "0.3");
    assert_text(call("php::echo", vec![Null]), "");
    assert_text(call("php::echo", vec![Bool(true)]), "1");
    assert_text(call("php::echo", vec![Int(7)]), "7");
    assert_text(call("php::echo", vec![str("text")]), "text");
    assert!(matches!(call("php::intval", vec![str("12abc")]), Int(12)));
    assert!(matches!(call("php::boolval", vec![str("0")]), Bool(false)));
    assert!(matches!(
        call("php::floatval", vec![str("12.50")]),
        Float(12.5)
    ));
    assert!(matches!(
        call("php::loose_eq", vec![str("01"), str("1")]),
        Bool(true)
    ));
    assert_text(call("php::strval", vec![Bool(true)]), "1");
    assert_text(
        call(
            "php::sprintf",
            vec![str("%s has %d coworkings"), str("Lisbon"), Int(42)],
        ),
        "Lisbon has 42 coworkings",
    );
    assert_text(
        call("php::sprintf", vec![str("%.2f"), Float(2.675)]),
        "2.67",
    );
    assert!(
        matches!(call("php::sprintf_bytes", vec![str("%c"), Int(255)]), List(bytes) if matches!(bytes.as_slice(), [Int(255)]))
    );
    let borrowed = serde_json::json!({"é": "a/b"});
    let input = List(vec![Int(0), str("00"), Value::Json(&borrowed)]);
    let filtered = call("php::array_filter", vec![input]);
    assert!(matches!(&filtered, Map(map) if map.keys().map(String::as_str).eq(["1", "2"])));
    let flags = Int(64 | 256);
    assert_text(
        call("php::json_encode", vec![filtered.clone(), flags.clone()]),
        r#"{"1":"00","2":{"é":"a/b"}}"#,
    );
    let list = call("php::array_values", vec![filtered]);
    assert_text(
        call("php::json_encode", vec![list, flags]),
        r#"["00",{"é":"a/b"}]"#,
    );
    for (name, input, expected) in [
        ("php::ucfirst", "hello", "Hello"),
        ("php::lcfirst", "HELLO", "hELLO"),
        ("php::ucwords", "hello world", "Hello World"),
        ("php::strtolower", "ÉCOLE", "École"),
        ("php::strtoupper", "école", "éCOLE"),
    ] {
        assert_text(call(name, vec![str(input)]), expected);
    }
    assert_text(
        call("php::ucwords_with", vec![str("hello-world"), str("-")]),
        "Hello-World",
    );
}

#[test]
fn date_examples_use_the_render_clock_and_keep_the_zone() {
    let clock = || "2026-12-04T12:00:00+00:00[UTC]".parse().unwrap();
    let date = function_with_clock(
        "date",
        vec![Arg::Value(str("2026-11-20T12:00:00Z"))],
        &clock,
    )
    .unwrap()
    .unwrap();
    assert_text(invoke(&date, "format", vec![str("j M Y")]), "20 Nov 2026");
    assert_text(invoke(&date, "diff_for_humans", vec![]), "2 weeks ago");
    assert_text(invoke(&date, "to_date_string", vec![]), "2026-11-20");
    assert!(matches!(
        invoke(&date, "is_past", vec![]),
        Value::Bool(true)
    ));
    assert!(matches!(
        invoke(&date, "is_future", vec![]),
        Value::Bool(false)
    ));
    let later = invoke(&date, "add_days", vec![Value::Int(30)]);
    assert_text(invoke(&later, "format", vec![str("D j M")]), "Sun 20 Dec");
    let earlier = invoke(&later, "sub_days", vec![Value::Int(30)]);
    assert_text(invoke(&earlier, "to_date_string", vec![]), "2026-11-20");
    let now = function_with_clock("now", vec![], &clock).unwrap().unwrap();
    assert_text(invoke(&now, "to_date_string", vec![]), "2026-12-04");
    for (name, expected) in [
        ("year", 2026),
        ("month", 11),
        ("day", 20),
        ("hour", 12),
        ("minute", 0),
        ("second", 0),
        ("timestamp", 1795176000),
    ] {
        assert!(
            matches!(property(name, &date), Some(Ok(Value::Int(actual))) if actual == expected)
        );
    }
    let zoned = call(
        "date",
        vec![str("2026-12-03T14:30:07.123456+01:00[Europe/Amsterdam]")],
    );
    for (name, expected) in [
        ("to_iso8601_string", "2026-12-03T14:30:07+01:00"),
        ("to_iso_string", "2026-12-03T13:30:07.123456Z"),
        ("to_time_string", "14:30:07"),
        ("to_date_time_string", "2026-12-03 14:30:07"),
        ("to_atom_string", "2026-12-03T14:30:07+01:00"),
        ("to_rfc2822_string", "Thu, 03 Dec 2026 14:30:07 +0100"),
        ("to_formatted_date_string", "Dec 3, 2026"),
        ("to_day_date_time_string", "Thu, Dec 3, 2026 2:30 PM"),
        ("to_cookie_string", "Thursday, 03-Dec-2026 14:30:07 CET"),
        ("to_rss_string", "Thu, 03 Dec 2026 14:30:07 +0100"),
        ("to_w3c_string", "2026-12-03T14:30:07+01:00"),
    ] {
        assert_text(invoke(&zoned, name, vec![]), expected);
    }
    let fixed = call("date", vec![str("2026-12-03T14:30:07+01:00")]);
    assert_text(
        invoke(&fixed, "to_iso8601_string", vec![]),
        "2026-12-03T14:30:07+01:00",
    );
}

#[test]
fn dispatch_distinguishes_unknown_calls_and_bad_arguments() {
    assert!(function("str::unknown", vec![]).is_none());
    assert!(function("number::unknown", vec![]).is_none());
    assert!(function("php::unknown", vec![]).is_none());
    assert!(method("unknown", &str(""), vec![]).is_none());
    for (name, args) in [
        ("number_format", vec![Arg::Value(str("20"))]),
        ("str::limit", vec![]),
        (
            "round",
            vec![Arg::Value(Value::Int(1)), Arg::Value(Value::Int(i64::MAX))],
        ),
        (
            "date",
            vec![Arg::Value(str("2026-12-03T14:00:00+01:00[Invalid/Name]"))],
        ),
        ("now", vec![]),
    ] {
        assert!(function(name, args).unwrap().is_err(), "{name}");
    }
    let date = call("date", vec![str("2026-12-03")]);
    assert!(method("is_past", &date, vec![]).unwrap().is_err());
    assert!(
        method("add_days", &date, vec![Arg::Value(Value::Int(i64::MAX))])
            .unwrap()
            .is_err()
    );
}

#[test]
fn str_after_example() {
    assert_text(
        invoke(&str("ana@example.com"), "after", vec![str("@")]),
        "example.com",
    );
}

#[test]
fn str_after_last_example() {
    assert_text(
        call("str::after_last", vec![str("one/two/three"), str("/")]),
        "three",
    );
}

#[test]
fn str_append_example() {
    assert_text(
        invoke(&str("Public Library Card"), "append", vec![str("!")]),
        "Public Library Card!",
    );
}

#[test]
fn number_parse_spell_and_locale() {
    use Value::{Bool, Float, Int, Null};
    assert_text(call("number::spell", vec![Int(12)]), "twelve");
    assert_text(
        call("number::spell_with", vec![Int(12), Null, Int(10)]),
        "12",
    );
    assert_text(call("number::spell_ordinal", vec![Int(12)]), "twelfth");
    assert!(matches!(
        call("number::parse", vec![str(".75")]),
        Float(0.75)
    ));
    assert!(matches!(
        call("number::parse_with", vec![str("2147483648"), Int(1)]),
        Bool(false)
    ));
    assert!(matches!(
        call("number::parse_with", vec![str("2147483648"), Int(2)]),
        Int(2147483648)
    ));
    assert!(matches!(
        call("number::parse_int", vec![str("1,234")]),
        Int(1234)
    ));
    assert!(matches!(
        call("number::parse_float", vec![str("1,234.5")]),
        Float(1234.5)
    ));
    assert_text(
        call("number::format", vec![Float(12.5), Int(2), Null, str("fr")]),
        "12,50",
    );
}

#[test]
fn carbon_calendar_arithmetic_and_localization() {
    use Value::{Bool, Float, Int};
    let date = call("date", vec![str("2024-01-31T14:30:00Z")]);
    let overflow = invoke(&date, "add_months", vec![Int(1)]);
    assert_text(invoke(&overflow, "to_date_string", vec![]), "2024-03-02");
    let clamped = invoke(&date, "add_months_no_overflow", vec![Int(1)]);
    assert_text(invoke(&clamped, "to_date_string", vec![]), "2024-02-29");
    let start = invoke(&clamped, "start_of_month", vec![]);
    assert_text(
        invoke(&start, "to_date_time_string", vec![]),
        "2024-02-01 00:00:00",
    );
    assert!(matches!(
        property("days_in_month", &start),
        Some(Ok(Int(29)))
    ));
    assert!(matches!(
        invoke(&start, "is_same_month", vec![clamped.clone()]),
        Bool(true)
    ));
    assert!(matches!(
        invoke(&start, "diff_in_days", vec![clamped.clone()]),
        Float(28.604166666666668)
    ));
    assert!(matches!(
        invoke(&start, "lt", vec![clamped.clone()]),
        Bool(true)
    ));
    assert!(matches!(
        invoke(&start, "nth_of_month", vec![Int(5), Int(1)]),
        Bool(false)
    ));
    assert_text(
        invoke(&clamped, "iso_format", vec![str("dddd, MMMM Do [at] LT")]),
        "Thursday, February 29th at 2:30 PM",
    );
    let russian = invoke(&clamped, "locale", vec![str("ru")]);
    assert_text(invoke(&russian, "locale", vec![]), "ru");
    assert_text(
        invoke(&russian, "translated_format", vec![str("j F")]),
        "29 февраля",
    );
    let french = invoke(&clamped, "locale", vec![str("fr")]);
    assert_text(
        invoke(&french, "calendar", vec![clamped.clone()]),
        "Aujourd’hui à 14:30",
    );
}

#[test]
fn php_string_helpers() {
    use Value::{Bool, Int, List, Map};
    let translations = || {
        Map([("a".into(), str("x")), ("b".into(), str("y"))]
            .into_iter()
            .collect())
    };
    for (name, args, expected) in [
        ("nl2br", vec![str("a\nb")], "a<br />\nb"),
        ("nl2br_with", vec![str("a\nb"), Bool(false)], "a<br>\nb"),
        ("str_pad", vec![str("é"), Int(3)], "é "),
        (
            "str_pad_with",
            vec![str("x"), Int(4), str("-"), Int(2)],
            "-x--",
        ),
        ("mb_str_pad", vec![str("é"), Int(3)], "é  "),
        (
            "mb_str_pad_with",
            vec![str("é"), Int(2), str("-"), Int(0)],
            "-é",
        ),
        ("wordwrap", vec![str("one two")], "one two"),
        (
            "wordwrap_with",
            vec![str("one two"), Int(3), str("|")],
            "one|two",
        ),
        ("trim", vec![str(" x ")], "x"),
        ("trim_with", vec![str("-x-"), str("-")], "x"),
        ("ltrim", vec![str(" x ")], "x "),
        ("ltrim_with", vec![str("-x-"), str("-")], "x-"),
        ("rtrim", vec![str(" x ")], " x"),
        ("rtrim_with", vec![str("-x-"), str("-")], "-x"),
        ("str_repeat", vec![str("ab"), Int(2)], "abab"),
        ("strrev", vec![str("abc")], "cba"),
        ("substr", vec![str("abcdef"), Int(-3), Int(2)], "de"),
        ("mb_substr", vec![str("aéz"), Int(1), Int(1)], "é"),
        (
            "mb_strimwidth",
            vec![str("東京"), Int(0), Int(3), str("!")],
            "東!",
        ),
        (
            "implode",
            vec![str(","), List(vec![str("a"), str("b")])],
            "a,b",
        ),
        ("addslashes", vec![str("a'b")], "a\\'b"),
        ("stripslashes", vec![str("a\\'b")], "a'b"),
        ("quotemeta", vec![str("a.b")], "a\\.b"),
        ("urlencode", vec![str("a b")], "a+b"),
        ("rawurlencode", vec![str("a b")], "a%20b"),
        ("urldecode", vec![str("a+b")], "a b"),
        ("rawurldecode", vec![str("a+b")], "a+b"),
        ("http_build_query", vec![List(vec![str("a b")])], "0=a+b"),
        (
            "http_build_query_with",
            vec![List(vec![str("a b")]), str("x"), str("&"), Int(2)],
            "x0=a%20b",
        ),
        ("base64_encode", vec![str("hello")], "aGVsbG8="),
        ("base64_decode", vec![str("aGVsbG8=")], "hello"),
        (
            "base64_decode_with",
            vec![str("aGVsbG8="), Bool(true)],
            "hello",
        ),
        ("bin2hex", vec![str("é")], "c3a9"),
        ("strtr", vec![str("ab"), translations()], "xy"),
        ("str_replace", vec![str("aa"), str("x"), str("BAaa")], "BAx"),
        (
            "str_ireplace",
            vec![str("aa"), str("x"), str("BAaa")],
            "Bxa",
        ),
        ("strip_tags", vec![str("<b>text</b>")], "text"),
        ("htmlspecialchars", vec![str("<b>")], "&lt;b&gt;"),
        ("htmlspecialchars_with", vec![str("'"), Int(0)], "'"),
        ("htmlspecialchars_decode", vec![str("&gt;")], ">"),
        (
            "htmlspecialchars_decode_with",
            vec![str("&gt;"), Int(0)],
            ">",
        ),
        ("html_entity_decode", vec![str("&eacute;")], "é"),
        (
            "html_entity_decode_with",
            vec![str("&eacute;"), Int(0)],
            "é",
        ),
        ("htmlentities", vec![str("é")], "&eacute;"),
        ("htmlentities_with", vec![str("é"), Int(0)], "&eacute;"),
        ("e", vec![str("<b>")], "&lt;b&gt;"),
        ("e_with", vec![str("&amp;"), Bool(false)], "&amp;"),
    ] {
        let path = format!("php::{name}");
        let result = call(&path, args);
        assert!(
            matches!(&result, Value::Str(actual) if actual == expected),
            "{path}: {result:?} != {expected:?}"
        );
    }
    for (name, args, expected) in [
        ("strlen", vec![str("é")], 2),
        ("mb_strlen", vec![str("é")], 1),
        ("mb_strwidth", vec![str("東")], 2),
        ("str_word_count", vec![str("one two")], 2),
        ("crc32", vec![str("abc")], 891568578),
    ] {
        assert!(matches!(call(&format!("php::{name}"), args), Int(actual) if actual == expected));
    }
    assert!(
        matches!(call("php::mb_str_split", vec![str("éa")]), List(values) if values.len() == 2)
    );
    assert!(
        matches!(call("php::explode", vec![str("-"), str("a-b")]), List(values) if values.len() == 2)
    );
    assert!(
        function(
            "php::substr",
            vec![Arg::Value(str("é")), Arg::Value(Int(1))]
        )
        .unwrap()
        .is_err()
    );
}

#[test]
fn strict_transliteration_accepts_a_callable() {
    struct Transliterate;
    impl<'a> oxblade::value::Callable<'a> for Transliterate {
        fn call(&mut self, args: &[Value<'a>]) -> oxblade::error::Result<Value<'a>> {
            assert!(matches!(args, [Value::Str(value)] if value == "東京"));
            Ok(Value::string("Tokyo"))
        }
    }
    assert_text(
        function(
            "str::transliterate_strict",
            vec![Arg::Value(str("東京")), Arg::Closure(&mut Transliterate)],
        )
        .unwrap()
        .unwrap(),
        "Tokyo",
    );
}

#[test]
fn render_uses_formatting_and_the_configured_clock() {
    use oxblade::engine::Environment;
    use oxblade::loader::{Loader, Source};
    use std::sync::Arc;

    struct TemplateLoader;

    impl Loader for TemplateLoader {
        fn load(&self, name: &str) -> oxblade::error::Result<Source> {
            Ok(Source::new(
                name,
                concat!(
                    "{{ now().year }} | {{ date('2026-11-20T12:00:00Z').diff_for_humans() }} | ",
                    "{{ 'public-library-card'.replace('-', ' ').title() }} | ",
                    "{{ number_format(2.675, 2) }} | {{ php::sprintf('%s has %d coworkings', 'Lisbon', 42) }}"
                ),
            ))
        }
    }

    let env = Environment::builder(TemplateLoader)
        .clock(Arc::new(|| {
            "2026-12-04T12:00:00+00:00[UTC]".parse().unwrap()
        }))
        .build();
    assert_eq!(
        env.render("formatting", Default::default()).unwrap(),
        "2026 | 2 weeks ago | Public Library Card | 2.68 | Lisbon has 42 coworkings"
    );
}

#[test]
fn str_length_counts_characters() {
    assert!(matches!(call("str::length", vec![str("é")]), Value::Int(1)));
}

#[cfg(feature = "markdown")]
#[test]
fn markdown_formats_block_and_inline_markup() {
    for (name, expected) in [
        ("markdown", "<p><strong>bold</strong></p>\n"),
        ("inline_markdown", "<strong>bold</strong>\n"),
    ] {
        assert_text(
            call(&format!("str::{name}"), vec![str("**bold**")]),
            expected,
        );
        assert_text(invoke(&str("**bold**"), name, vec![]), expected);
    }
}

#[cfg(feature = "markdown")]
#[test]
fn markdown_helpers_match_laravel_differential() {
    for helper in ["markdown", "inline_markdown"] {
        let name = format!("str::{helper}");
        markdown_corpus::check(helper, |input| match call(&name, vec![str(input)]) {
            Value::Str(value) => value.to_string(),
            other => panic!("expected Markdown text, got {other:?}"),
        });
    }
}

#[test]
fn oversized_repeat_is_a_core_error() {
    let args = vec![Arg::Value(str("東京")), Arg::Value(Value::Int(i64::MAX))];
    let error = function("str::repeat", args).unwrap().unwrap_err();
    assert!(error.message.contains("too large"), "{error}");
}

#[test]
fn formatting_errors_include_the_call_span() {
    use oxblade::engine::Environment;
    use oxblade::error::{ErrorKind, Result};
    use oxblade::loader::{Loader, Source};

    struct TemplateLoader(&'static str);

    impl Loader for TemplateLoader {
        fn load(&self, name: &str) -> Result<Source> {
            Ok(Source::new(name, format!("prefix {{{{ {} }}}}", self.0)))
        }
    }

    // Sizes past the render output limit fail before the formatter allocates (WP21); the rest are the
    // formatter's own errors.
    for (expression, kind, message) in [
        (
            "'x'.append(false)",
            ErrorKind::Render,
            "string, character, or number",
        ),
        ("php::substr('é', 1)", ErrorKind::Render, "utf-8"),
        (
            "php::base64_decode('/w==', true)",
            ErrorKind::Render,
            "utf-8",
        ),
        (
            "php::str_pad('x', 9223372036854775807, 'é')",
            ErrorKind::Limit,
            "output limit",
        ),
        (
            "'東京'.pad_right(9223372036854775807, 'é')",
            ErrorKind::Limit,
            "output limit",
        ),
        ("str::match('/[/', 'a')", ErrorKind::Render, "pattern"),
        ("str::match('/./', 'é')", ErrorKind::Render, "UTF-8"),
        ("date('9999-12-31T23:59:59')", ErrorKind::Render, "range"),
        (
            "date('9999-12-30').add_days(100)",
            ErrorKind::Render,
            "range",
        ),
        (
            "number::format(1, None, None, 'invalid')",
            ErrorKind::Render,
            "locale",
        ),
    ] {
        let env = Environment::builder(TemplateLoader(expression)).build();
        let error = env.render("formatting", Default::default()).unwrap_err();
        assert_eq!(error.kind, kind, "{expression}: {error}");
        let span = error.span.expect("formatting error has a call span");
        assert_eq!(span.start, 10, "{expression}: {error}");
        assert_eq!(
            span.end as usize,
            10 + expression.len(),
            "{expression}: {error}"
        );
        assert!(
            error
                .message
                .to_lowercase()
                .contains(&message.to_lowercase()),
            "{expression}: {error}"
        );
    }
}

#[test]
fn base64_and_bin2hex_enforce_output_limit() {
    use oxblade::engine::{Environment, Limits, Options};
    use oxblade::error::{ErrorKind, LimitKind};
    use oxblade::loader::MemoryLoader;
    use oxblade::value::ValueMap;

    const DEFAULT_OUTPUT: usize = 8 * 1024 * 1024;
    let exact_base64 = "a".repeat((DEFAULT_OUTPUT / 4) * 3);
    let over_base64 = "a".repeat((DEFAULT_OUTPUT / 4) * 3 + 1);

    for name in ["str::to_base64", "php::base64_encode"] {
        let value = function(name, vec![Arg::Value(Value::string(exact_base64.as_str()))])
            .unwrap()
            .unwrap();
        assert_eq!(value.as_str().map(str::len), Some(DEFAULT_OUTPUT), "{name}");

        let error = function(name, vec![Arg::Value(Value::string(over_base64.as_str()))])
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{name}: {error}");
        assert_eq!(
            error.limit_kind(),
            Some(LimitKind::Output),
            "{name}: {error}"
        );
    }

    let receiver = Value::string(exact_base64.as_str());
    let value = method("to_base64", &receiver, vec![]).unwrap().unwrap();
    assert_eq!(value.as_str().map(str::len), Some(DEFAULT_OUTPUT));

    let over_receiver = Value::string(over_base64.as_str());
    let error = method("to_base64", &over_receiver, vec![])
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert_eq!(error.limit_kind(), Some(LimitKind::Output), "{error}");

    let exact_hex = "a".repeat(DEFAULT_OUTPUT / 2);
    let over_hex = "a".repeat(DEFAULT_OUTPUT / 2 + 1);
    let value = function(
        "php::bin2hex",
        vec![Arg::Value(Value::string(exact_hex.as_str()))],
    )
    .unwrap()
    .unwrap();
    assert_eq!(value.as_str().map(str::len), Some(DEFAULT_OUTPUT));

    let error = function(
        "php::bin2hex",
        vec![Arg::Value(Value::string(over_hex.as_str()))],
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert_eq!(error.limit_kind(), Some(LimitKind::Output), "{error}");

    let render = |template: &str, text: &str, output: usize| {
        let env = Environment::builder(MemoryLoader::new().view("v", template))
            .options(Options::default().with_limits(Limits::default().with_output(output)))
            .build();
        let data = ValueMap::from([("text".into(), Value::string(text))]);
        env.render("v", data)
    };

    for template in [
        "{{ str::to_base64(text).len() }}",
        "{{ text.to_base64().len() }}",
        "{{ php::base64_encode(text).len() }}",
    ] {
        assert_eq!(render(template, "abcdef", 8).unwrap(), "8", "{template}");
        let error = render(template, "abcdefg", 8).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{template}: {error}");
        assert_eq!(
            error.limit_kind(),
            Some(LimitKind::Output),
            "{template}: {error}"
        );
    }

    assert_eq!(
        render("1234{{ str::to_base64(text).len() }}", "abc", 8).unwrap(),
        "12344"
    );
    let error = render("1234{{ str::to_base64(text).len() }}", "abcd", 8).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert_eq!(error.limit_kind(), Some(LimitKind::Output), "{error}");

    assert_eq!(
        render("{{ php::bin2hex(text).len() }}", "abcd", 8).unwrap(),
        "8"
    );
    let error = render("{{ php::bin2hex(text).len() }}", "abcde", 8).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert_eq!(error.limit_kind(), Some(LimitKind::Output), "{error}");
}
