//! Bounded `serde::Serializer` producing `serde_json::Value` for `@json` / `@js` in AOT mode
//! without unbounded memory allocation before [`crate::encode::encode_json`] runs.

use std::fmt;

use serde::{
    Serialize,
    ser::{
        self, Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
        SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
    },
};
use serde_json::{Map, Number, Value};

use crate::{
    data_json::MAX_DEPTH,
    error::{Error, ErrorKind, LimitDiagnostic, Result},
};

struct BudgetState {
    remaining_bytes: usize,
    remaining_entries: usize,
}

impl BudgetState {
    fn charge_bytes(&mut self, bytes: usize) -> std::result::Result<(), SerErr> {
        if bytes > self.remaining_bytes {
            return Err(SerErr(LimitDiagnostic::JsonOutput.error(None)));
        }
        self.remaining_bytes -= bytes;
        Ok(())
    }

    fn charge_entry(&mut self) -> std::result::Result<(), SerErr> {
        if self.remaining_entries == 0 {
            return Err(SerErr(LimitDiagnostic::JsonExpansion.error(None)));
        }
        self.remaining_entries -= 1;
        Ok(())
    }
}

#[derive(Debug)]
struct SerErr(Error);

impl fmt::Display for SerErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for SerErr {}

impl ser::Error for SerErr {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(Error::new(
            ErrorKind::Render,
            format!("JSON serialization failed: {msg}"),
            None,
        ))
    }
}

/// Serializes `value` into a `serde_json::Value` while enforcing depth, entry expansion, and
/// byte caps so oversized inputs fail with [`ErrorKind::Limit`] before allocating unbounded memory.
pub(super) fn serialize_bounded<T: Serialize + ?Sized>(
    value: &T,
    max_bytes: usize,
    max_entries: usize,
) -> Result<Value> {
    let mut state = BudgetState {
        remaining_bytes: max_bytes,
        remaining_entries: max_entries,
    };
    value
        .serialize(BoundedSerializer {
            state: &mut state,
            depth: MAX_DEPTH,
        })
        .map_err(|err| err.0)
}

struct BoundedSerializer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
}

impl<'a> BoundedSerializer<'a> {
    fn descend(&mut self) -> std::result::Result<usize, SerErr> {
        self.depth
            .checked_sub(1)
            .ok_or_else(|| SerErr(LimitDiagnostic::JsonEncodingDepth.error(None)))
    }
}

impl<'a> Serializer for BoundedSerializer<'a> {
    type Ok = Value;
    type Error = SerErr;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = TupleVariantSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = StructSer<'a>;
    type SerializeStructVariant = StructVariantSer<'a>;

    fn serialize_bool(self, v: bool) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(if v { 4 } else { 5 })?;
        Ok(Value::Bool(v))
    }

    fn serialize_i8(self, v: i8) -> std::result::Result<Value, SerErr> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i16(self, v: i16) -> std::result::Result<Value, SerErr> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i32(self, v: i32) -> std::result::Result<Value, SerErr> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i64(self, v: i64) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(1)?;
        Ok(Value::Number(Number::from(v)))
    }

    fn serialize_u8(self, v: u8) -> std::result::Result<Value, SerErr> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u16(self, v: u16) -> std::result::Result<Value, SerErr> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u32(self, v: u32) -> std::result::Result<Value, SerErr> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u64(self, v: u64) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(1)?;
        Ok(Value::Number(Number::from(v)))
    }

    fn serialize_f32(self, v: f32) -> std::result::Result<Value, SerErr> {
        self.serialize_f64(f64::from(v))
    }

    fn serialize_f64(self, v: f64) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(1)?;
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }

    fn serialize_char(self, v: char) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(v.len_utf8() + 2)?;
        let mut s = String::with_capacity(v.len_utf8());
        s.push(v);
        Ok(Value::String(s))
    }

    fn serialize_str(self, v: &str) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(v.len().saturating_add(2))?;
        Ok(Value::String(v.to_owned()))
    }

    fn serialize_bytes(self, v: &[u8]) -> std::result::Result<Value, SerErr> {
        let mut items = Vec::new();
        for &byte in v {
            self.state.charge_entry()?;
            self.state.charge_bytes(1)?;
            items.push(Value::Number(Number::from(byte)));
        }
        Ok(Value::Array(items))
    }

    fn serialize_none(self) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(4)?;
        Ok(Value::Null)
    }

    fn serialize_some<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> std::result::Result<Value, SerErr> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> std::result::Result<Value, SerErr> {
        self.state.charge_bytes(4)?;
        Ok(Value::Null)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> std::result::Result<Value, SerErr> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> std::result::Result<Value, SerErr> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> std::result::Result<Value, SerErr> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> std::result::Result<Value, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_entry()?;
        self.state.charge_bytes(variant.len().saturating_add(4))?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: next_depth,
        })?;
        let mut map = Map::new();
        map.insert(variant.to_owned(), val);
        Ok(Value::Object(map))
    }

    fn serialize_seq(
        mut self,
        len: Option<usize>,
    ) -> std::result::Result<Self::SerializeSeq, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_bytes(2)?;
        let cap = len.unwrap_or(0).min(self.state.remaining_entries).min(1024);
        Ok(SeqSer {
            state: self.state,
            depth: next_depth,
            items: Vec::with_capacity(cap),
        })
    }

    fn serialize_tuple(self, len: usize) -> std::result::Result<Self::SerializeTuple, SerErr> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeTupleStruct, SerErr> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(
        mut self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeTupleVariant, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_entry()?;
        self.state.charge_bytes(variant.len().saturating_add(6))?;
        let cap = len.min(self.state.remaining_entries).min(1024);
        Ok(TupleVariantSer {
            state: self.state,
            depth: next_depth,
            variant,
            items: Vec::with_capacity(cap),
        })
    }

    fn serialize_map(
        mut self,
        len: Option<usize>,
    ) -> std::result::Result<Self::SerializeMap, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_bytes(2)?;
        let cap = len.unwrap_or(0).min(self.state.remaining_entries).min(1024);
        Ok(MapSer {
            state: self.state,
            depth: next_depth,
            entries: Map::with_capacity(cap),
            next_key: None,
        })
    }

    fn serialize_struct(
        mut self,
        _name: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStruct, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_bytes(2)?;
        let cap = len.min(self.state.remaining_entries).min(1024);
        Ok(StructSer {
            state: self.state,
            depth: next_depth,
            entries: Map::with_capacity(cap),
        })
    }

    fn serialize_struct_variant(
        mut self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStructVariant, SerErr> {
        let next_depth = self.descend()?;
        self.state.charge_entry()?;
        self.state.charge_bytes(variant.len().saturating_add(6))?;
        let cap = len.min(self.state.remaining_entries).min(1024);
        Ok(StructVariantSer {
            state: self.state,
            depth: next_depth,
            variant,
            entries: Map::with_capacity(cap),
        })
    }
}

struct SeqSer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
    items: Vec<Value>,
}

impl SerializeSeq for SeqSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_element<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        self.state.charge_entry()?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        self.items.push(val);
        Ok(())
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        Ok(Value::Array(self.items))
    }
}

impl SerializeTuple for SeqSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_element<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        Ok(Value::Array(self.items))
    }
}

impl SerializeTupleStruct for SeqSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        Ok(Value::Array(self.items))
    }
}

struct TupleVariantSer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
    variant: &'static str,
    items: Vec<Value>,
}

impl SerializeTupleVariant for TupleVariantSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        self.state.charge_entry()?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        self.items.push(val);
        Ok(())
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        let mut map = Map::new();
        map.insert(self.variant.to_owned(), Value::Array(self.items));
        Ok(Value::Object(map))
    }
}

struct MapSer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
    entries: Map<String, Value>,
    next_key: Option<String>,
}

impl SerializeMap for MapSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> std::result::Result<(), SerErr> {
        self.state.charge_entry()?;
        let k = key.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        let key_str = match k {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => {
                return Err(SerErr::custom("JSON map key must be a string or scalar"));
            }
        };
        self.next_key = Some(key_str);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        let key = self
            .next_key
            .take()
            .ok_or_else(|| SerErr::custom("serialize_value called before serialize_key"))?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        self.entries.insert(key, val);
        Ok(())
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        Ok(Value::Object(self.entries))
    }
}

struct StructSer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
    entries: Map<String, Value>,
}

impl SerializeStruct for StructSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        self.state.charge_entry()?;
        self.state.charge_bytes(key.len().saturating_add(3))?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        self.entries.insert(key.to_owned(), val);
        Ok(())
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        Ok(Value::Object(self.entries))
    }
}

struct StructVariantSer<'a> {
    state: &'a mut BudgetState,
    depth: usize,
    variant: &'static str,
    entries: Map<String, Value>,
}

impl SerializeStructVariant for StructVariantSer<'_> {
    type Ok = Value;
    type Error = SerErr;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), SerErr> {
        self.state.charge_entry()?;
        self.state.charge_bytes(key.len().saturating_add(3))?;
        let val = value.serialize(BoundedSerializer {
            state: self.state,
            depth: self.depth,
        })?;
        self.entries.insert(key.to_owned(), val);
        Ok(())
    }

    fn end(self) -> std::result::Result<Value, SerErr> {
        let mut map = Map::new();
        map.insert(self.variant.to_owned(), Value::Object(self.entries));
        Ok(Value::Object(map))
    }
}
