//! Zero-copy native Rust data access for oxblade templates.
//!
//! Implement or derive [`TemplateData`] on your Rust view models and structs to render
//! directly from borrowed references (`&T`) without materializing an intermediate
//! `serde_json::Value` tree.

use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    fmt,
    rc::Rc,
    sync::Arc,
};

use indexmap::IndexMap;

use crate::{
    encode::{EncodeError, JsonKind, OwnedArrayKey},
    error::{Error, ErrorKind, Result},
    library::CallLimits,
    shape::{Html, Text},
    value::{Arg, NativeJsonEntries, Object, Value, ValueMap, expansion_error},
};

pub use oxblade_macros::TemplateData;

/// A Rust value that oxblade can read directly without `serde_json` materialization.
///
/// Derive this trait on structs with `#[derive(TemplateData)]`, then pass `&model` to
/// [`crate::engine::Environment::render_data`] or wrap any value with [`Value::borrowed`].
pub trait TemplateData {
    /// Borrows this value as a render-local [`Value`] without allocating copies of
    /// strings, numbers, slices, or nested structs.
    fn to_template_value(&self) -> Value<'_>;

    /// Populates top-level view bindings when this value is a named-field struct or map.
    ///
    /// Returns `false` for non-object values (scalars, lists, tuples).
    #[doc(hidden)]
    fn write_root_fields<'a>(&'a self, _out: &mut ValueMap<'a>) -> bool {
        false
    }

    /// Reads a single named field directly without allocating an intermediate object wrapper.
    #[doc(hidden)]
    fn template_field(&self, _name: &str) -> Option<Value<'_>> {
        None
    }

    /// Returns the number of elements or visible fields when known in O(1).
    #[doc(hidden)]
    fn template_len(&self) -> Option<usize> {
        None
    }
}

#[inline]
fn u64_to_value<'a>(value: u64) -> Value<'a> {
    i64::try_from(value).map_or_else(|_| Value::Float(value as f64), Value::Int)
}

impl TemplateData for () {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Null
    }
}

impl TemplateData for bool {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Bool(*self)
    }
}

macro_rules! impl_signed_int {
    ($($ty:ty),* $(,)?) => {
        $(
            impl TemplateData for $ty {
                #[inline]
                fn to_template_value(&self) -> Value<'_> {
                    Value::Int(*self as i64)
                }
            }
        )*
    };
}

impl_signed_int!(i8, i16, i32, i64, isize);

macro_rules! impl_small_uint {
    ($($ty:ty),* $(,)?) => {
        $(
            impl TemplateData for $ty {
                #[inline]
                fn to_template_value(&self) -> Value<'_> {
                    Value::Int(i64::from(*self))
                }
            }
        )*
    };
}

impl_small_uint!(u8, u16, u32);

impl TemplateData for u64 {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        u64_to_value(*self)
    }
}

impl TemplateData for usize {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        u64_to_value(*self as u64)
    }
}

impl TemplateData for f32 {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Float(f64::from(*self))
    }
}

impl TemplateData for f64 {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Float(*self)
    }
}

impl TemplateData for char {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Str(Cow::Owned(self.to_string()))
    }
}

impl TemplateData for str {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Str(Cow::Borrowed(self))
    }
}

impl TemplateData for String {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Str(Cow::Borrowed(self.as_str()))
    }
}

impl TemplateData for Cow<'_, str> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Str(Cow::Borrowed(self.as_ref()))
    }
}

impl TemplateData for Html {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Html(Cow::Borrowed(self.as_str()))
    }
}

impl TemplateData for Text {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        match self {
            Self::String(value) => Value::Str(Cow::Borrowed(value.as_str())),
            Self::Int(value) => Value::Int(*value),
            Self::Unsigned(value) => u64_to_value(*value),
            Self::Float(value) => Value::Float(*value),
            Self::Empty => Value::Null,
        }
    }
}

impl TemplateData for serde_json::Value {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::Json(self)
    }

    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        let Some(fields) = self.as_object() else {
            return false;
        };
        out.reserve(fields.len());
        for (key, value) in fields {
            out.insert(key.clone(), Value::Json(value));
        }
        true
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        self.as_object()?.get(name).map(Value::Json)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        match self {
            Self::Array(items) => Some(items.len()),
            Self::Object(fields) => Some(fields.len()),
            _ => None,
        }
    }
}

impl<T: TemplateData + ?Sized> TemplateData for &T {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        (**self).to_template_value()
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        (**self).write_root_fields(out)
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        (**self).template_field(name)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        (**self).template_len()
    }
}

impl<T: TemplateData + ?Sized> TemplateData for &mut T {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        (**self).to_template_value()
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        (**self).write_root_fields(out)
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        (**self).template_field(name)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        (**self).template_len()
    }
}

impl<T: TemplateData + ?Sized> TemplateData for Box<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        (**self).to_template_value()
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        (**self).write_root_fields(out)
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        (**self).template_field(name)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        (**self).template_len()
    }
}

impl<T: TemplateData + ?Sized> TemplateData for Rc<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        (**self).to_template_value()
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        (**self).write_root_fields(out)
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        (**self).template_field(name)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        (**self).template_len()
    }
}

impl<T: TemplateData + ?Sized> TemplateData for Arc<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        (**self).to_template_value()
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        (**self).write_root_fields(out)
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        (**self).template_field(name)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        (**self).template_len()
    }
}

impl<T: TemplateData> TemplateData for Option<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        match self {
            Some(value) => value.to_template_value(),
            None => Value::Null,
        }
    }

    #[inline]
    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        match self {
            Some(value) => value.write_root_fields(out),
            None => false,
        }
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        self.as_ref().and_then(|value| value.template_field(name))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        self.as_ref().and_then(TemplateData::template_len)
    }
}

struct NativeSlice<'a, T: TemplateData>(&'a [T]);

impl<T: TemplateData> fmt::Debug for NativeSlice<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeSlice")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<'a, T: TemplateData> Object<'a> for NativeSlice<'a, T> {
    fn type_name(&self) -> &'static str {
        "list"
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(expansion_error());
        }
        Ok(self
            .0
            .iter()
            .enumerate()
            .map(|(index, item)| (Value::Int(index as i64), item.to_template_value()))
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Array(Box::new(std::iter::empty()))
    }

    fn native_seq_len(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn native_seq_get(&self, index: usize) -> Option<Value<'a>> {
        self.0.get(index).map(TemplateData::to_template_value)
    }

    fn native_seq_field(&self, index: usize, field: &str) -> Option<Value<'a>> {
        self.0
            .get(index)
            .and_then(|item| item.template_field(field))
    }

    fn native_seq_item_len(&self, index: usize) -> Option<usize> {
        self.0.get(index).and_then(TemplateData::template_len)
    }

    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, EncodeError>> {
        if self.0.len() > max_entries {
            return Some(Err(EncodeError::ExpansionLimit));
        }
        if self.0.len() > max_output {
            return Some(Err(EncodeError::OutputLimit));
        }
        let entries = self
            .0
            .iter()
            .enumerate()
            .map(|(index, item)| {
                (
                    OwnedArrayKey::Integer(index as i64),
                    item.to_template_value(),
                )
            })
            .collect();
        Some(Ok((false, entries)))
    }
}

impl<T: TemplateData> TemplateData for [T] {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeSlice(self))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

impl<T: TemplateData> TemplateData for Vec<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeSlice(self.as_slice()))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

impl<T: TemplateData, const N: usize> TemplateData for [T; N] {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeSlice(self.as_slice()))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(N)
    }
}

impl<T: TemplateData + Clone> TemplateData for Cow<'_, [T]> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeSlice(self.as_ref()))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

struct NativeVecDeque<'a, T: TemplateData>(&'a VecDeque<T>);

impl<T: TemplateData> fmt::Debug for NativeVecDeque<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeVecDeque")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<'a, T: TemplateData> Object<'a> for NativeVecDeque<'a, T> {
    fn type_name(&self) -> &'static str {
        "list"
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(expansion_error());
        }
        Ok(self
            .0
            .iter()
            .enumerate()
            .map(|(index, item)| (Value::Int(index as i64), item.to_template_value()))
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Array(Box::new(std::iter::empty()))
    }

    fn native_seq_len(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn native_seq_get(&self, index: usize) -> Option<Value<'a>> {
        self.0.get(index).map(TemplateData::to_template_value)
    }

    fn native_seq_field(&self, index: usize, field: &str) -> Option<Value<'a>> {
        self.0
            .get(index)
            .and_then(|item| item.template_field(field))
    }

    fn native_seq_item_len(&self, index: usize) -> Option<usize> {
        self.0.get(index).and_then(TemplateData::template_len)
    }

    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, EncodeError>> {
        if self.0.len() > max_entries {
            return Some(Err(EncodeError::ExpansionLimit));
        }
        if self.0.len() > max_output {
            return Some(Err(EncodeError::OutputLimit));
        }
        let entries = self
            .0
            .iter()
            .enumerate()
            .map(|(index, item)| {
                (
                    OwnedArrayKey::Integer(index as i64),
                    item.to_template_value(),
                )
            })
            .collect();
        Some(Ok((false, entries)))
    }
}

impl<T: TemplateData> TemplateData for VecDeque<T> {
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeVecDeque(self))
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

struct NativeBTreeMap<'a, K, V>(&'a BTreeMap<K, V>);

impl<K, V> fmt::Debug for NativeBTreeMap<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeBTreeMap")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<'a, K, V> Object<'a> for NativeBTreeMap<'a, K, V>
where
    K: Ord + std::borrow::Borrow<str> + AsRef<str>,
    V: TemplateData,
{
    fn type_name(&self) -> &'static str {
        "map"
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.0.get(name).map(TemplateData::to_template_value)
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(expansion_error());
        }
        Ok(self
            .0
            .iter()
            .map(|(key, value)| {
                (
                    Value::Str(Cow::Borrowed(key.as_ref())),
                    value.to_template_value(),
                )
            })
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Object(Box::new(std::iter::empty()))
    }

    fn native_map_len(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn native_field_names(&self) -> Option<Vec<Cow<'_, str>>> {
        Some(
            self.0
                .keys()
                .map(|key| Cow::Borrowed(key.as_ref()))
                .collect(),
        )
    }

    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, EncodeError>> {
        if self.0.len() > max_entries {
            return Some(Err(EncodeError::ExpansionLimit));
        }
        if self.0.len() > max_output {
            return Some(Err(EncodeError::OutputLimit));
        }
        let mut entries = Vec::with_capacity(self.0.len());
        for (key, value) in self.0 {
            let bytes = key.as_ref().as_bytes();
            if bytes.len() > max_output {
                return Some(Err(EncodeError::OutputLimit));
            }
            entries.push((
                OwnedArrayKey::String(bytes.to_vec()),
                value.to_template_value(),
            ));
        }
        Some(Ok((true, entries)))
    }
}

impl<K, V> TemplateData for BTreeMap<K, V>
where
    K: Ord + std::borrow::Borrow<str> + AsRef<str>,
    V: TemplateData,
{
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeBTreeMap(self))
    }

    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        out.reserve(self.len());
        for (key, value) in self {
            out.insert(key.as_ref().to_owned(), value.to_template_value());
        }
        true
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        self.get(name).map(TemplateData::to_template_value)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

struct NativeIndexMap<'a, K, V, S>(&'a IndexMap<K, V, S>);

impl<K, V, S> fmt::Debug for NativeIndexMap<'_, K, V, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeIndexMap")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<'a, K, V, S> Object<'a> for NativeIndexMap<'a, K, V, S>
where
    K: Eq + std::hash::Hash + std::borrow::Borrow<str> + AsRef<str>,
    V: TemplateData,
    S: std::hash::BuildHasher,
{
    fn type_name(&self) -> &'static str {
        "map"
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        self.0.get(name).map(TemplateData::to_template_value)
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        if self.0.len() > limit {
            return Err(expansion_error());
        }
        Ok(self
            .0
            .iter()
            .map(|(key, value)| {
                (
                    Value::Str(Cow::Borrowed(key.as_ref())),
                    value.to_template_value(),
                )
            })
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Object(Box::new(std::iter::empty()))
    }

    fn native_map_len(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn native_field_names(&self) -> Option<Vec<Cow<'_, str>>> {
        Some(
            self.0
                .keys()
                .map(|key| Cow::Borrowed(key.as_ref()))
                .collect(),
        )
    }

    fn native_json_entries(
        &self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<NativeJsonEntries<'a>, EncodeError>> {
        if self.0.len() > max_entries {
            return Some(Err(EncodeError::ExpansionLimit));
        }
        if self.0.len() > max_output {
            return Some(Err(EncodeError::OutputLimit));
        }
        let mut entries = Vec::with_capacity(self.0.len());
        for (key, value) in self.0 {
            let bytes = key.as_ref().as_bytes();
            if bytes.len() > max_output {
                return Some(Err(EncodeError::OutputLimit));
            }
            entries.push((
                OwnedArrayKey::String(bytes.to_vec()),
                value.to_template_value(),
            ));
        }
        Some(Ok((true, entries)))
    }
}

impl<K, V, S> TemplateData for IndexMap<K, V, S>
where
    K: Eq + std::hash::Hash + std::borrow::Borrow<str> + AsRef<str>,
    V: TemplateData,
    S: std::hash::BuildHasher,
{
    #[inline]
    fn to_template_value(&self) -> Value<'_> {
        Value::object(NativeIndexMap(self))
    }

    fn write_root_fields<'a>(&'a self, out: &mut ValueMap<'a>) -> bool {
        out.reserve(self.len());
        for (key, value) in self {
            out.insert(key.as_ref().to_owned(), value.to_template_value());
        }
        true
    }

    #[inline]
    fn template_field(&self, name: &str) -> Option<Value<'_>> {
        self.get(name).map(TemplateData::to_template_value)
    }

    #[inline]
    fn template_len(&self) -> Option<usize> {
        Some(self.len())
    }
}

macro_rules! impl_tuple {
    ($len:literal => $(($idx:tt, $name:ident)),+) => {
        impl<$($name: TemplateData),+> TemplateData for ($($name,)+) {
            fn to_template_value(&self) -> Value<'_> {
                Value::List(vec![$(self.$idx.to_template_value()),+])
            }

            #[inline]
            fn template_len(&self) -> Option<usize> {
                Some($len)
            }
        }
    };
}

impl_tuple!(1 => (0, A));
impl_tuple!(2 => (0, A), (1, B));
impl_tuple!(3 => (0, A), (1, B), (2, C));
impl_tuple!(4 => (0, A), (1, B), (2, C), (3, D));
impl_tuple!(5 => (0, A), (1, B), (2, C), (3, D), (4, E));
impl_tuple!(6 => (0, A), (1, B), (2, C), (3, D), (4, E), (5, F));

/// Builds a top-level [`ValueMap`] from a [`TemplateData`] struct or map without
/// serializing nested fields.
pub fn to_value_map<T: TemplateData + ?Sized>(data: &T) -> Result<ValueMap<'_>> {
    let mut map = ValueMap::new();
    if !data.write_root_fields(&mut map) {
        return Err(Error::new(
            ErrorKind::Render,
            "view data must be a struct or map",
            None,
        ));
    }
    Ok(map)
}

#[doc(hidden)]
pub mod __private {
    use super::*;
    use crate::render::components::{MethodInvoke, invoke_receiver_with_limits};

    /// Structural reflection implemented by `#[derive(TemplateData)]` on named structs.
    pub trait NativeStruct: TemplateData {
        /// Number of currently visible fields on this struct instance.
        fn native_len(&self) -> usize;

        /// Currently visible field names in declaration order.
        fn native_field_names(&self) -> Vec<Cow<'_, str>>;

        /// Materializes visible `(name, value)` entries up to `limit`.
        fn native_entries<'a>(&'a self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>>;

        /// Dispatches `#[oxblade::methods]` directly on `&self` when implemented.
        fn native_method<'a>(
            &self,
            _name: &str,
            _args: Vec<Arg<'a, '_>>,
            _limits: CallLimits<'_>,
        ) -> Option<Result<Value<'a>>> {
            None
        }
    }

    struct NativeStructObject<'a, T: NativeStruct + ?Sized>(&'a T);

    impl<T: NativeStruct + ?Sized> fmt::Debug for NativeStructObject<'_, T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("NativeStruct")
                .field("type", &std::any::type_name::<T>())
                .finish()
        }
    }

    impl<'a, T: NativeStruct + ?Sized> Object<'a> for NativeStructObject<'a, T> {
        fn type_name(&self) -> &'static str {
            std::any::type_name::<T>()
        }

        fn field(&self, name: &str) -> Option<Value<'a>> {
            self.0.template_field(name)
        }

        fn method_with_limits(
            &self,
            name: &str,
            args: Vec<Arg<'a, '_>>,
            limits: CallLimits<'_>,
        ) -> Option<Result<Value<'a>>> {
            self.0.native_method(name, args, limits)
        }

        fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
            self.0.native_entries(limit)
        }

        fn json_kind(&self) -> JsonKind<'_> {
            JsonKind::Object(Box::new(std::iter::empty()))
        }

        fn native_map_len(&self) -> Option<usize> {
            Some(self.0.native_len())
        }

        fn native_field_names(&self) -> Option<Vec<Cow<'_, str>>> {
            Some(self.0.native_field_names())
        }

        fn native_json_entries(
            &self,
            max_entries: usize,
            max_output: usize,
        ) -> Option<std::result::Result<NativeJsonEntries<'a>, EncodeError>> {
            let entries = match self.0.native_entries(max_entries) {
                Ok(entries) => entries,
                Err(_) => return Some(Err(EncodeError::ExpansionLimit)),
            };
            if entries.len() > max_output {
                return Some(Err(EncodeError::OutputLimit));
            }
            let mut out = Vec::with_capacity(entries.len());
            for (key, value) in entries {
                let bytes = match key {
                    Value::Str(text) => text.as_bytes().to_vec(),
                    Value::Int(n) => n.to_string().into_bytes(),
                    _ => return Some(Err(EncodeError::Serialize)),
                };
                if bytes.len() > max_output {
                    return Some(Err(EncodeError::OutputLimit));
                }
                out.push((OwnedArrayKey::String(bytes), value));
            }
            Some(Ok((true, out)))
        }
    }

    /// Wraps a borrowed `NativeStruct` as a render-local `Value`.
    #[inline]
    pub fn struct_value<'a, T: NativeStruct + ?Sized>(value: &'a T) -> Value<'a> {
        Value::object(NativeStructObject(value))
    }

    /// Re-export for `#[derive(TemplateData)]`.
    #[inline]
    pub fn expansion_error() -> Error {
        crate::value::expansion_error()
    }

    /// Collects entries from a flattened field value (`#[serde(flatten)]`).
    pub fn push_flattened_entries<'a, T: TemplateData + ?Sized>(
        field: &'a T,
        out: &mut Vec<(Value<'a>, Value<'a>)>,
        limit: usize,
    ) -> Result<()> {
        let mut root = ValueMap::new();
        if field.write_root_fields(&mut root) {
            if out.len().saturating_add(root.len()) > limit {
                return Err(crate::value::expansion_error());
            }
            for (key, value) in root {
                out.push((Value::Str(Cow::Owned(key)), value));
            }
            return Ok(());
        }
        let value = field.to_template_value();
        if value.is_null() {
            return Ok(());
        }
        let remaining = limit.saturating_sub(out.len());
        let entries = value.entries(remaining)?;
        if out.len().saturating_add(entries.len()) > limit {
            return Err(crate::value::expansion_error());
        }
        out.extend(entries);
        Ok(())
    }

    /// Collects field names from a flattened field value (`#[serde(flatten)]`).
    pub fn push_flattened_field_names<'a, T: TemplateData + ?Sized>(
        field: &'a T,
        out: &mut Vec<Cow<'a, str>>,
    ) {
        let mut root = ValueMap::new();
        if field.write_root_fields(&mut root) {
            out.extend(root.into_keys().map(Cow::Owned));
        }
    }

    /// Counts visible fields on a flattened field value (`#[serde(flatten)]`).
    pub fn flattened_len<T: TemplateData + ?Sized>(field: &T) -> usize {
        field.template_len().unwrap_or_else(|| {
            let mut root = ValueMap::new();
            if field.write_root_fields(&mut root) {
                root.len()
            } else {
                0
            }
        })
    }

    /// Autoref probe enabling `NativeStruct` to dispatch `#[oxblade::methods]` when implemented.
    pub struct MethodProbe<'t, T: ?Sized>(pub &'t T);

    /// Specialized method dispatch when `T: MethodInvoke`.
    pub trait InvokeNativeMethod {
        /// Invokes `name` on the receiver if `T` implements `MethodInvoke` and exposes `name`.
        fn invoke_native<'a>(
            &self,
            name: &str,
            args: Vec<Arg<'a, '_>>,
            limits: CallLimits<'_>,
        ) -> Option<Result<Value<'a>>>;
    }

    impl<T: MethodInvoke + ?Sized> InvokeNativeMethod for &MethodProbe<'_, T> {
        fn invoke_native<'a>(
            &self,
            name: &str,
            args: Vec<Arg<'a, '_>>,
            limits: CallLimits<'_>,
        ) -> Option<Result<Value<'a>>> {
            invoke_receiver_with_limits(self.0, name, args, limits)
        }
    }

    /// Fallback when `T` does not implement `MethodInvoke`.
    pub trait InvokeNativeMethodFallback {
        /// Returns `None` for types without `#[oxblade::methods]`.
        fn invoke_native<'a>(
            &self,
            _name: &str,
            _args: Vec<Arg<'a, '_>>,
            _limits: CallLimits<'_>,
        ) -> Option<Result<Value<'a>>> {
            None
        }
    }

    impl<T: ?Sized> InvokeNativeMethodFallback for MethodProbe<'_, T> {}
}
