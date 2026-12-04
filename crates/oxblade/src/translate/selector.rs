//! Laravel's `Illuminate\Translation\MessageSelector`: which plural form a number takes.

use std::cmp::Ordering;

use laravel_rust_format_core::{PhpNumber, php};

use super::Number;

/// Laravel's `MessageSelector`: chooses the form of a translation line for a number.
///
/// A line holds its forms separated by `|`. A form may open with a condition naming the numbers
/// it takes: `{0}` one number, `[2,*]` from 2 up, `[1,19]` a closed range. The first condition
/// that matches wins and PHP's `trim` applies to its text. Otherwise every condition is dropped
/// and the locale's plural rule picks the form by index ([`plural_index`](Self::plural_index)).
/// A line with one form, or an index past the last form, gives its first form.
///
/// ```
/// use oxblade::translate::{MessageSelector, Number};
///
/// let selector = MessageSelector;
/// let line = "{0} No cities|{1} One city|[2,*] :count cities";
/// assert_eq!(selector.choose(line, Number::from(1), "en"), "One city");
/// assert_eq!(selector.choose(line, Number::from(14), "en"), ":count cities");
/// // Conditions compare the number as given; only the plural rule drops its sign.
/// assert_eq!(selector.choose(line, Number::from(-3), "en"), " One city");
/// assert_eq!(selector.choose("one|many", Number::from(-21), "ru"), "one");
/// assert_eq!(selector.choose("one|many", Number::from(21), "en"), "many");
/// assert_eq!(selector.choose("one|many", Number::from(21), "ru"), "one");
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct MessageSelector;

impl MessageSelector {
    /// Laravel's `MessageSelector::choose`: the form of `line` for `number` in `locale`.
    pub fn choose(&self, line: &str, number: Number, locale: &str) -> String {
        select(line, number, Some(locale))
    }

    /// Laravel's `MessageSelector::getPluralIndex`: the index of the form a locale uses for a
    /// number, as `abs($number)` sees it.
    ///
    /// The locale matches exactly, as in Laravel's `switch`: `pt_BR` has two forms and takes
    /// index 1 for everything but 1, `pt` the same, and an unlisted locale always takes 0.
    /// Every locale Laravel lists is covered by `conformance/translate/selector.jsonl`.
    pub fn plural_index(&self, locale: &str, number: Number) -> usize {
        plural_index(locale, number)
    }
}

/// [`MessageSelector::choose`] without a locale: Laravel falls back to index 0 when the
/// translator has no fallback locale to pluralize by.
pub(super) fn select(line: &str, number: Number, locale: Option<&str>) -> String {
    for part in line.split('|') {
        if let Some(value) = extract(part, number) {
            return value
                .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0b'))
                .to_owned();
        }
    }
    let index = locale.map_or(0, |locale| plural_index(locale, number));
    match line.split('|').map(strip).nth(index) {
        Some(segment) => segment.to_owned(),
        None => strip(line.split('|').next().unwrap_or_default()).to_owned(),
    }
}

/// `extractFromString`: the text of a form whose condition matches the number.
fn extract(part: &str, number: Number) -> Option<&str> {
    let (condition, value) = condition(part)?;
    if let Some((from, to)) = condition.split_once(',') {
        if to == "*" && at_least(number, from) || from == "*" && at_most(number, to) {
            return Some(value);
        }
        if at_least(number, from) && at_most(number, to) {
            return Some(value);
        }
    }
    php::loose_eq(condition, &number.php()).then_some(value)
}

/// `stripConditions`: the form without its condition.
fn strip(part: &str) -> &str {
    condition(part).map_or(part, |(_, value)| value)
}

/// The opening condition of a form, the text of Laravel's pattern
/// `/^[\{\[]([-?\d|*,\.*]*)[\}\]](.*)/s`: a bracket, the longest run of condition characters,
/// a closing bracket, and the rest.
fn condition(part: &str) -> Option<(&str, &str)> {
    let rest = part.strip_prefix(['{', '['])?;
    let end = rest
        .bytes()
        .position(|byte| !is_condition(byte))
        .unwrap_or(rest.len());
    let (condition, rest) = rest.split_at(end);
    Some((condition, rest.strip_prefix(['}', ']'])?))
}

fn is_condition(byte: u8) -> bool {
    matches!(byte, b'-' | b'?' | b'0'..=b'9' | b'|' | b'*' | b',' | b'.')
}

/// PHP 8's `$number >= $text`.
fn at_least(number: Number, text: &str) -> bool {
    matches!(
        compare(number, text),
        Some(Ordering::Greater | Ordering::Equal)
    )
}

/// PHP 8's `$number <= $text`.
fn at_most(number: Number, text: &str) -> bool {
    matches!(
        compare(number, text),
        Some(Ordering::Less | Ordering::Equal)
    )
}

/// Compares a number with a condition's bound as PHP 8 does: numerically when the text is a
/// numeric string, otherwise as text, with the number printed as PHP prints it. `None` for a
/// NaN, which PHP orders against nothing.
fn compare(number: Number, text: &str) -> Option<Ordering> {
    let number = number.php();
    if number.as_f64().is_nan() {
        return None;
    }
    match PhpNumber::from_numeric_str(text) {
        Some(bound) => match (number, bound) {
            (PhpNumber::Int(left), PhpNumber::Int(right)) => Some(left.cmp(&right)),
            (left, right) => left.as_f64().partial_cmp(&right.as_f64()),
        },
        None => Some(php::echo(number).as_str().cmp(text)),
    }
}

/// `abs($number)`. `abs(PHP_INT_MIN)` overflows to a float, as it does in PHP.
fn abs(number: Number) -> Number {
    match number {
        Number::Int(value) => match value.checked_abs() {
            Some(value) => Number::Int(value),
            None => Number::Float(value.unsigned_abs() as f64),
        },
        Number::Float(value) => Number::Float(value.abs()),
    }
}

/// `$number == $n`: a float compares numerically, so `1.0 == 1`.
fn eq(number: Number, n: i64) -> bool {
    match number {
        Number::Int(value) => value == n,
        Number::Float(value) => value == n as f64,
    }
}

/// `$number >= $low && $number <= $high` for integer literals.
fn between(number: Number, low: i64, high: i64) -> bool {
    match number {
        Number::Int(value) => (low..=high).contains(&value),
        Number::Float(value) => (low as f64..=high as f64).contains(&value),
    }
}

/// `(int) $number % $modulus`.
fn remainder(number: Number, modulus: i64) -> i64 {
    match number {
        Number::Int(value) => value % modulus,
        Number::Float(value) => php::intval(&PhpNumber::Float(value)) % modulus,
    }
}

/// Two forms, the first for exactly 1.
fn one_other(number: Number) -> usize {
    if eq(number, 1) { 0 } else { 1 }
}

/// Two forms, the first for 0 and 1: French and Hindi.
fn zero_one_other(number: Number) -> usize {
    if eq(number, 0) || eq(number, 1) { 0 } else { 1 }
}

/// Three forms by the last two digits: Russian, Ukrainian, Serbian, Croatian, Belarusian.
fn russian(number: Number) -> usize {
    if remainder(number, 10) == 1 && remainder(number, 100) != 11 {
        0
    } else if (2..=4).contains(&remainder(number, 10))
        && !(10..20).contains(&remainder(number, 100))
    {
        1
    } else {
        2
    }
}

/// Three forms: 1, 2 to 4, and the rest: Czech and Slovak.
fn czech(number: Number) -> usize {
    if eq(number, 1) {
        0
    } else if between(number, 2, 4) {
        1
    } else {
        2
    }
}

/// Three forms: 1, 2, and the rest: Irish.
fn gaelic(number: Number) -> usize {
    if eq(number, 1) {
        0
    } else if eq(number, 2) {
        1
    } else {
        2
    }
}

/// Three forms: numbers ending in 1 (not 11), ending in 2 to 9 (tens 0 or 20 and up), the rest: Lithuanian.
fn lithuanian(number: Number) -> usize {
    if remainder(number, 10) == 1 && remainder(number, 100) != 11 {
        0
    } else if remainder(number, 10) >= 2 && !(10..20).contains(&remainder(number, 100)) {
        1
    } else {
        2
    }
}

/// Four forms by the last two digits: 1, 2, 3 and 4, the rest: Slovenian.
fn slovenian(number: Number) -> usize {
    match remainder(number, 100) {
        1 => 0,
        2 => 1,
        3 | 4 => 2,
        _ => 3,
    }
}

/// Two forms: numbers ending in 1 and the rest: Macedonian.
fn macedonian(number: Number) -> usize {
    if remainder(number, 10) == 1 { 0 } else { 1 }
}

/// Four forms: 1, 0 and 2 to 10, 11 to 19, the rest: Maltese.
fn maltese(number: Number) -> usize {
    let hundreds = remainder(number, 100);
    if eq(number, 1) {
        0
    } else if eq(number, 0) || (2..=10).contains(&hundreds) {
        1
    } else if (11..=19).contains(&hundreds) {
        2
    } else {
        3
    }
}

/// Three forms: 0, numbers ending in 1 (not 11), the rest: Latvian.
fn latvian(number: Number) -> usize {
    if eq(number, 0) {
        0
    } else if remainder(number, 10) == 1 && remainder(number, 100) != 11 {
        1
    } else {
        2
    }
}

/// Three forms: 1, numbers ending in 2 to 4 unless 12 to 14, the rest: Polish.
fn polish(number: Number) -> usize {
    if eq(number, 1) {
        0
    } else if (2..=4).contains(&remainder(number, 10))
        && !(12..=14).contains(&remainder(number, 100))
    {
        1
    } else {
        2
    }
}

/// Four forms: 1, 2, 8 and 11, the rest: Welsh.
fn welsh(number: Number) -> usize {
    if eq(number, 1) {
        0
    } else if eq(number, 2) {
        1
    } else if eq(number, 8) || eq(number, 11) {
        2
    } else {
        3
    }
}

/// Three forms: 1, 0 and 1 to 19, the rest: Romanian.
fn romanian(number: Number) -> usize {
    if eq(number, 1) {
        0
    } else if eq(number, 0) || (1..20).contains(&remainder(number, 100)) {
        1
    } else {
        2
    }
}

/// Six forms: 0, 1, 2, 3 to 10, 11 to 99, the rest: Arabic.
fn arabic(number: Number) -> usize {
    let hundreds = remainder(number, 100);
    if eq(number, 0) {
        0
    } else if eq(number, 1) {
        1
    } else if eq(number, 2) {
        2
    } else if (3..=10).contains(&hundreds) {
        3
    } else if (11..=99).contains(&hundreds) {
        4
    } else {
        5
    }
}

/// Laravel's `MessageSelector::getPluralIndex`.
///
/// The rules come from the Zend Framework (BSD, 2010-09-25), as Laravel's `MessageSelector`
/// documents. The arms are Laravel's `switch`, in its order.
fn plural_index(locale: &str, number: Number) -> usize {
    let number = abs(number);
    match locale {
        "az" | "az_AZ" | "bo" | "bo_CN" | "bo_IN" | "dz" | "dz_BT" | "id" | "id_ID" | "ja"
        | "ja_JP" | "jv" | "ka" | "ka_GE" | "km" | "km_KH" | "kn" | "kn_IN" | "ko" | "ko_KR"
        | "ms" | "ms_MY" | "th" | "th_TH" | "tr" | "tr_CY" | "tr_TR" | "vi" | "vi_VN" | "zh"
        | "zh_CN" | "zh_HK" | "zh_SG" | "zh_TW" => 0,
        "af" | "af_ZA" | "bn" | "bn_BD" | "bn_IN" | "bg" | "bg_BG" | "ca" | "ca_AD" | "ca_ES"
        | "ca_FR" | "ca_IT" | "da" | "da_DK" | "de" | "de_AT" | "de_BE" | "de_CH" | "de_DE"
        | "de_LI" | "de_LU" | "el" | "el_CY" | "el_GR" | "en" | "en_AG" | "en_AU" | "en_BW"
        | "en_CA" | "en_DK" | "en_GB" | "en_HK" | "en_IE" | "en_IN" | "en_NG" | "en_NZ"
        | "en_PH" | "en_SG" | "en_US" | "en_ZA" | "en_ZM" | "en_ZW" | "eo" | "eo_US" | "es"
        | "es_AR" | "es_BO" | "es_CL" | "es_CO" | "es_CR" | "es_CU" | "es_DO" | "es_EC"
        | "es_ES" | "es_GT" | "es_HN" | "es_MX" | "es_NI" | "es_PA" | "es_PE" | "es_PR"
        | "es_PY" | "es_SV" | "es_US" | "es_UY" | "es_VE" | "et" | "et_EE" | "eu" | "eu_ES"
        | "eu_FR" | "fa" | "fa_IR" | "fi" | "fi_FI" | "fo" | "fo_FO" | "fur" | "fur_IT" | "fy"
        | "fy_DE" | "fy_NL" | "gl" | "gl_ES" | "gu" | "gu_IN" | "ha" | "ha_NG" | "he" | "he_IL"
        | "hu" | "hu_HU" | "is" | "is_IS" | "it" | "it_CH" | "it_IT" | "ku" | "ku_TR" | "lb"
        | "lb_LU" | "ml" | "ml_IN" | "mn" | "mn_MN" | "mr" | "mr_IN" | "nah" | "nb" | "nb_NO"
        | "ne" | "ne_NP" | "nl" | "nl_AW" | "nl_BE" | "nl_NL" | "nn" | "nn_NO" | "no" | "om"
        | "om_ET" | "om_KE" | "or" | "or_IN" | "pa" | "pa_IN" | "pa_PK" | "pap" | "pap_AN"
        | "pap_AW" | "pap_CW" | "ps" | "ps_AF" | "pt" | "pt_BR" | "pt_PT" | "so" | "so_DJ"
        | "so_ET" | "so_KE" | "so_SO" | "sq" | "sq_AL" | "sq_MK" | "sv" | "sv_FI" | "sv_SE"
        | "sw" | "sw_KE" | "sw_TZ" | "ta" | "ta_IN" | "ta_LK" | "te" | "te_IN" | "tk" | "tk_TM"
        | "ur" | "ur_IN" | "ur_PK" | "zu" | "zu_ZA" => one_other(number),
        "am" | "am_ET" | "bh" | "fil" | "fil_PH" | "fr" | "fr_BE" | "fr_CA" | "fr_CH" | "fr_FR"
        | "fr_LU" | "gun" | "hi" | "hi_IN" | "hy" | "hy_AM" | "ln" | "ln_CD" | "mg" | "mg_MG"
        | "nso" | "nso_ZA" | "ti" | "ti_ER" | "ti_ET" | "wa" | "wa_BE" | "xbr" => {
            zero_one_other(number)
        }
        "be" | "be_BY" | "bs" | "bs_BA" | "hr" | "hr_HR" | "ru" | "ru_RU" | "ru_UA" | "sr"
        | "sr_ME" | "sr_RS" | "uk" | "uk_UA" => russian(number),
        "cs" | "cs_CZ" | "sk" | "sk_SK" => czech(number),
        "ga" | "ga_IE" => gaelic(number),
        "lt" | "lt_LT" => lithuanian(number),
        "sl" | "sl_SI" => slovenian(number),
        "mk" | "mk_MK" => macedonian(number),
        "mt" | "mt_MT" => maltese(number),
        "lv" | "lv_LV" => latvian(number),
        "pl" | "pl_PL" => polish(number),
        "cy" | "cy_GB" => welsh(number),
        "ro" | "ro_RO" => romanian(number),
        "ar" | "ar_AE" | "ar_BH" | "ar_DZ" | "ar_EG" | "ar_IN" | "ar_IQ" | "ar_JO" | "ar_KW"
        | "ar_LB" | "ar_LY" | "ar_MA" | "ar_OM" | "ar_QA" | "ar_SA" | "ar_SD" | "ar_SS"
        | "ar_SY" | "ar_TN" | "ar_YE" => arabic(number),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `line` holds one letter per form, so the result is the index Laravel computes.
    const FORMS: &str = "a|b|c|d|e|f|g";

    fn index(line: &str, number: impl Into<Number>, locale: &str) -> String {
        MessageSelector.choose(line, number.into(), locale)
    }

    #[test]
    fn conditions_win_over_plural_rules() {
        assert_eq!(index("{0} zero|{1} one|[2,*] many", 0, "ru"), "zero");
        assert_eq!(index("{0} zero|{1} one|[2,*] many", 1, "ru"), "one");
        assert_eq!(index("{0} zero|{1} one|[2,*] many", 21, "ru"), "many");
        // A matching condition returns the text as written: only this path trims.
        assert_eq!(index("{1}\t x \n|y", 1, "ru"), "x");
        // The first matching condition wins.
        assert_eq!(index("[0,*] first|{1} second", 1, "ru"), "first");
    }

    #[test]
    fn ranges_compare_as_php_does() {
        assert_eq!(index("[1,19] in|out", 19, "en"), "in");
        assert_eq!(index("[1,19] in|out", 19.01, "en"), "out");
        assert_eq!(index("[*,2] low|high", 2.0, "en"), "low");
        assert_eq!(index("[1.5,*] in|out", 1.5, "en"), "in");
        assert_eq!(index("{.5} half|other", 0.5, "en"), "half");
        assert_eq!(index("{1.0} one|other", 1, "en"), "one");
        // A bound that is not a number compares as text: `"2" >= "*"`.
        assert_eq!(index("{*,*} any|other", 2, "en"), "any");
        assert_eq!(index("[2,1] never|other", 2, "en"), "other");
        assert_eq!(index("[1,2,3] in|out", 2, "en"), "in");
    }

    #[test]
    fn conditions_are_stripped_before_the_plural_rule() {
        // No text after a matched condition: PHP returns the trimmed empty string.
        assert_eq!(index("{1}|other", 1, "en"), "");
        assert_eq!(index("{0} zero|{1} one|[2,*] many", 5.5, "en"), "many");
        // Without a match the conditions are dropped and nothing is trimmed.
        assert_eq!(index("{0}zero|{1} one|[2,*] many", 1.5, "en"), " one");
        assert_eq!(index("{1}x|y", 2, "en"), "y");
        assert_eq!(index("{1}x{2}", 2, "en"), "x{2}");
    }

    #[test]
    fn only_an_opening_bracket_is_a_condition() {
        assert_eq!(index("{ 0 } x|y", 0, "en"), "y");
        assert_eq!(index("{0 x|y", 0, "ja"), "{0 x");
        assert_eq!(index("[1,2][|other", 1, "en"), "[");
        assert_eq!(index("[1,2]}|other", 1, "en"), "}");
        assert_eq!(index("{1e0} x|y", 1, "en"), "{1e0} x");
        assert_eq!(index("a|{1}b", 1, "en"), "b");
    }

    #[test]
    fn an_index_past_the_last_form_gives_the_first() {
        assert_eq!(index("one|many", 21, "ru"), "one");
        assert_eq!(index("a|b|c|d|e", 100, "ar"), "a");
        assert_eq!(index("only", 1.5, "ru"), "only");
        assert_eq!(index("", 1, "ru"), "");
        assert_eq!(index("|", 0, "ru"), "");
        assert_eq!(index("|b", 2, "ru"), "b");
    }

    #[test]
    fn conditions_compare_the_number_as_given_and_the_rule_drops_its_sign() {
        assert_eq!(index("{-1} negative|other", -1, "en"), "negative");
        // No condition names -1: the rule sees 1, and this path does not trim.
        assert_eq!(index("{1} one|other", -1, "en"), " one");
        assert_eq!(index("{1} one|other", 1, "en"), "one");
        assert_eq!(index("[2,*] many|one", -22, "ru"), "one");
        assert_eq!(index("a|b|c", -5, "ru"), "c");
        assert_eq!(index("{0} zero|other", -0.0, "en"), "zero");
    }

    #[test]
    fn every_plural_rule() {
        // The form each number takes, for the numbers that separate the rules.
        let cases: &[(&str, &[(i64, &str)])] = &[
            ("ja", &[(0, "a"), (1, "a"), (2, "a")]),
            ("en", &[(0, "b"), (1, "a"), (2, "b")]),
            ("fr", &[(0, "a"), (1, "a"), (2, "b")]),
            (
                "ru",
                &[
                    (1, "a"),
                    (2, "b"),
                    (5, "c"),
                    (11, "c"),
                    (21, "a"),
                    (22, "b"),
                    (25, "c"),
                    (101, "a"),
                    (111, "c"),
                ],
            ),
            ("cs", &[(1, "a"), (2, "b"), (4, "b"), (5, "c")]),
            ("ga", &[(1, "a"), (2, "b"), (3, "c")]),
            (
                "lt",
                &[
                    (1, "a"),
                    (2, "b"),
                    (5, "b"),
                    (10, "c"),
                    (11, "c"),
                    (21, "a"),
                    (25, "b"),
                ],
            ),
            (
                "sl",
                &[
                    (1, "a"),
                    (2, "b"),
                    (3, "c"),
                    (4, "c"),
                    (5, "d"),
                    (101, "a"),
                    (102, "b"),
                    (103, "c"),
                ],
            ),
            ("mk", &[(1, "a"), (2, "b"), (11, "a"), (21, "a")]),
            (
                "mt",
                &[
                    (0, "b"),
                    (1, "a"),
                    (2, "b"),
                    (10, "b"),
                    (11, "c"),
                    (19, "c"),
                    (20, "d"),
                    (21, "d"),
                ],
            ),
            ("lv", &[(0, "a"), (1, "b"), (11, "c"), (2, "c"), (21, "b")]),
            (
                "pl",
                &[
                    (0, "c"),
                    (1, "a"),
                    (2, "b"),
                    (4, "b"),
                    (5, "c"),
                    (12, "c"),
                    (14, "c"),
                    (22, "b"),
                ],
            ),
            ("cy", &[(1, "a"), (2, "b"), (3, "d"), (8, "c"), (11, "c")]),
            (
                "ro",
                &[
                    (0, "b"),
                    (1, "a"),
                    (2, "b"),
                    (19, "b"),
                    (20, "c"),
                    (102, "b"),
                    (200, "c"),
                ],
            ),
            (
                "ar",
                &[
                    (0, "a"),
                    (1, "b"),
                    (2, "c"),
                    (3, "d"),
                    (10, "d"),
                    (11, "e"),
                    (99, "e"),
                    (100, "f"),
                    (101, "f"),
                    (103, "d"),
                ],
            ),
        ];
        for (locale, numbers) in cases {
            for &(number, expected) in *numbers {
                assert_eq!(index(FORMS, number, locale), expected, "{locale} {number}");
            }
        }
        // A fraction is neither 1 nor in a range of integers, and `(int)` drops it.
        assert_eq!(index(FORMS, 1.5, "en"), "b");
        assert_eq!(index(FORMS, 1.5, "cs"), "c");
        assert_eq!(index(FORMS, 1.5, "mt"), "d");
        assert_eq!(index(FORMS, 2.5, "cs"), "b");
        assert_eq!(index(FORMS, 2.5, "mt"), "b");
        assert_eq!(index(FORMS, 21.5, "ru"), "a");
        // The locale matches exactly and an unlisted locale has one form.
        assert_eq!(index(FORMS, 2, "ru_RU"), "b");
        assert_eq!(index(FORMS, 2, "RU"), "a");
        assert_eq!(index(FORMS, 2, "pt_BR"), "b");
        assert_eq!(index(FORMS, 2, "xx"), "a");
        assert_eq!(index(FORMS, 2, ""), "a");
        assert_eq!(select(FORMS, Number::from(2), None), "a");
    }

    #[test]
    fn integer_limits() {
        // `abs(PHP_INT_MIN)` is a float. PHP's `(int)` wraps it back to `i64::MIN`.
        assert_eq!(index(FORMS, i64::MIN, "lt"), "c");
        assert_eq!(index(FORMS, i64::MIN, "ru"), "c");
        assert_eq!(index(FORMS, i64::MAX, "ru"), "c");
        assert_eq!(index(FORMS, 9_007_199_254_740_993_i64, "ru"), "b");
        // Floats truncate before the remainder; NaN truncates to 0, as PHP casts it.
        assert_eq!(index(FORMS, 21.99, "ru"), "a");
        assert_eq!(index(FORMS, f64::NAN, "ru"), "c");
        assert_eq!(index("{0} zero|other", f64::NAN, "ru"), " zero");
    }
}
