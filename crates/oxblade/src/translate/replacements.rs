//! Laravel's `Translator::makeReplacements`.

use std::borrow::Cow;

use laravel_rust_format_core::str;

/// Laravel's `Translator::makeReplacements`: each `:name` in `line` becomes the value, `:Name` the
/// value with its first letter uppercased and `:NAME` the value in capitals.
pub(super) fn make<'l, 'r>(line: &'l str, replace: &[(&'r str, &'r str)]) -> Cow<'l, str> {
    replace_all(line, replace.len(), |index| replace[index])
}

/// The same after `Translator::choice` added the number as `:count`, unless `replace` already has
/// a `count`. Laravel appends it, so its forms overwrite those of an earlier key that spell the same.
pub(super) fn make_with_count<'l, 'r>(
    line: &'l str,
    replace: &[(&'r str, &'r str)],
    count: &'r str,
) -> Cow<'l, str> {
    if replace.iter().any(|&(key, _)| key == "count") {
        return make(line, replace);
    }
    replace_all(line, replace.len() + 1, |index| {
        replace.get(index).copied().unwrap_or(("count", count))
    })
}

fn replace_all<'l, 'r>(
    line: &'l str,
    len: usize,
    replacement: impl Fn(usize) -> (&'r str, &'r str),
) -> Cow<'l, str> {
    if len == 0 || !line.contains(':') {
        return Cow::Borrowed(line);
    }
    // Laravel's `$shouldReplace`: the text after the colon, and what replaces it.
    let mut pairs = Vec::new();
    for index in 0..len {
        let (key, _) = replacement(index);
        // `$replace` is a PHP array: a repeated key keeps its first position and takes its last value.
        if (0..index).any(|before| replacement(before).0 == key) {
            continue;
        }
        let value = (index..len)
            .rev()
            .map(&replacement)
            .find_map(|(seen, value)| (seen == key).then_some(value))
            .unwrap_or_default();
        let first = ucfirst(key);
        let capitals = upper(key);
        if line.contains(first.as_ref()) {
            put(&mut pairs, first, ucfirst(value));
        }
        if line.contains(capitals.as_ref()) {
            put(&mut pairs, capitals, upper(value));
        }
        if line.contains(key) {
            put(&mut pairs, Cow::Borrowed(key), Cow::Borrowed(value));
        }
    }
    if pairs.is_empty() {
        return Cow::Borrowed(line);
    }
    strtr(line, &pairs)
}

/// `$shouldReplace[$key] = $value`: a repeated key is overwritten where it stands.
fn put<'r>(pairs: &mut Vec<(Cow<'r, str>, Cow<'r, str>)>, key: Cow<'r, str>, value: Cow<'r, str>) {
    match pairs.iter_mut().find(|(seen, _)| *seen == key) {
        Some((_, slot)) => *slot = value,
        None => pairs.push((key, value)),
    }
}

/// PHP's `strtr` with an array of pairs: every needle starts with a colon, the longest needle at a
/// colon wins, and text that was replaced is not searched again.
fn strtr<'l, 'r>(line: &'l str, pairs: &[(Cow<'r, str>, Cow<'r, str>)]) -> Cow<'l, str> {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let (mut start, mut copied, mut replaced) = (0, 0, false);
    while let Some(offset) = bytes[start..].iter().position(|&byte| byte == b':') {
        let at = start + offset;
        let rest = &bytes[at + 1..];
        let longest = pairs
            .iter()
            .filter(|(needle, _)| rest.starts_with(needle.as_bytes()))
            .max_by_key(|(needle, _)| needle.len());
        if let Some((needle, value)) = longest {
            output.push_str(&line[copied..at]);
            output.push_str(value);
            start = at + 1 + needle.len();
            copied = start;
            replaced = true;
        } else {
            start = at + 1;
        }
    }
    if !replaced {
        return Cow::Borrowed(line);
    }
    output.push_str(&line[copied..]);
    Cow::Owned(output)
}

/// Laravel's `Str::ucfirst`: PHP titlecases the first character and copies the rest.
fn ucfirst(text: &str) -> Cow<'_, str> {
    match text.chars().next() {
        Some(first) if first.is_ascii_lowercase() || !first.is_ascii() => {
            Cow::Owned(str::ucfirst(text))
        }
        _ => Cow::Borrowed(text),
    }
}

/// Laravel's `Str::upper`: PHP's `mb_strtoupper`.
fn upper(text: &str) -> Cow<'_, str> {
    if !text.is_ascii() {
        return Cow::Owned(str::upper(text));
    }
    if text.bytes().any(|byte| byte.is_ascii_lowercase()) {
        Cow::Owned(text.to_ascii_uppercase())
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;

    fn made(line: &str, replace: &[(&str, &str)]) -> String {
        make(line, replace).into_owned()
    }

    #[test]
    fn the_three_forms_of_a_name() {
        assert_eq!(made("x :name", &[("name", "ana")]), "x ana");
        assert_eq!(made("x :Name", &[("name", "ana")]), "x Ana");
        assert_eq!(made("x :NAME", &[("name", "ana")]), "x ANA");
        assert_eq!(made(":name :Name :NAME", &[("name", "ana")]), "ana Ana ANA");
        // A name is replaced wherever it starts: Laravel does not look for a word boundary.
        assert_eq!(made("x :namey", &[("name", "ana")]), "x anay");
        assert_eq!(made("a: :name", &[("name", "n")]), "a: n");
        assert_eq!(made("x :name", &[]), "x :name");
    }

    #[test]
    fn the_longest_name_wins_and_replaced_text_is_not_searched_again() {
        assert_eq!(made(":name", &[("na", "X"), ("name", "Y")]), "Y");
        assert_eq!(made(":nax", &[("name", "Y"), ("na", "X")]), "Xx");
        assert_eq!(made(":name", &[("name", ":na"), ("na", "X")]), ":na");
        assert_eq!(made(":name:name", &[("name", "n"), ("e", "E")]), "nn");
        assert_eq!(made(":name :n", &[("n", "a"), ("name", "b")]), "b a");
        assert_eq!(made(":abc", &[("abc", "C"), ("ab", "AB"), ("a", "A")]), "C");
        assert_eq!(made(":a", &[("a", "A"), ("ab", "AB")]), "A");
    }

    #[test]
    fn names_that_spell_the_same_after_casing() {
        // Laravel writes `:Name` for `name`, then overwrites it with the entry for `Name`.
        assert_eq!(
            made("x :Name :name", &[("name", "ana"), ("Name", "Bob")]),
            "x Bob ana"
        );
        assert_eq!(
            made("x :Name :name", &[("Name", "Bob"), ("name", "ana")]),
            "x Ana ana"
        );
        assert_eq!(
            made("x :Name :name", &[("name", "bob"), ("NAME", "x")]),
            "x Bob bob"
        );
        assert_eq!(made("x :Count", &[("count", "x")]), "x X");
        assert_eq!(made("x :NAME", &[("Name", "Bob")]), "x BOB");
    }

    #[test]
    fn a_repeated_key_keeps_its_first_position_and_takes_its_last_value() {
        assert_eq!(made("x :name", &[("name", "a"), ("name", "b")]), "x b");
        // `a` comes first and writes `:A`, then `A` overwrites it: the order is that of the first occurrence.
        assert_eq!(made("x :A", &[("a", "1"), ("A", "2"), ("a", "3")]), "x 2");
    }

    #[test]
    fn count_is_appended_after_the_other_names() {
        assert_eq!(make_with_count("x :count", &[], "5").as_ref(), "x 5");
        assert_eq!(
            make_with_count("x :Count", &[("Count", "X")], "5").as_ref(),
            "x 5"
        );
        assert_eq!(
            make_with_count("x :count", &[("count", "X")], "5").as_ref(),
            "x X"
        );
        assert_eq!(
            make_with_count("x :count", &[("other", "X")], "2.5").as_ref(),
            "x 2.5"
        );
        assert_eq!(make_with_count("x", &[("other", "X")], "2.5").as_ref(), "x");
    }

    #[test]
    fn empty_names_and_values() {
        assert_eq!(made(":x", &[("x", "")]), "");
        assert_eq!(made(":x", &[("x", "0")]), "0");
        assert_eq!(made("a:b", &[("", "N")]), "aNb");
        assert_eq!(made("::", &[("", "")]), "");
        assert_eq!(made("a\0:b", &[("b", "c\0d")]), "a\0c\0d");
    }

    #[test]
    fn unicode_follows_php() {
        assert_eq!(made("é :Name", &[("name", "élan")]), "é Élan");
        assert_eq!(made("x :Name", &[("name", "ßabc")]), "x Ssabc");
        assert_eq!(
            made("x :NAME", &[("name", "Straße ﬁ ŉđ ǆe")]),
            "x STRASSE FI ʼNĐ ǄE"
        );
        assert_eq!(made("x :Name", &[("name", "ǆe")]), "x ǅe");
        assert_eq!(made(":NAME", &[("name", "ǌa ŉ ǰ")]), "ǊA ʼN J̌");
        assert_eq!(
            made("x :NAME", &[("name", "ünïcödé ıi ᾈ")]),
            "x ÜNÏCÖDÉ II ἈΙ"
        );
        // Names are cased too: `:ßname` is looked for as `:Ssname`.
        assert_eq!(made("x :Ssname", &[("ßname", "x")]), "x X");
        assert_eq!(made("x :SSNAME", &[("ßname", "x")]), "x X");
        assert_eq!(made("x :ßname", &[("ßname", "x")]), "x x");
        assert_eq!(made("x :SS", &[("ß", "x")]), "x X");
    }

    #[test]
    fn an_untouched_line_is_borrowed() {
        assert!(matches!(
            make("x :name", &[("other", "y")]),
            Cow::Borrowed("x :name")
        ));
        assert!(matches!(
            make("no colons", &[("name", "y")]),
            Cow::Borrowed(_)
        ));
        assert!(matches!(make("x :name", &[]), Cow::Borrowed(_)));
        assert!(matches!(
            strtr("a:b", &[(Cow::Borrowed("x"), Cow::Borrowed("y"))]),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn casing_helpers_borrow_what_does_not_change() {
        assert!(matches!(ucfirst("Ana 1-"), Cow::Borrowed(_)));
        assert!(matches!(ucfirst("ana"), Cow::Owned(_)));
        assert!(matches!(ucfirst("élan"), Cow::Owned(_)));
        assert!(matches!(ucfirst(""), Cow::Borrowed(_)));
        assert!(matches!(upper("ANA 1-"), Cow::Borrowed(_)));
        assert!(matches!(upper("ANA 1- é"), Cow::Owned(_)));
        assert!(matches!(upper("ana"), Cow::Owned(_)));
        assert!(matches!(upper("é"), Cow::Owned(_)));
    }
}
