use laravel_rust_format_core::{PhpNumber, php};

use crate::{
    error::{Error, ErrorKind, Result},
    translate::{EMPTY, MIN_MATCHER_STATES, Number, TranslationLine, Translator},
    value::Value,
};

use super::{CallLimits, fault, key, string};

pub(crate) fn call<'a>(
    name: &str,
    args: &[Value<'a>],
    translator: Option<&(dyn Translator + Send + Sync)>,
    request_locale: Option<&str>,
    limits: CallLimits<'_>,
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
    limits: CallLimits<'_>,
) -> Result<Value<'a>> {
    let (message, number, optional) = match (plural, args) {
        (false, [message, optional @ ..]) if optional.len() <= 2 => (message, None, optional),
        (true, [message, count, optional @ ..]) if optional.len() <= 2 => {
            (message, Some(number(count)?), optional)
        }
        _ => return Err(fault(format!("invalid arguments for {name}"))),
    };
    let message = string(message)?;
    limits.charge_work(message.len())?;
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
        if let Some(budget) = limits.work {
            replacements.charge_entries_work(budget)?;
        }
        replacements.entries(limits.expansion)?
    } else {
        Vec::new()
    };
    let mut key_bytes = limits.output.max(MIN_MATCHER_STATES);
    let replacements = entries
        .iter()
        .map(|(name, value)| {
            limits.charge_text(name)?;
            limits.charge_copy(value)?;
            limits.charge_text(value)?;
            let name = key(name)?;
            key_bytes = key_bytes.checked_sub(name.len()).ok_or_else(|| {
                Error::new(
                    ErrorKind::Limit,
                    "translation replacement key byte limit exceeded",
                    None,
                )
            })?;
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
            .choice_metered(
                message,
                number,
                &replace,
                locale,
                limits.output,
                limits.work,
            )
            .map(Value::string),
        None => {
            match translator.get_metered(message, &replace, locale, limits.output, limits.work)? {
                TranslationLine::Text(text) => Ok(Value::string(text)),
                TranslationLine::Trusted(text) => Ok(Value::html(text)),
            }
        }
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
