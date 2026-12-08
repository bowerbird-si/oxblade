use super::{
    Args, Result, Value, ValueMap, array_value, data_depth_error, expansion_error, render_error,
};
use crate::{
    encode::{ArrayKey, EncodingLimits, JsonFlags, JsonKind, JsonValue, encode_json},
    error::{Error, ErrorKind},
    value::Object,
};

const OBJECT_AS_ARRAY: i64 = 1;
const BIGINT_AS_STRING: i64 = 2;
const THROW_ON_ERROR: i64 = 1 << 22;

#[derive(Debug)]
pub(in crate::formatting) struct DecodedObject<'a>(ValueMap<'a>);

struct DecodedObjectMarker;

fn is_decoded_object(value: &Value<'_>) -> bool {
    matches!(value, Value::Object(object) if object.as_any().is_some_and(|object| object.is::<DecodedObjectMarker>()))
}

pub(in crate::formatting) fn contains_decoded_object(value: &Value<'_>, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    match value {
        Value::Map(fields) => fields
            .values()
            .any(|value| contains_decoded_object(value, depth - 1)),
        Value::List(items) => items
            .iter()
            .any(|value| contains_decoded_object(value, depth - 1)),
        _ => is_decoded_object(value),
    }
}

pub(in crate::formatting) fn contains_native_container(value: &Value<'_>, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    match value {
        Value::Map(fields) => fields
            .values()
            .any(|value| contains_native_container(value, depth - 1)),
        Value::List(items) => items
            .iter()
            .any(|value| contains_native_container(value, depth - 1)),
        Value::Object(object) => {
            object.native_seq_len().is_some() || object.native_map_len().is_some()
        }
        _ => false,
    }
}

impl<'a> Object<'a> for DecodedObject<'a> {
    fn type_name(&self) -> &'static str {
        "stdClass"
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(&DecodedObjectMarker)
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.0.get(name).cloned()
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(expansion_error());
        }
        Ok(self
            .0
            .iter()
            .map(|(key, value)| (Value::string(key.clone()), value.clone()))
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Object(Box::new(self.0.iter().map(|(key, value)| {
            (ArrayKey::from(key.as_str()), value as &dyn JsonValue)
        })))
    }
}

pub(in crate::formatting) fn encode_decoded<'a>(
    value: &Value<'a>,
    args: Args<'_, 'a, '_>,
) -> Result<Value<'a>> {
    let bits = args.int_or(1, 0)?;
    let names = [
        (1, "hex_tag"),
        (2, "hex_amp"),
        (4, "hex_apos"),
        (8, "hex_quot"),
        (64, "unescaped_slashes"),
        (128, "pretty_print"),
        (256, "unescaped_unicode"),
        (1024, "preserve_zero_fraction"),
    ];
    let flags = JsonFlags::from_names(
        names
            .into_iter()
            .filter_map(|(bit, name)| (bits & bit != 0).then_some(name)),
    )
    .map_err(|_| args.invalid(1, "supported PHP JSON flags"))?;
    let limits = EncodingLimits {
        output: args.limits.output,
        expansion: args.limits.expansion,
        work: args.limits.work,
    };
    encode_json(
        value,
        Some(flags),
        Some(args.limits.data_depth() as i32 + 1),
        limits,
    )
    .map(|(text, _)| Value::string(text))
    .map_err(|error| {
        error.limit_diagnostic().map_or_else(
            || render_error(error.to_string()),
            |diagnostic| diagnostic.error(None),
        )
    })
}

pub(super) fn json_decode<'a>(args: Args<'_, 'a, '_>) -> Result<Value<'a>> {
    let text = super::scalar_string(args, 0)?;
    args.limits.check_bytes(Some(text.len()))?;
    let depth = if args.len() < 3 {
        512
    } else {
        super::weak_int(args, 2)?
    };
    if !(1..=i64::from(i32::MAX)).contains(&depth) {
        return Err(args.invalid(2, "a JSON depth between 1 and 2147483647"));
    }
    let flags = if args.len() < 4 {
        0
    } else {
        super::weak_int(args, 3)?
    };
    let associative = if args.is_null(1) {
        flags & OBJECT_AS_ARRAY != 0
    } else {
        super::weak_bool(args, 1)?
    };
    let mut decoder = Decoder {
        remaining: &text,
        limits: args.limits,
        entries: args.limits.expansion,
        associative,
        bigints: flags & BIGINT_AS_STRING != 0,
    };
    match decoder.value(depth as usize - 1, args.limits.data_depth()) {
        Ok(value) => {
            if decoder.byte()?.is_none() {
                Ok(value)
            } else if flags & THROW_ON_ERROR == 0 {
                Ok(Value::Null)
            } else {
                Err(syntax_error())
            }
        }
        Err(error) if error.kind == ErrorKind::Limit => Err(error),
        Err(_) if flags & THROW_ON_ERROR == 0 => Ok(Value::Null),
        Err(error) => Err(error),
    }
}

// serde_json decodes individual quoted strings. Tokenizing numbers here preserves PHP's
// original big integers with JSON_BIGINT_AS_STRING, and accepts double overflow as infinity.
struct Decoder<'s, 'b> {
    remaining: &'s str,
    limits: crate::library::CallLimits<'b>,
    entries: usize,
    associative: bool,
    bigints: bool,
}

impl Decoder<'_, '_> {
    fn byte(&mut self) -> Result<Option<u8>> {
        while let Some(&byte) = self.remaining.as_bytes().first() {
            self.limits.charge_work(1)?;
            if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                return Ok(Some(byte));
            }
            self.remaining = &self.remaining[1..];
        }
        Ok(None)
    }

    fn take(&mut self, byte: u8) -> Result<bool> {
        if self.byte()? == Some(byte) {
            self.remaining = &self.remaining[1..];
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn value<'a>(&mut self, depth: usize, budget: usize) -> Result<Value<'a>> {
        match self.byte()? {
            Some(b'[' | b'{') => {
                if depth == 0 {
                    return Err(render_error("maximum PHP JSON stack depth exceeded"));
                }
                let budget = budget.checked_sub(1).ok_or_else(data_depth_error)?;
                let object = self.take(b'{')?;
                if !object {
                    self.take(b'[')?;
                }
                self.container(object, depth - 1, budget)
            }
            Some(b'"') => self.string().map(Value::string),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => {
                for (literal, value) in [
                    ("null", Value::Null),
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                ] {
                    if crate::library::text_work::affix(
                        self.remaining,
                        literal,
                        false,
                        self.limits,
                    )? {
                        self.remaining = &self.remaining[literal.len()..];
                        return Ok(value);
                    }
                }
                Err(syntax_error())
            }
        }
    }

    fn container<'a>(&mut self, object: bool, depth: usize, budget: usize) -> Result<Value<'a>> {
        let close = if object { b'}' } else { b']' };
        let mut fields = ValueMap::new();
        let mut items = Vec::new();
        if !self.take(close)? {
            loop {
                self.entries = self.entries.checked_sub(1).ok_or_else(expansion_error)?;
                self.limits.charge_work(1)?;
                if object {
                    let key = self.string()?;
                    if !self.take(b':')? || !self.associative && key.starts_with('\0') {
                        return Err(syntax_error());
                    }
                    fields.insert(key, self.value(depth, budget)?);
                } else {
                    items.push(self.value(depth, budget)?);
                }
                if self.take(close)? {
                    break;
                }
                if !self.take(b',')? {
                    return Err(syntax_error());
                }
            }
        }
        Ok(if !object {
            Value::List(items)
        } else if self.associative {
            array_value(fields)
        } else {
            Value::object(DecodedObject(fields))
        })
    }

    fn string(&mut self) -> Result<String> {
        self.byte()?;
        let token = crate::formatting::json_predicate::quoted_token(self.remaining, self.limits)?
            .ok_or_else(syntax_error)?;
        self.limits.charge_work(token.len())?;
        let text = serde_json::from_str(token).map_err(|_| syntax_error())?;
        self.remaining = &self.remaining[token.len()..];
        Ok(text)
    }

    fn number<'a>(&mut self) -> Result<Value<'a>> {
        let start = self.remaining;
        self.limits.charge_work(1)?;
        if self.remaining.starts_with('-') {
            self.remaining = &self.remaining[1..];
        }
        self.consume_digits(true)?;
        self.limits.charge_work(1)?;
        let fraction = self.remaining.starts_with('.');
        if fraction {
            self.remaining = &self.remaining[1..];
            self.consume_digits(false)?;
        }
        self.limits.charge_work(1)?;
        let exponent = self.remaining.starts_with(['e', 'E']);
        if exponent {
            self.remaining = &self.remaining[1..];
            self.limits.charge_work(1)?;
            if self.remaining.starts_with(['+', '-']) {
                self.remaining = &self.remaining[1..];
            }
            self.consume_digits(false)?;
        }
        let number = &start[..start.len() - self.remaining.len()];
        self.limits.charge_work(number.len())?;
        if !fraction && !exponent {
            if let Ok(value) = number.parse() {
                return Ok(Value::Int(value));
            }
            self.limits.charge_work(number.len())?;
            if self.bigints {
                return Ok(Value::string(number.to_owned()));
            }
        }
        number.parse().map(Value::Float).map_err(|_| syntax_error())
    }

    fn consume_digits(&mut self, integer: bool) -> Result<()> {
        let mut digits = 0;
        for byte in self.remaining.bytes() {
            self.limits.charge_work(1)?;
            if !byte.is_ascii_digit() {
                break;
            }
            digits += 1;
            if integer && digits == 1 && byte == b'0' {
                break;
            }
        }
        if digits == 0 {
            return Err(syntax_error());
        }
        self.remaining = &self.remaining[digits..];
        Ok(())
    }
}

fn syntax_error() -> Error {
    render_error("invalid PHP JSON input")
}
