use laravel_rust_format_core::{PhpNumber, php};

use crate::{
    error::Result,
    translate::{EMPTY, Number, TranslationLine, Translator},
    value::Value,
};

use super::{CallLimits, fault, key, string};

pub(crate) fn call<'a>(
    name: &str,
    args: &[Value<'a>],
    translator: Option<&(dyn Translator + Send + Sync)>,
    request_locale: Option<&str>,
    limits: CallLimits,
) -> Option<Result<Value<'a>>> {
    let plural = match name {
        "__" | "trans" => false,
        "trans_choice" => true,
        _ => return None,
    };
    Some(translate(
        name,
        plural,
        args,
        translator,
        request_locale,
        limits,
    ))
}

fn translate<'a>(
    name: &str,
    plural: bool,
    args: &[Value<'a>],
    translator: Option<&(dyn Translator + Send + Sync)>,
    request_locale: Option<&str>,
    limits: CallLimits,
) -> Result<Value<'a>> {
    let (message, number, optional) = match (plural, args) {
        (false, [message, optional @ ..]) if optional.len() <= 2 => (message, None, optional),
        (true, [message, count, optional @ ..]) if optional.len() <= 2 => {
            (message, Some(number(count)?), optional)
        }
        _ => return Err(fault(format!("invalid arguments for {name}"))),
    };
    let message = string(message)?;
    let locale = optional
        .get(1)
        .filter(|locale| !locale.is_null())
        .map(string)
        .transpose()?
        .filter(|locale| !matches!(*locale, "" | "0"))
        .or(request_locale);
    let entries = if let Some(replacements) = optional.first() {
        if replacements.type_name() != "map"
            && !matches!(replacements, Value::List(items) if items.is_empty())
        {
            return Err(fault("translation replacements must be a map"));
        }
        replacements.entries(limits.expansion)?
    } else {
        Vec::new()
    };
    let replacements = entries
        .iter()
        .map(|(name, value)| {
            let name = key(name)?;
            let value = if let Some(number) = number
                && name == "count"
                && value.is_null()
            {
                php::echo(number.php())
            } else {
                replacement(value)?
            };
            limits.check_bytes(name.len().checked_add(value.len()))?;
            Ok((name, value))
        })
        .collect::<Result<Vec<_>>>()?;
    let replace: Vec<_> = replacements
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let translator = translator.unwrap_or(&*EMPTY);
    match number {
        Some(number) => translator
            .choice_for_template(message, number, &replace, locale, limits.output)
            .map(Value::string),
        None => match translator.get_for_template(message, &replace, locale, limits.output)? {
            TranslationLine::Text(text) => Ok(Value::string(text)),
            TranslationLine::Trusted(text) => Ok(Value::html(text)),
        },
    }
}

fn number(value: &Value<'_>) -> Result<Number> {
    match value.scalar() {
        Value::Int(number) => Ok(Number::Int(number)),
        Value::Float(number) => Ok(Number::Float(number)),
        _ => Err(fault("trans_choice expects an integer or float")),
    }
}

fn replacement(value: &Value<'_>) -> Result<String> {
    match value {
        Value::Map(_) | Value::List(_) => value.display(),
        value => match value.scalar() {
            Value::Bool(value) => Ok(if value { "1".into() } else { String::new() }),
            Value::Float(value) => Ok(php::echo(PhpNumber::Float(value))),
            value => value.display(),
        },
    }
}
