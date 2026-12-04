use mago_syntax::cst::{
    ArrayElement, BinaryOperator, CompositeString, DeclareBody, Expression, Literal, Statement,
    StringPart, UnaryPrefixOperator,
};
use serde_json::{Map, Value};

use crate::php::{self, Issue};

const STATIC_ARRAY: Issue = Issue("lang", "expected a single return of a static PHP array");
const STATIC_VALUE: Issue = Issue("lang", "unsupported expression in the language array");
pub(crate) const MAX_DEPTH: usize = 96;

pub(crate) fn parse(source: &str) -> php::Result<Value> {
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
