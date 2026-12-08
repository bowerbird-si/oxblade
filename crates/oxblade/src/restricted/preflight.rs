//! Bounded JSON data preflight and feature-unification-safe numeric validation.

use std::fmt;

use serde::{
    Serialize, Serializer,
    ser::{Impossible, SerializeStruct},
};
use serde_json::{Map, Number, Value};

use super::{
    budget::{PhaseMeter, RestrictedLimits},
    diag::RestrictedFailure,
};

/// Exact classified JSON number accepted by restricted mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum JsonNumber {
    Int(i64),
    Float(f64),
}

/// Compares two validated restricted numbers without rounding `i64` to `f64`.
///
/// For mixed pairs, the float must be integral and in `[-2^63, 2^63)` so its exact
/// integer value converts cleanly to `i64`.
#[inline]
pub(crate) fn numbers_equal(left: JsonNumber, right: JsonNumber) -> bool {
    match (left, right) {
        (JsonNumber::Int(a), JsonNumber::Int(b)) => a == b,
        (JsonNumber::Float(a), JsonNumber::Float(b)) => a == b,
        (JsonNumber::Int(i), JsonNumber::Float(f)) | (JsonNumber::Float(f), JsonNumber::Int(i)) => {
            // -2^63 == -9223372036854775808.0 is exact in f64 (== i64::MIN).
            // +2^63 == +9223372036854775808.0 is exact in f64 (== i64::MAX + 1),
            // so strict `<` excludes +2^63 and guarantees `f as i64` is exact.
            const MIN_F64: f64 = -9_223_372_036_854_775_808.0;
            const MAX_EXCL_F64: f64 = 9_223_372_036_854_775_808.0;
            f.is_finite()
                && f.fract() == 0.0
                && (MIN_F64..MAX_EXCL_F64).contains(&f)
                && (f as i64) == i
        }
    }
}

/// Validates and decodes a `serde_json::Number` using a bounded number-only Serde receiver.
///
/// Safe under `serde_json/arbitrary_precision` feature unification: never calls `as_f64()`,
/// `to_string()`, or any method that could scan an unchecked arbitrary-precision text buffer
/// before verifying its length against `max_number_bytes` and charging the active phase meter.
pub(crate) fn decode_json_number(
    number: &Number,
    max_number_bytes: usize,
    meter: &mut PhaseMeter,
    offset: Option<u32>,
) -> Result<JsonNumber, RestrictedFailure> {
    decode_serializable_number(number, max_number_bytes, meter, offset)
}

/// Generic entry point accepting any Serde-serializable number shape (used directly in
/// unit tests to pin both ordinary and `$serde_json::private::Number` arbitrary-precision shapes).
pub(crate) fn decode_serializable_number<T: Serialize + ?Sized>(
    value: &T,
    max_number_bytes: usize,
    meter: &mut PhaseMeter,
    offset: Option<u32>,
) -> Result<JsonNumber, RestrictedFailure> {
    meter.charge_work(1, offset)?;
    let receiver = NumberReceiver {
        max_number_bytes,
        meter,
        offset,
    };
    value.serialize(receiver).map_err(|err| err.0)
}

#[derive(Debug)]
struct NumberSerError(RestrictedFailure);

impl fmt::Display for NumberSerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.code)
    }
}

impl std::error::Error for NumberSerError {}

impl serde::ser::Error for NumberSerError {
    fn custom<T: fmt::Display>(_msg: T) -> Self {
        Self(RestrictedFailure::render(
            "restricted.invalid-number",
            None,
            None,
        ))
    }
}

struct NumberReceiver<'m> {
    max_number_bytes: usize,
    meter: &'m mut PhaseMeter,
    offset: Option<u32>,
}

impl<'m> NumberReceiver<'m> {
    fn reject(&self) -> NumberSerError {
        NumberSerError(RestrictedFailure::render(
            "restricted.invalid-number",
            self.offset,
            None,
        ))
    }

    fn reject_range(&self) -> NumberSerError {
        NumberSerError(RestrictedFailure::render(
            "restricted.number-out-of-range",
            self.offset,
            None,
        ))
    }
}

impl<'m> Serializer for NumberReceiver<'m> {
    type Ok = JsonNumber;
    type Error = NumberSerError;

    type SerializeSeq = Impossible<JsonNumber, NumberSerError>;
    type SerializeTuple = Impossible<JsonNumber, NumberSerError>;
    type SerializeTupleStruct = Impossible<JsonNumber, NumberSerError>;
    type SerializeTupleVariant = Impossible<JsonNumber, NumberSerError>;
    type SerializeMap = Impossible<JsonNumber, NumberSerError>;
    type SerializeStruct = ArbitraryPrecisionNumber<'m>;
    type SerializeStructVariant = Impossible<JsonNumber, NumberSerError>;

    fn serialize_i8(self, v: i8) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_i16(self, v: i16) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_i32(self, v: i32) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_i64(self, v: i64) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(v))
    }

    fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_u16(self, v: u16) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
        Ok(JsonNumber::Int(i64::from(v)))
    }

    fn serialize_u64(self, v: u64) -> Result<Self::Ok, Self::Error> {
        i64::try_from(v)
            .map(JsonNumber::Int)
            .map_err(|_| self.reject_range())
    }

    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        let f = f64::from(v);
        if f.is_finite() {
            Ok(JsonNumber::Float(f))
        } else {
            Err(self.reject_range())
        }
    }

    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        if v.is_finite() {
            Ok(JsonNumber::Float(v))
        } else {
            Err(self.reject_range())
        }
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        if name == "$serde_json::private::Number" && len == 1 {
            Ok(ArbitraryPrecisionNumber {
                max_number_bytes: self.max_number_bytes,
                meter: self.meter,
                offset: self.offset,
                value: None,
            })
        } else {
            Err(self.reject())
        }
    }

    fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_str(self, _: &str) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(self.reject())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(self.reject())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(self.reject())
    }
}

struct ArbitraryPrecisionNumber<'m> {
    max_number_bytes: usize,
    meter: &'m mut PhaseMeter,
    offset: Option<u32>,
    value: Option<JsonNumber>,
}

impl SerializeStruct for ArbitraryPrecisionNumber<'_> {
    type Ok = JsonNumber;
    type Error = NumberSerError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if key != "$serde_json::private::Number" || self.value.is_some() {
            return Err(NumberSerError(RestrictedFailure::render(
                "restricted.invalid-number",
                self.offset,
                None,
            )));
        }
        let parsed = value.serialize(BoundedNumberStrReceiver {
            max_number_bytes: self.max_number_bytes,
            meter: self.meter,
            offset: self.offset,
        })?;
        self.value = Some(parsed);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.value.ok_or_else(|| {
            NumberSerError(RestrictedFailure::render(
                "restricted.invalid-number",
                self.offset,
                None,
            ))
        })
    }
}

struct BoundedNumberStrReceiver<'m> {
    max_number_bytes: usize,
    meter: &'m mut PhaseMeter,
    offset: Option<u32>,
}

impl BoundedNumberStrReceiver<'_> {
    fn reject(&self) -> NumberSerError {
        NumberSerError(RestrictedFailure::render(
            "restricted.invalid-number",
            self.offset,
            None,
        ))
    }
}

impl Serializer for BoundedNumberStrReceiver<'_> {
    type Ok = JsonNumber;
    type Error = NumberSerError;

    type SerializeSeq = Impossible<JsonNumber, NumberSerError>;
    type SerializeTuple = Impossible<JsonNumber, NumberSerError>;
    type SerializeTupleStruct = Impossible<JsonNumber, NumberSerError>;
    type SerializeTupleVariant = Impossible<JsonNumber, NumberSerError>;
    type SerializeMap = Impossible<JsonNumber, NumberSerError>;
    type SerializeStruct = Impossible<JsonNumber, NumberSerError>;
    type SerializeStructVariant = Impossible<JsonNumber, NumberSerError>;

    fn serialize_str(self, raw: &str) -> Result<Self::Ok, Self::Error> {
        // Check byte length BEFORE charging, scanning, copying, or parsing.
        if raw.len() > self.max_number_bytes {
            return Err(NumberSerError(RestrictedFailure::limit(
                "restricted.number-length-limit",
                self.offset,
                None,
            )));
        }
        self.meter
            .charge_work(raw.len(), self.offset)
            .map_err(NumberSerError)?;
        parse_bounded_json_number_str(raw, self.offset).map_err(NumberSerError)
    }

    fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_u32(self, _: u32) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(self.reject())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(self.reject())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(self.reject())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(self.reject())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(self.reject())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(self.reject())
    }
}

/// Validates RFC 8259 JSON number grammar and classifies into `i64` or finite `f64`.
fn parse_bounded_json_number_str(
    raw: &str,
    offset: Option<u32>,
) -> Result<JsonNumber, RestrictedFailure> {
    let bytes = raw.as_bytes();
    let invalid = || RestrictedFailure::render("restricted.invalid-number", offset, None);
    let out_of_range = || RestrictedFailure::render("restricted.number-out-of-range", offset, None);

    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'0') => {
            i += 1;
        }
        Some(b'1'..=b'9') => {
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return Err(invalid()),
    }

    let mut is_float = false;
    if bytes.get(i) == Some(&b'.') {
        is_float = true;
        i += 1;
        let frac_start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == frac_start {
            return Err(invalid());
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        is_float = true;
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == exp_start {
            return Err(invalid());
        }
    }
    if i != bytes.len() {
        return Err(invalid());
    }

    if !is_float {
        // Reject `-0`? RFC 8259 allows `-0` as an integer spelling and Rust `"-0".parse::<i64>()` == Ok(0).
        raw.parse::<i64>()
            .map(JsonNumber::Int)
            .map_err(|_| out_of_range())
    } else {
        let f = raw.parse::<f64>().map_err(|_| out_of_range())?;
        if f.is_finite() {
            Ok(JsonNumber::Float(f))
        } else {
            Err(out_of_range())
        }
    }
}

enum CursorFrame<'a> {
    Object(serde_json::map::Iter<'a>),
    Array(std::slice::Iter<'a, Value>),
}

/// Validates a borrowed JSON root object iteratively under phase P.
///
/// Checks container depth (root = 1), total values (root = 1), per-container width,
/// per-string/key bytes, cumulative string+key bytes, and bounded numeric classification
/// on every single entry, even when a template will not touch those values.
pub(crate) fn preflight_json(
    root: &Map<String, Value>,
    limits: &RestrictedLimits,
    meter: &mut PhaseMeter,
) -> Result<(), RestrictedFailure> {
    if limits.json_depth == 0 {
        return Err(RestrictedFailure::limit(
            "restricted.json-depth-limit",
            None,
            None,
        ));
    }
    if limits.json_values == 0 {
        return Err(RestrictedFailure::limit(
            "restricted.json-value-limit",
            None,
            None,
        ));
    }
    if root.len() > limits.json_width {
        return Err(RestrictedFailure::limit(
            "restricted.json-width-limit",
            None,
            None,
        ));
    }
    meter.charge_work(1, None)?;

    let stack_bytes = limits
        .json_depth
        .checked_mul(size_of::<CursorFrame<'_>>())
        .ok_or_else(|| RestrictedFailure::limit("restricted.prep-alloc-limit", None, None))?;
    meter.charge_owned(stack_bytes, limits.json_depth, None)?;
    let mut stack = Vec::with_capacity(limits.json_depth);
    stack.push(CursorFrame::Object(root.iter()));

    let mut total_values = 1usize; // Root object itself counts as 1 value.
    let mut total_text_bytes = 0usize;

    let charge_text = |text: &str,
                       total_text: &mut usize,
                       meter: &mut PhaseMeter|
     -> Result<(), RestrictedFailure> {
        let len = text.len();
        if len > limits.json_max_text_bytes {
            return Err(RestrictedFailure::limit(
                "restricted.json-string-limit",
                None,
                None,
            ));
        }
        let next_total = total_text
            .checked_add(len)
            .filter(|&sum| sum <= limits.json_total_text_bytes)
            .ok_or_else(|| {
                RestrictedFailure::limit("restricted.json-text-total-limit", None, None)
            })?;
        meter.charge_work(1usize.saturating_add(len), None)?;
        *total_text = next_total;
        Ok(())
    };

    while let Some(frame) = stack.last_mut() {
        let next_value = match frame {
            CursorFrame::Object(iter) => match iter.next() {
                Some((key, value)) => {
                    charge_text(key, &mut total_text_bytes, meter)?;
                    Some(value)
                }
                None => None,
            },
            CursorFrame::Array(iter) => iter.next(),
        };

        let Some(value) = next_value else {
            stack.pop();
            continue;
        };

        total_values = total_values
            .checked_add(1)
            .filter(|&count| count <= limits.json_values)
            .ok_or_else(|| RestrictedFailure::limit("restricted.json-value-limit", None, None))?;
        meter.charge_work(1, None)?;

        match value {
            Value::Null | Value::Bool(_) => {}
            Value::Number(num) => {
                let _ = decode_json_number(num, limits.json_max_number_bytes, meter, None)?;
            }
            Value::String(text) => {
                charge_text(text, &mut total_text_bytes, meter)?;
            }
            Value::Array(items) => {
                if stack.len() >= limits.json_depth {
                    return Err(RestrictedFailure::limit(
                        "restricted.json-depth-limit",
                        None,
                        None,
                    ));
                }
                if items.len() > limits.json_width {
                    return Err(RestrictedFailure::limit(
                        "restricted.json-width-limit",
                        None,
                        None,
                    ));
                }
                stack.push(CursorFrame::Array(items.iter()));
            }
            Value::Object(entries) => {
                if stack.len() >= limits.json_depth {
                    return Err(RestrictedFailure::limit(
                        "restricted.json-depth-limit",
                        None,
                        None,
                    ));
                }
                if entries.len() > limits.json_width {
                    return Err(RestrictedFailure::limit(
                        "restricted.json-width-limit",
                        None,
                        None,
                    ));
                }
                stack.push(CursorFrame::Object(entries.iter()));
            }
        }
    }

    meter.release_live(stack_bytes);
    Ok(())
}
