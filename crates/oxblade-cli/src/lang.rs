//! Migration of static PHP language arrays to oxblade's JSON dictionaries.

use std::{
    fs,
    path::{Path, PathBuf},
};

use mago_syntax::cst::{
    ArrayElement, BinaryOperator, CompositeString, DeclareBody, Expression, Literal, Statement,
    StringPart, UnaryPrefixOperator,
};
use serde_json::{Map, Value};

use crate::php::{self, Issue};

const STATIC_ARRAY: Issue = Issue("lang", "expected a single return of a static PHP array");
const STATIC_VALUE: Issue = Issue("lang", "unsupported expression in the language array");
const MAX_DEPTH: usize = 96;

/// Converts a Laravel `lang` directory and returns the number of exported files.
///
/// Copies root locale JSON files byte for byte and exports literal PHP arrays from locale
/// directories without evaluating PHP. Validates all input files before writing the exports.
/// Existing destination files of the same name are replaced. Package language overrides
/// (`lang/vendor`) and symbolic links in the source tree are skipped.
pub(crate) fn migrate(source: &Path, destination: &Path) -> Result<usize, String> {
    let mut exports = Vec::new();
    for entry in entries(source)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| at(&path, error))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if kind.is_file() && path.extension().is_some_and(|ext| ext == "json") {
            let bytes = fs::read(&path).map_err(|error| at(&path, error))?;
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| at(&path, error))?;
            if !value.is_object() && !value.is_array() {
                return Err(at(&path, "expected a JSON object or array"));
            }
            exports.push((PathBuf::from(name), bytes));
        } else if kind.is_dir() && name != "vendor" {
            groups(&path, Path::new(name), &mut exports, 0)?;
        }
    }
    for (name, contents) in &exports {
        let path = destination.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| at(parent, error))?;
        }
        if fs::read(&path).is_ok_and(|existing| existing == *contents) {
            continue;
        }
        fs::write(&path, contents).map_err(|error| at(&path, error))?;
    }
    Ok(exports.len())
}

fn groups(
    source: &Path,
    relative: &Path,
    exports: &mut Vec<(PathBuf, Vec<u8>)>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(at(source, "language directory nesting limit exceeded"));
    }
    for entry in entries(source)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| at(&path, error))?;
        let name = relative.join(entry.file_name());
        if kind.is_dir() {
            groups(&path, &name, exports, depth + 1)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "php") {
            let php = fs::read_to_string(&path).map_err(|error| at(&path, error))?;
            let group = parse(&php).map_err(|issue| at(&path, issue.1))?;
            let mut json = serde_json::to_vec_pretty(&group).map_err(|error| at(&path, error))?;
            json.push(b'\n');
            exports.push((name.with_extension("json"), json));
        }
    }
    Ok(())
}

fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let mut entries = fs::read_dir(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| at(path, error))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

fn at(path: &Path, message: impl std::fmt::Display) -> String {
    format!("{}: {message}", path.display())
}

fn parse(source: &str) -> php::Result<Value> {
    php::parse(source, |statements| {
        let mut group = None;
        for statement in statements {
            match statement {
                Statement::OpeningTag(_) | Statement::ClosingTag(_) | Statement::Noop(_) => {}
                Statement::Inline(inline) if inline.value.iter().all(u8::is_ascii_whitespace) => {}
                Statement::Declare(declaration)
                    if group.is_none()
                        && matches!(
                            declaration.body,
                            DeclareBody::Statement(Statement::Noop(_))
                        )
                        && declaration
                            .items
                            .iter()
                            .all(|item| item.name.value.eq_ignore_ascii_case(b"strict_types")) => {}
                Statement::Return(statement) if group.is_none() => {
                    let expression = statement.value.ok_or(STATIC_ARRAY)?;
                    let value = literal(expression, 0)?;
                    if !value.is_object() && !value.is_array() {
                        return Err(STATIC_ARRAY);
                    }
                    group = Some(value);
                }
                _ => return Err(STATIC_ARRAY),
            }
        }
        group.ok_or(STATIC_ARRAY)
    })
}

fn literal(expression: &Expression<'_>, depth: usize) -> php::Result<Value> {
    if depth > MAX_DEPTH {
        return Err(Issue("lang", "language array nesting limit exceeded"));
    }
    match expression {
        Expression::Array(array) => array_values(array.elements.iter(), depth),
        Expression::LegacyArray(array) => array_values(array.elements.iter(), depth),
        Expression::Parenthesized(group) => literal(group.expression, depth + 1),
        Expression::Literal(Literal::String(_)) => php::literal_string(expression)
            .map(|text| Value::String(text.to_owned()))
            .ok_or(STATIC_VALUE),
        Expression::CompositeString(text) if !matches!(text, CompositeString::ShellExecute(_)) => {
            let mut value = String::new();
            for part in text.parts().iter() {
                let StringPart::Literal(part) = part else {
                    return Err(STATIC_VALUE);
                };
                value.push_str(php::bytes(part.value.ok_or(STATIC_VALUE)?)?);
            }
            Ok(Value::String(value))
        }
        Expression::Literal(Literal::Integer(integer)) => integer
            .value
            .map(|value| {
                i64::try_from(value).map_or_else(|_| Value::from(value as f64), Value::from)
            })
            .ok_or(STATIC_VALUE),
        Expression::Literal(Literal::Float(float)) if float.value.0.is_finite() => {
            Ok(Value::from(float.value.0))
        }
        Expression::Literal(Literal::True(_)) => Ok(Value::Bool(true)),
        Expression::Literal(Literal::False(_)) => Ok(Value::Bool(false)),
        Expression::Literal(Literal::Null(_)) => Ok(Value::Null),
        Expression::UnaryPrefix(unary) => match unary.operator {
            UnaryPrefixOperator::Negation(_) => {
                let value = literal(unary.operand, depth + 1)?;
                if let Some(value) = value.as_i64().and_then(i64::checked_neg) {
                    return Ok(Value::from(value));
                }
                value
                    .as_f64()
                    .map(|value| Value::from(-value))
                    .ok_or(STATIC_VALUE)
            }
            UnaryPrefixOperator::Plus(_) => {
                let value = literal(unary.operand, depth + 1)?;
                if value.is_number() {
                    Ok(value)
                } else {
                    Err(STATIC_VALUE)
                }
            }
            _ => Err(STATIC_VALUE),
        },
        Expression::Binary(binary)
            if matches!(binary.operator, BinaryOperator::StringConcat(_)) =>
        {
            let Value::String(mut left) = literal(binary.lhs, depth + 1)? else {
                return Err(STATIC_VALUE);
            };
            let Value::String(right) = literal(binary.rhs, depth + 1)? else {
                return Err(STATIC_VALUE);
            };
            left.push_str(&right);
            Ok(Value::String(left))
        }
        _ => Err(STATIC_VALUE),
    }
}

fn array_values<'a>(
    entries: impl Iterator<Item = &'a ArrayElement<'a>>,
    depth: usize,
) -> php::Result<Value> {
    let mut values = Map::new();
    let mut largest: Option<i64> = None;
    for entry in entries {
        let (key, value) = match entry {
            ArrayElement::Value(entry) => {
                let next = largest.map_or(Some(0), |index| index.checked_add(1));
                let next = next.ok_or(Issue("lang", "PHP array index overflow"))?;
                (next.to_string(), entry.value)
            }
            ArrayElement::KeyValue(entry) => {
                (array_key(literal(entry.key, depth + 1)?)?, entry.value)
            }
            _ => return Err(STATIC_VALUE),
        };
        if let Ok(index) = key.parse::<i64>()
            && index.to_string() == key
        {
            largest = Some(largest.map_or(index, |previous| previous.max(index)));
        }
        values.insert(key, literal(value, depth + 1)?);
    }
    if values
        .keys()
        .enumerate()
        .all(|(index, key)| *key == index.to_string())
    {
        Ok(Value::Array(values.into_values().collect()))
    } else {
        Ok(Value::Object(values))
    }
}

fn array_key(value: Value) -> php::Result<String> {
    match value {
        Value::String(value) => Ok(value),
        Value::Bool(value) => Ok(i64::from(value).to_string()),
        Value::Null => Ok(String::new()),
        Value::Number(value) if value.is_i64() => Ok(value.to_string()),
        _ => Err(Issue(
            "lang",
            "expected a string, integer, boolean or null PHP array key",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxblade::translate::{JsonTranslator, Number, Translator};
    use serde_json::json;

    #[test]
    fn converts_php_groups_and_copies_json_locale_files() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        let output = root.path().join("output");
        fs::create_dir_all(input.join("fr/account")).unwrap();
        fs::create_dir_all(input.join("vendor/package/fr")).unwrap();
        fs::write(input.join("vendor/package/fr/misc.php"), "ignored").unwrap();
        fs::write(
            input.join("fr/account/messages.php"),
            r#"<?php
                declare(strict_types=1);
                return [
                    'nested' => array('greeting' => "Bienvenue, :Name\n"),
                    'plural' => '{1} :count pomme|' . '[2,*] :count pommes',
                    'document' => <<<'MESSAGE'
                    Contact :name
                    Details
                    MESSAGE,
                    'list' => ['a', 'b'],
                    'numeric' => [-5 => 'first', 'next', '04' => 'padded'],
                    'duplicate' => 'before',
                    'duplicate' => 'after',
                ];
            "#,
        )
        .unwrap();
        let locale = b"{ \"Hello\": \"Bonjour\" }\n";
        fs::write(input.join("fr.json"), locale).unwrap();

        assert_eq!(migrate(&input, &output).unwrap(), 2);
        assert_eq!(fs::read(output.join("fr.json")).unwrap(), locale);
        let path = output.join("fr/account/messages.json");
        let values: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            values,
            json!({
                "nested": {"greeting": "Bienvenue, :Name\n"},
                "plural": "{1} :count pomme|[2,*] :count pommes",
                "document": "Contact :name\nDetails",
                "list": ["a", "b"],
                "numeric": {"-5": "first", "-4": "next", "04": "padded"},
                "duplicate": "after",
            })
        );
        let translator = JsonTranslator::load(output, "fr").unwrap();
        assert_eq!(
            translator.get("account/messages.nested.greeting", &[("name", "ana")], None),
            "Bienvenue, Ana\n"
        );
        assert_eq!(
            translator.choice("account/messages.plural", Number::from(2), &[], None),
            "2 pommes"
        );
    }

    #[test]
    fn rejects_executable_php_before_writing_dictionaries() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        let output = root.path().join("output");
        fs::create_dir_all(input.join("fr")).unwrap();
        fs::write(input.join("en.json"), "{}").unwrap();
        fs::write(
            input.join("fr/messages.php"),
            "<?php return ['name' => getenv('NAME')];",
        )
        .unwrap();

        let error = migrate(&input, &output).unwrap_err();
        assert!(error.contains("fr/messages.php"), "{error}");
        assert!(error.contains("unsupported expression"), "{error}");
        assert!(!output.exists());
    }
}
