//! Bounded JSON serialization for core and adapter view data.

use std::{collections::BTreeMap, fmt};

use serde::ser::{
    self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde::{Serialize, ser::Error as _};
use serde_json::{Map, Value};

use crate::{
    error::{Error, ErrorKind},
    library::fault,
    value::MAX_OWNED_DATA_DEPTH,
};

/// Maximum container depth of a prepared view data tree.
pub const MAX_DEPTH: usize = MAX_OWNED_DATA_DEPTH;

fn depth_error() -> Error {
    Error::new(
        ErrorKind::Limit,
        "view JSON data depth limit exceeded",
        None,
    )
}

/// Serializes model data into a bounded JSON tree, optionally recording trusted HTML.
///
/// A model's own serialization code and destruction must be stack-safe. Use a
/// borrowed model when its destruction requires special handling by the caller.
pub fn serialize_model(
    model: &(impl Serialize + ?Sized),
    track_html: bool,
) -> crate::error::Result<Tree> {
    model
        .serialize(TreeSerializer {
            remaining: MAX_DEPTH,
            track_html,
        })
        .map_err(|error| error.0)
}

/// Serializes a plain override with one level reserved for the containing view object.
pub fn serialize_override(value: &(impl Serialize + ?Sized)) -> crate::error::Result<Value> {
    value
        .serialize(TreeSerializer {
            remaining: MAX_DEPTH - 1,
            track_html: false,
        })
        .map(|tree| tree.value)
        .map_err(|error| error.0)
}

#[derive(Debug)]
struct SerializeError(Error);

impl fmt::Display for SerializeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for SerializeError {}

impl ser::Error for SerializeError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(fault(message.to_string()))
    }
}

impl From<serde_json::Error> for SerializeError {
    fn from(error: serde_json::Error) -> Self {
        Self(fault(error.to_string()))
    }
}

/// Trusted HTML strings indexed by escaped JSON pointer.
pub type Provenance = Vec<(String, String)>;

/// Escapes a single segment of a JSON pointer.
pub fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

type Result<T> = std::result::Result<T, SerializeError>;

/// JSON data and the trusted HTML produced by the same serialization.
pub struct Tree {
    /// JSON data passed to the view.
    pub value: Value,
    /// Trusted HTML paths and their exact serialized values.
    pub provenance: Provenance,
}

impl Tree {
    fn plain(value: Value) -> Self {
        Self {
            value,
            provenance: Vec::new(),
        }
    }

    fn child(self, segment: &str, provenance: &mut Provenance) -> Value {
        if !self.provenance.is_empty() {
            let segment = pointer_segment(segment);
            provenance.extend(
                self.provenance
                    .into_iter()
                    .map(|(path, html)| (format!("/{segment}{path}"), html)),
            );
        }
        self.value
    }

    fn variant(self, variant: &str) -> Self {
        let mut provenance = Vec::new();
        let value = self.child(variant, &mut provenance);
        Self {
            value: Value::Object(Map::from_iter([(variant.to_owned(), value)])),
            provenance,
        }
    }
}

#[derive(Clone, Copy)]
struct TreeSerializer {
    remaining: usize,
    track_html: bool,
}

impl TreeSerializer {
    fn descend(self, levels: usize) -> Result<Self> {
        let remaining = self
            .remaining
            .checked_sub(levels)
            .ok_or_else(|| SerializeError(depth_error()))?;
        Ok(Self { remaining, ..self })
    }

    fn sequence(self, len: Option<usize>, variant: Option<&'static str>) -> Result<Sequence> {
        Ok(Sequence {
            child: self.descend(1 + usize::from(variant.is_some()))?,
            items: Vec::with_capacity(len.unwrap_or(0)),
            provenance: Vec::new(),
            variant,
        })
    }

    fn object(self, variant: Option<&'static str>) -> Result<Object> {
        Ok(Object {
            child: self.descend(1 + usize::from(variant.is_some()))?,
            values: Map::new(),
            provenance: BTreeMap::new(),
            pending_key: None,
            variant,
        })
    }
}

fn depth_within(value: &Value, remaining: usize) -> bool {
    match value {
        Value::Array(values) => {
            remaining > 0
                && values
                    .iter()
                    .all(|value| depth_within(value, remaining - 1))
        }
        Value::Object(fields) => {
            remaining > 0
                && fields
                    .values()
                    .all(|value| depth_within(value, remaining - 1))
        }
        _ => true,
    }
}

macro_rules! serialize_scalars {
    ($($method:ident($ty:ty)),* $(,)?) => {$(
        fn $method(self, value: $ty) -> Result<Tree> {
            Ok(Tree::plain(serde_json::value::Serializer.$method(value)?))
        }
    )*};
}

impl Serializer for TreeSerializer {
    type Ok = Tree;
    type Error = SerializeError;
    type SerializeSeq = Sequence;
    type SerializeTuple = Sequence;
    type SerializeTupleStruct = Sequence;
    type SerializeTupleVariant = Sequence;
    type SerializeMap = Object;
    type SerializeStruct = Struct;
    type SerializeStructVariant = Object;

    serialize_scalars! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_i128(i128), serialize_u8(u8), serialize_u16(u16),
        serialize_u32(u32), serialize_u64(u64), serialize_u128(u128), serialize_f32(f32),
        serialize_f64(f64), serialize_char(char), serialize_str(&str),
    }

    fn serialize_bytes(self, bytes: &[u8]) -> Result<Tree> {
        self.descend(1)?;
        Ok(Tree::plain(
            serde_json::value::Serializer.serialize_bytes(bytes)?,
        ))
    }

    fn serialize_none(self) -> Result<Tree> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Tree> {
        value.serialize(self.descend(1)?)
    }

    fn serialize_unit(self) -> Result<Tree> {
        Ok(Tree::plain(Value::Null))
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<Tree> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<Tree> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Tree> {
        let mut tree = value.serialize(self.descend(1)?)?;
        if self.track_html && name == crate::Html::SERDE_NAME {
            let html = tree
                .value
                .as_str()
                .ok_or_else(|| SerializeError::custom("trusted HTML must serialize to a string"))?;
            tree.provenance.push((String::new(), html.to_owned()));
        }
        Ok(tree)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Tree> {
        Ok(value.serialize(self.descend(1)?)?.variant(variant))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Sequence> {
        self.sequence(len, None)
    }

    fn serialize_tuple(self, len: usize) -> Result<Sequence> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Sequence> {
        self.serialize_tuple(len)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Sequence> {
        self.sequence(Some(len), Some(variant))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Object> {
        self.object(None)
    }

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Struct> {
        // serde_json represents raw fragments and arbitrary-precision numbers through named structs.
        if matches!(
            name,
            "$serde_json::private::RawValue" | "$serde_json::private::Number"
        ) {
            return Ok(Struct::Json {
                json: serde_json::value::Serializer.serialize_struct(name, len)?,
                context: self,
                written: false,
            });
        }
        self.object(None).map(Struct::Object)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Object> {
        self.object(Some(variant))
    }
}

struct Sequence {
    child: TreeSerializer,
    items: Vec<Value>,
    provenance: Provenance,
    variant: Option<&'static str>,
}

impl SerializeSeq for Sequence {
    type Ok = Tree;
    type Error = SerializeError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let tree = value.serialize(self.child)?;
        let value = if tree.provenance.is_empty() {
            tree.value
        } else {
            tree.child(&self.items.len().to_string(), &mut self.provenance)
        };
        self.items.push(value);
        Ok(())
    }

    fn end(self) -> Result<Tree> {
        let tree = Tree {
            value: Value::Array(self.items),
            provenance: self.provenance,
        };
        Ok(match self.variant {
            Some(variant) => tree.variant(variant),
            None => tree,
        })
    }
}

macro_rules! serialize_tuple {
    ($trait:ident, $method:ident) => {
        impl $trait for Sequence {
            type Ok = Tree;
            type Error = SerializeError;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                SerializeSeq::serialize_element(self, value)
            }

            fn end(self) -> Result<Tree> {
                SerializeSeq::end(self)
            }
        }
    };
}

serialize_tuple!(SerializeTuple, serialize_element);
serialize_tuple!(SerializeTupleStruct, serialize_field);
serialize_tuple!(SerializeTupleVariant, serialize_field);

struct Object {
    child: TreeSerializer,
    values: Map<String, Value>,
    provenance: BTreeMap<String, Provenance>,
    pending_key: Option<String>,
    variant: Option<&'static str>,
}

impl Object {
    fn insert<T: Serialize + ?Sized>(&mut self, key: String, value: &T) -> Result<()> {
        let mut provenance = Vec::new();
        let value = value.serialize(self.child)?.child(&key, &mut provenance);
        if provenance.is_empty() {
            self.provenance.remove(&key);
        } else {
            self.provenance.insert(key.clone(), provenance);
        }
        self.values.insert(key, value);
        Ok(())
    }

    fn finish(self) -> Tree {
        let tree = Tree {
            value: Value::Object(self.values),
            provenance: self.provenance.into_values().flatten().collect(),
        };
        match self.variant {
            Some(variant) => tree.variant(variant),
            None => tree,
        }
    }
}

impl SerializeMap for Object {
    type Ok = Tree;
    type Error = SerializeError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        // Let serde_json apply its own map key rules.
        let mut map = serde_json::value::Serializer.serialize_map(Some(1))?;
        map.serialize_key(key)?;
        map.serialize_value(&())?;
        let Value::Object(map) = SerializeMap::end(map)? else {
            return Err(SerializeError::custom("expected a JSON object for map key"));
        };
        self.pending_key = map.into_iter().next().map(|(key, _)| key);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| SerializeError::custom("map value has no key"))?;
        self.insert(key, value)
    }

    fn end(self) -> Result<Tree> {
        Ok(self.finish())
    }
}

enum Struct {
    Object(Object),
    Json {
        json: <serde_json::value::Serializer as Serializer>::SerializeStruct,
        context: TreeSerializer,
        written: bool,
    },
}

impl SerializeStruct for Struct {
    type Ok = Tree;
    type Error = SerializeError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        match self {
            Self::Object(object) => object.insert(key.to_owned(), value),
            Self::Json {
                json,
                context,
                written,
            } => {
                let field = value.serialize(context.descend(1)?)?;
                json.serialize_field(key, &field.value)?;
                *written = true;
                Ok(())
            }
        }
    }

    fn end(self) -> Result<Tree> {
        match self {
            Self::Object(object) => Ok(object.finish()),
            Self::Json {
                json,
                context,
                written,
            } => {
                if !written {
                    return Err(SerializeError::custom("missing JSON payload"));
                }
                // serde_json parses RawValue with its own recursion limit. Account
                // for this already parsed fragment's depth within the surrounding tree.
                let value = SerializeStruct::end(json)?;
                if !depth_within(&value, context.remaining) {
                    return Err(SerializeError(depth_error()));
                }
                Ok(Tree::plain(value))
            }
        }
    }
}

impl SerializeStructVariant for Object {
    type Ok = Tree;
    type Error = SerializeError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.insert(key.to_owned(), value)
    }

    fn end(self) -> Result<Tree> {
        Ok(self.finish())
    }
}
