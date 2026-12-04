use std::collections::BTreeMap;

use serde::Serialize;
use serde::ser::{
    self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde_json::{Error, Map, Value};

pub(super) type Provenance = Vec<(String, String)>;

pub(super) fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

type Result<T> = std::result::Result<T, Error>;

pub(super) struct Tree {
    pub(super) value: Value,
    pub(super) provenance: Provenance,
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

pub(super) struct TreeSerializer;

macro_rules! serialize_scalars {
    ($($method:ident($ty:ty)),* $(,)?) => {$(
        fn $method(self, value: $ty) -> Result<Tree> {
            serde_json::value::Serializer.$method(value).map(Tree::plain)
        }
    )*};
}

impl Serializer for TreeSerializer {
    type Ok = Tree;
    type Error = Error;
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
        serialize_f64(f64), serialize_char(char), serialize_str(&str), serialize_bytes(&[u8]),
    }

    fn serialize_none(self) -> Result<Tree> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Tree> {
        value.serialize(self)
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
        let mut tree = value.serialize(self)?;
        if name == oxblade::Html::SERDE_NAME {
            let html = tree
                .value
                .as_str()
                .ok_or_else(|| ser::Error::custom("trusted HTML must serialize to a string"))?;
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
        Ok(value.serialize(self)?.variant(variant))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Sequence> {
        Ok(Sequence {
            items: Vec::with_capacity(len.unwrap_or(0)),
            provenance: Vec::new(),
            variant: None,
        })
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
        Ok(Sequence {
            variant: Some(variant),
            ..self.serialize_tuple(len)?
        })
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Object> {
        Ok(Object::default())
    }

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Struct> {
        // serde_json represents raw fragments and arbitrary-precision numbers through named structs.
        if matches!(
            name,
            "$serde_json::private::RawValue" | "$serde_json::private::Number"
        ) {
            return serde_json::value::Serializer
                .serialize_struct(name, len)
                .map(Struct::Json);
        }
        Ok(Struct::Object(Object::default()))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Object> {
        Ok(Object {
            variant: Some(variant),
            ..Object::default()
        })
    }
}

pub(super) struct Sequence {
    items: Vec<Value>,
    provenance: Provenance,
    variant: Option<&'static str>,
}

impl SerializeSeq for Sequence {
    type Ok = Tree;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.items.push(
            value
                .serialize(TreeSerializer)?
                .child(&self.items.len().to_string(), &mut self.provenance),
        );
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
            type Error = Error;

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

#[derive(Default)]
pub(super) struct Object {
    values: Map<String, Value>,
    provenance: BTreeMap<String, Provenance>,
    pending_key: Option<String>,
    variant: Option<&'static str>,
}

impl Object {
    fn insert<T: Serialize + ?Sized>(&mut self, key: String, value: &T) -> Result<()> {
        let mut provenance = Vec::new();
        let value = value
            .serialize(TreeSerializer)?
            .child(&key, &mut provenance);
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
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        // Let serde_json apply its own map key rules.
        let mut map = serde_json::value::Serializer.serialize_map(Some(1))?;
        map.serialize_key(key)?;
        map.serialize_value(&())?;
        let Value::Object(map) = SerializeMap::end(map)? else {
            return Err(ser::Error::custom("expected a JSON object for map key"));
        };
        self.pending_key = map.into_iter().next().map(|(key, _)| key);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| ser::Error::custom("map value has no key"))?;
        self.insert(key, value)
    }

    fn end(self) -> Result<Tree> {
        Ok(self.finish())
    }
}

pub(super) enum Struct {
    Object(Object),
    Json(<serde_json::value::Serializer as Serializer>::SerializeStruct),
}

impl SerializeStruct for Struct {
    type Ok = Tree;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        match self {
            Self::Object(object) => object.insert(key.to_owned(), value),
            Self::Json(json) => json.serialize_field(key, value),
        }
    }

    fn end(self) -> Result<Tree> {
        match self {
            Self::Object(object) => Ok(object.finish()),
            Self::Json(json) => SerializeStruct::end(json).map(Tree::plain),
        }
    }
}

impl SerializeStructVariant for Object {
    type Ok = Tree;
    type Error = Error;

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
