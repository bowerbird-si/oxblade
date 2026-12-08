//! Checked operators, indexing, sections, blankness, escaping, and helper traits for AOT templates.

use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::Arc,
};

use indexmap::IndexMap;
use serde::Serialize;

use super::rt::{
    AotAttrValue, AotBudget, AotEmpty, AotIsset, AotPlainText, AotRaw, AotRender, AotSlot,
    is_php_space,
};
use crate::{
    attributes::AttributeValue,
    error::{Error, ErrorKind, Result},
    shape::{Html, Text},
};

fn render_err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Render, message.into(), None)
}

/// Represents a Blade `None` literal without locking into a single `Option<T>` element type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AotNull;

impl Serialize for AotNull {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_none()
    }
}

impl AotRender for AotNull {
    #[inline]
    fn aot_render(&self, _out: &mut String, _budget: &mut AotBudget, _legacy: bool) -> Result<()> {
        Ok(())
    }
}

impl AotRaw for AotNull {
    #[inline]
    fn aot_raw(&self, _out: &mut String, _budget: &mut AotBudget) -> Result<()> {
        Ok(())
    }
}

impl AotIsset for AotNull {
    #[inline]
    fn aot_is_set(&self) -> bool {
        false
    }
}

impl AotEmpty for AotNull {
    #[inline]
    fn aot_is_empty(&self) -> bool {
        true
    }
}

impl AotAttrValue for AotNull {
    #[inline]
    fn to_attr_value(&self) -> AttributeValue {
        AttributeValue::Null
    }
}

impl AotPlainText for AotNull {
    #[inline]
    fn aot_plain_text(&self, _out: &mut String, _budget: &mut AotBudget) -> Result<()> {
        Ok(())
    }
}

/// `blank(x)` / `empty(x)` / `!filled(x)` semantics matching runtime Blade `blank()`.
///
/// `None`, strings containing only PHP whitespace, and empty containers are blank; `0`, `0.0`,
/// `false`, and `"0"` are **not** blank (unlike `@empty(...)` / [`AotEmpty`]).
pub trait AotBlank {
    /// Returns whether `self` is blank under Blade's `blank()` helper.
    fn aot_is_blank(&self) -> bool;
}

impl AotBlank for AotNull {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        true
    }
}

macro_rules! impl_aot_blank_false {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl AotBlank for $ty {
                #[inline]
                fn aot_is_blank(&self) -> bool {
                    false
                }
            }
        )+
    };
}

impl_aot_blank_false!(
    bool, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64
);

impl AotBlank for str {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.trim_matches(is_php_space).is_empty()
    }
}

impl AotBlank for String {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.trim_matches(is_php_space).is_empty()
    }
}

impl AotBlank for Cow<'_, str> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.trim_matches(is_php_space).is_empty()
    }
}

impl AotBlank for Html {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.as_str().trim_matches(is_php_space).is_empty()
    }
}

impl AotBlank for Text {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        match self {
            Text::String(s) => s.trim_matches(is_php_space).is_empty(),
            Text::Int(_) | Text::Unsigned(_) | Text::Float(_) => false,
            Text::Empty => true,
        }
    }
}

impl AotBlank for AotSlot {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.as_str().trim_matches(is_php_space).is_empty()
    }
}

impl<T> AotBlank for [T] {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.is_empty()
    }
}

impl<T> AotBlank for Vec<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.is_empty()
    }
}

impl<T> AotBlank for VecDeque<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.is_empty()
    }
}

impl<T, const N: usize> AotBlank for [T; N] {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        N == 0
    }
}

impl<K, V> AotBlank for BTreeMap<K, V> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.is_empty()
    }
}

impl<K, V> AotBlank for IndexMap<K, V> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        self.is_empty()
    }
}

impl<T: AotBlank> AotBlank for Option<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        match self {
            None => true,
            Some(inner) => inner.aot_is_blank(),
        }
    }
}

impl<T: AotBlank + ?Sized> AotBlank for &T {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        (**self).aot_is_blank()
    }
}

impl<T: AotBlank + ?Sized> AotBlank for &mut T {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        (**self).aot_is_blank()
    }
}

impl<T: AotBlank + ?Sized> AotBlank for Box<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        (**self).aot_is_blank()
    }
}

impl<T: AotBlank + ?Sized> AotBlank for Rc<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        (**self).aot_is_blank()
    }
}

impl<T: AotBlank + ?Sized> AotBlank for Arc<T> {
    #[inline]
    fn aot_is_blank(&self) -> bool {
        (**self).aot_is_blank()
    }
}

/// Closing mode for a Blade `@section` block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AotSectionEnd {
    /// `@endsection` / `@stop` (child wins; fills `@parent` placeholders in child).
    Stop,
    /// `@append` (appends onto existing section).
    Append,
    /// `@overwrite` (replaces existing section).
    Overwrite,
    /// `@show` (defines like `Stop` and immediately outputs the section).
    Show,
}

#[derive(Clone, Debug, Default)]
struct SectionBuf {
    text: String,
    parents: Vec<usize>,
}

/// Render-local section buffer store (instantiated only when a template uses `@section`/`@yield`/
/// `@hasSection`/`@sectionMissing`).
///
/// Mirrors runtime `render/sections.rs`, preserving `@push`/`@prepend` ordering inside child
/// sections, conditional `@section`, `@hasSection` trimmed-content checks, and multi-level
/// `@parent` inheritance.
#[derive(Default, Debug)]
pub struct AotSections {
    entries: Vec<(String, SectionBuf)>,
}

impl AotSections {
    /// Creates an empty section store.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    fn find_mut(&mut self, name: &str) -> Option<&mut SectionBuf> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    fn find(&self, name: &str) -> Option<&SectionBuf> {
        self.entries.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Defines, appends, or overwrites a section, splicing `@parent` placeholders across layers.
    pub fn define(
        &mut self,
        name: &str,
        text: String,
        parents: Vec<usize>,
        end: AotSectionEnd,
        budget: &mut AotBudget,
    ) -> Result<()> {
        let Some(existing) = self.find_mut(name) else {
            budget.charge_expansion(1)?;
            budget.charge_output(name.len())?;
            self.entries
                .push((name.to_owned(), SectionBuf { text, parents }));
            return Ok(());
        };
        match end {
            AotSectionEnd::Append => {
                budget.charge_output(text.len())?;
                let offset = existing.text.len();
                for pos in parents {
                    existing.parents.push(offset.saturating_add(pos));
                }
                existing.text.push_str(&text);
            }
            AotSectionEnd::Overwrite => {
                *existing = SectionBuf { text, parents };
            }
            AotSectionEnd::Stop | AotSectionEnd::Show => {
                if existing.parents.is_empty() {
                    return Ok(());
                }
                let mut merged_text = String::with_capacity(
                    existing
                        .text
                        .len()
                        .saturating_add(text.len().saturating_mul(existing.parents.len()))
                        .min(
                            budget
                                .remaining_output()
                                .saturating_add(existing.text.len()),
                        ),
                );
                let mut merged_parents = Vec::new();
                let mut start = 0usize;
                for &pos in &existing.parents {
                    let prefix = &existing.text[start..pos];
                    budget.charge_output(prefix.len())?;
                    merged_text.push_str(prefix);
                    budget.charge_output(text.len())?;
                    let base = merged_text.len();
                    for &p in &parents {
                        merged_parents.push(base.saturating_add(p));
                    }
                    merged_text.push_str(&text);
                    start = pos;
                }
                let tail = &existing.text[start..];
                budget.charge_output(tail.len())?;
                merged_text.push_str(tail);
                existing.text = merged_text;
                existing.parents = merged_parents;
            }
        }
        Ok(())
    }

    /// Returns whether the named section exists and its trimmed content is non-empty and not `"0"`.
    #[inline]
    pub fn has_content(&self, name: &str) -> bool {
        self.find(name)
            .is_some_and(|s| !matches!(s.text.trim_matches(is_php_space), "" | "0"))
    }

    /// Writes the named section into `out`, returning `true` if the section was defined.
    #[inline]
    pub fn write(&self, name: &str, out: &mut String, budget: &mut AotBudget) -> Result<bool> {
        let Some(section) = self.find(name) else {
            return Ok(false);
        };
        budget.write_str(out, &section.text)?;
        Ok(true)
    }
}

/// Key/value pair iteration helper for `@foreach((k, v) in coll)` and `@each`.
pub trait AotIterPairs<'a> {
    /// Key type yielded by the iterator.
    type Key;
    /// Value type yielded by the iterator.
    type Val;
    /// Concrete iterator type yielding `(Key, Val)`.
    type Iter: Iterator<Item = (Self::Key, Self::Val)>;

    /// Starts pair iteration and returns an optional exact item count.
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>);
}

/// Enumerating iterator yielding `(i64, &'a T)` for sequence slices.
pub struct AotEnumerate<'a, T> {
    iter: std::slice::Iter<'a, T>,
    idx: i64,
}

impl<'a, T> Iterator for AotEnumerate<'a, T> {
    type Item = (i64, &'a T);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.iter.next()?;
        let cur = self.idx;
        self.idx = self.idx.saturating_add(1);
        Some((cur, item))
    }
}

impl<'a, T> AotIterPairs<'a> for &'a [T] {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (
            AotEnumerate {
                iter: self.iter(),
                idx: 0,
            },
            Some(self.len()),
        )
    }
}

impl<'a, T, const N: usize> AotIterPairs<'a> for &'a [T; N] {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        self.as_slice().aot_iter_pairs()
    }
}

impl<'a, T> AotIterPairs<'a> for &'a Vec<T> {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        self.as_slice().aot_iter_pairs()
    }
}

impl<'a, T> AotIterPairs<'a> for &&'a [T] {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (*self).aot_iter_pairs()
    }
}

impl<'a, T, const N: usize> AotIterPairs<'a> for &&'a [T; N] {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        self.as_slice().aot_iter_pairs()
    }
}

impl<'a, T> AotIterPairs<'a> for &&'a Vec<T> {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        self.as_slice().aot_iter_pairs()
    }
}

impl<'a, T> AotIterPairs<'a> for &&&'a [T] {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (**self).aot_iter_pairs()
    }
}

impl<'a, T> AotIterPairs<'a> for &&&'a Vec<T> {
    type Key = i64;
    type Val = &'a T;
    type Iter = AotEnumerate<'a, T>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        self.as_slice().aot_iter_pairs()
    }
}

impl<'a, K, V> AotIterPairs<'a> for &'a BTreeMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = std::collections::btree_map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

impl<'a, K, V> AotIterPairs<'a> for &&'a BTreeMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = std::collections::btree_map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

impl<'a, K, V> AotIterPairs<'a> for &&&'a BTreeMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = std::collections::btree_map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

impl<'a, K, V> AotIterPairs<'a> for &'a IndexMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = indexmap::map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

impl<'a, K, V> AotIterPairs<'a> for &&'a IndexMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = indexmap::map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

impl<'a, K, V> AotIterPairs<'a> for &&&'a IndexMap<K, V> {
    type Key = &'a K;
    type Val = &'a V;
    type Iter = indexmap::map::Iter<'a, K, V>;

    #[inline]
    fn aot_iter_pairs(self) -> (Self::Iter, Option<usize>) {
        (self.iter(), Some(self.len()))
    }
}

/// Checked non-panicking index lookup (`a[i]` and `a?.[i]`) for sequences and maps.
pub trait AotIndex<I> {
    /// Element reference returned on hit.
    type Output;

    /// Returns `Some(element)` when the index/key exists, or `None` when out of bounds / missing.
    fn aot_get(self, index: I) -> Option<Self::Output>;

    /// Returns `Ok(element)` or `Err(ErrorKind::Render)` when out of bounds / missing.
    #[inline]
    fn aot_index(self, index: I) -> Result<Self::Output>
    where
        Self: Sized,
    {
        self.aot_get(index)
            .ok_or_else(|| render_err("index out of bounds"))
    }
}

macro_rules! impl_aot_index_seq {
    ($($idx:ty),+ $(,)?) => {
        $(
            impl<'a, T> AotIndex<&$idx> for &'a [T] {
                type Output = &'a T;
                #[inline]
                fn aot_get(self, index: &$idx) -> Option<&'a T> {
                    usize::try_from(*index).ok().and_then(|i| self.get(i))
                }
            }

            impl<'a, T> AotIndex<&$idx> for &'a Vec<T> {
                type Output = &'a T;
                #[inline]
                fn aot_get(self, index: &$idx) -> Option<&'a T> {
                    usize::try_from(*index).ok().and_then(|i| self.get(i))
                }
            }

            impl<'a, T, const N: usize> AotIndex<&$idx> for &'a [T; N] {
                type Output = &'a T;
                #[inline]
                fn aot_get(self, index: &$idx) -> Option<&'a T> {
                    usize::try_from(*index).ok().and_then(|i| self.get(i))
                }
            }

            impl<'a, T> AotIndex<&$idx> for &'a VecDeque<T> {
                type Output = &'a T;
                #[inline]
                fn aot_get(self, index: &$idx) -> Option<&'a T> {
                    usize::try_from(*index).ok().and_then(|i| self.get(i))
                }
            }
        )+
    };
}

impl_aot_index_seq!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl<'a, V> AotIndex<&str> for &'a BTreeMap<String, V> {
    type Output = &'a V;
    #[inline]
    fn aot_get(self, index: &str) -> Option<&'a V> {
        self.get(index)
    }
}

impl<'a, V> AotIndex<&str> for &'a BTreeMap<&str, V> {
    type Output = &'a V;
    #[inline]
    fn aot_get(self, index: &str) -> Option<&'a V> {
        self.get(index)
    }
}

impl<'a, V> AotIndex<&str> for &'a IndexMap<String, V> {
    type Output = &'a V;
    #[inline]
    fn aot_get(self, index: &str) -> Option<&'a V> {
        self.get(index)
    }
}

impl<'a, V> AotIndex<&str> for &'a IndexMap<&str, V> {
    type Output = &'a V;
    #[inline]
    fn aot_get(self, index: &str) -> Option<&'a V> {
        self.get(index)
    }
}

impl<'a, T, I> AotIndex<I> for &'a Option<T>
where
    &'a T: AotIndex<I>,
{
    type Output = <&'a T as AotIndex<I>>::Output;
    #[inline]
    fn aot_get(self, index: I) -> Option<Self::Output> {
        self.as_ref().and_then(|inner| inner.aot_get(index))
    }
}

/// Checked addition / budgeted string concatenation (`+`) returning [`Result`].
pub trait AotAdd<R> {
    /// Result type.
    type Output;
    /// Performs checked addition or budgeted string concatenation.
    fn aot_add(self, rhs: R, budget: &mut AotBudget) -> Result<Self::Output>;
}

/// Checked subtraction (`-`) returning [`Result`].
pub trait AotSub<R> {
    /// Result type.
    type Output;
    /// Performs checked subtraction.
    fn aot_sub(self, rhs: R) -> Result<Self::Output>;
}

/// Checked multiplication (`*`) returning [`Result`].
pub trait AotMul<R> {
    /// Result type.
    type Output;
    /// Performs checked multiplication.
    fn aot_mul(self, rhs: R) -> Result<Self::Output>;
}

/// Checked division (`/`) returning [`Result`] (never panics on division by zero or overflow).
pub trait AotDiv<R> {
    /// Result type.
    type Output;
    /// Performs checked division.
    fn aot_div(self, rhs: R) -> Result<Self::Output>;
}

/// Checked remainder (`%`) returning [`Result`] (never panics on zero or overflow).
pub trait AotRem<R> {
    /// Result type.
    type Output;
    /// Performs checked remainder.
    fn aot_rem(self, rhs: R) -> Result<Self::Output>;
}

/// Checked unary negation (`-x`) returning [`Result`].
pub trait AotNeg {
    /// Result type.
    type Output;
    /// Performs checked negation.
    fn aot_neg(self) -> Result<Self::Output>;
}

macro_rules! impl_aot_signed_arith {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl AotAdd<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_add(self, rhs: &$ty, _budget: &mut AotBudget) -> Result<$ty> {
                    self.checked_add(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotSub<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_sub(self, rhs: &$ty) -> Result<$ty> {
                    self.checked_sub(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotMul<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_mul(self, rhs: &$ty) -> Result<$ty> {
                    self.checked_mul(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotDiv<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_div(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0 {
                        return Err(render_err("division by zero"));
                    }
                    self.checked_div(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotRem<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_rem(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0 {
                        return Err(render_err("division by zero"));
                    }
                    self.checked_rem(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotNeg for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_neg(self) -> Result<$ty> {
                    self.checked_neg().ok_or_else(|| render_err("integer overflow"))
                }
            }
        )+
    };
}

impl_aot_signed_arith!(i8, i16, i32, i64, i128, isize);

macro_rules! impl_aot_unsigned_arith {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl AotAdd<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_add(self, rhs: &$ty, _budget: &mut AotBudget) -> Result<$ty> {
                    self.checked_add(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotSub<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_sub(self, rhs: &$ty) -> Result<$ty> {
                    self.checked_sub(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotMul<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_mul(self, rhs: &$ty) -> Result<$ty> {
                    self.checked_mul(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotDiv<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_div(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0 {
                        return Err(render_err("division by zero"));
                    }
                    self.checked_div(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
            impl AotRem<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_rem(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0 {
                        return Err(render_err("division by zero"));
                    }
                    self.checked_rem(*rhs).ok_or_else(|| render_err("integer overflow"))
                }
            }
        )+
    };
}

impl_aot_unsigned_arith!(u8, u16, u32, u64, u128, usize);

macro_rules! impl_aot_float_arith {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl AotAdd<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_add(self, rhs: &$ty, _budget: &mut AotBudget) -> Result<$ty> {
                    let res = *self + *rhs;
                    res.is_finite().then_some(res).ok_or_else(|| render_err("non-finite float result"))
                }
            }
            impl AotSub<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_sub(self, rhs: &$ty) -> Result<$ty> {
                    let res = *self - *rhs;
                    res.is_finite().then_some(res).ok_or_else(|| render_err("non-finite float result"))
                }
            }
            impl AotMul<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_mul(self, rhs: &$ty) -> Result<$ty> {
                    let res = *self * *rhs;
                    res.is_finite().then_some(res).ok_or_else(|| render_err("non-finite float result"))
                }
            }
            impl AotDiv<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_div(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0.0 {
                        return Err(render_err("division by zero"));
                    }
                    let res = *self / *rhs;
                    res.is_finite().then_some(res).ok_or_else(|| render_err("non-finite float result"))
                }
            }
            impl AotRem<&$ty> for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_rem(self, rhs: &$ty) -> Result<$ty> {
                    if *rhs == 0.0 {
                        return Err(render_err("division by zero"));
                    }
                    let res = *self % *rhs;
                    res.is_finite().then_some(res).ok_or_else(|| render_err("non-finite float result"))
                }
            }
            impl AotNeg for &$ty {
                type Output = $ty;
                #[inline]
                fn aot_neg(self) -> Result<$ty> {
                    Ok(-*self)
                }
            }
        )+
    };
}

impl_aot_float_arith!(f32, f64);

impl AotAdd<&str> for &str {
    type Output = String;

    #[inline]
    fn aot_add(self, rhs: &str, budget: &mut AotBudget) -> Result<String> {
        let len = self.len().saturating_add(rhs.len());
        budget.charge_output(len)?;
        let mut out = String::with_capacity(len);
        out.push_str(self);
        out.push_str(rhs);
        Ok(out)
    }
}

/// Converts `Option<T>` or `Result<T, E>` for the `?` operator inside AOT templates.
pub trait AotTry {
    /// Unwrapped inner value.
    type Output;
    /// Unwraps `Some`/`Ok` or returns [`ErrorKind::Render`].
    fn aot_try(self) -> Result<Self::Output>;
}

impl<T> AotTry for Option<T> {
    type Output = T;
    #[inline]
    fn aot_try(self) -> Result<T> {
        self.ok_or_else(|| render_err("tried to unwrap None"))
    }
}

impl<T: Clone> AotTry for &Option<T> {
    type Output = T;
    #[inline]
    fn aot_try(self) -> Result<T> {
        self.as_ref()
            .cloned()
            .ok_or_else(|| render_err("tried to unwrap None"))
    }
}

impl<T: Clone> AotTry for &&Option<T> {
    type Output = T;
    #[inline]
    fn aot_try(self) -> Result<T> {
        (*self)
            .as_ref()
            .cloned()
            .ok_or_else(|| render_err("tried to unwrap None"))
    }
}

impl<T, E: std::fmt::Display> AotTry for std::result::Result<T, E> {
    type Output = T;
    #[inline]
    fn aot_try(self) -> Result<T> {
        self.map_err(|err| render_err(err.to_string()))
    }
}

/// Numeric cast helper (`x as f64`, `x as i64`, etc.) supporting borrowed and owned scalars.
pub trait AotCast<Dst> {
    /// Converts `self` to `Dst`.
    fn aot_cast(self) -> Result<Dst>;
}

macro_rules! impl_aot_cast_int_to_int {
    ($src:ty => $($dst:ty),+ $(,)?) => {
        $(
            impl AotCast<$dst> for &$src {
                #[inline]
                fn aot_cast(self) -> Result<$dst> {
                    <$dst>::try_from(*self).map_err(|_| render_err("numeric cast out of range"))
                }
            }
        )+
    };
}

macro_rules! impl_aot_cast_int_to_float {
    ($($src:ty),+ $(,)?) => {
        $(
            impl AotCast<f32> for &$src {
                #[inline]
                fn aot_cast(self) -> Result<f32> {
                    Ok(*self as f32)
                }
            }
            impl AotCast<f64> for &$src {
                #[inline]
                fn aot_cast(self) -> Result<f64> {
                    Ok(*self as f64)
                }
            }
        )+
    };
}

impl_aot_cast_int_to_int!(i8 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(i16 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(i32 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(i64 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(isize => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(u8 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(u16 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(u32 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(u64 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_int!(usize => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
impl_aot_cast_int_to_float!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

macro_rules! impl_aot_cast_float {
    ($src:ty => $($dst:ty),+ $(,)?) => {
        $(
            impl AotCast<$dst> for &$src {
                #[inline]
                fn aot_cast(self) -> Result<$dst> {
                    if !self.is_finite() {
                        return Err(render_err("cannot cast non-finite float"));
                    }
                    Ok(*self as $dst)
                }
            }
        )+
    };
}

impl_aot_cast_float!(f32 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);
impl_aot_cast_float!(f64 => i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);

/// Trait for `e(value)` helper preserving trusted [`Html`] and charging [`AotBudget`].
pub trait AotEscape {
    /// Escapes untrusted text or passes trusted [`Html`] through unchanged, enforcing `budget`.
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html>;
}

impl AotEscape for Html {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        budget.charge_output(self.as_str().len())?;
        Ok(self.clone())
    }
}

impl AotEscape for AotSlot {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        budget.charge_output(self.as_str().len())?;
        Ok(self.to_html())
    }
}

impl AotEscape for str {
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        let mut out = String::with_capacity(self.len().min(budget.remaining_output()));
        crate::encode::escape_parts(self, true, |part| budget.write_str(&mut out, part))?;
        Ok(Html::new(out))
    }
}

impl AotEscape for String {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        self.as_str().aot_escape(budget)
    }
}

impl AotEscape for Cow<'_, str> {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        self.as_ref().aot_escape(budget)
    }
}

impl AotEscape for AotNull {
    #[inline]
    fn aot_escape(&self, _budget: &mut AotBudget) -> Result<Html> {
        Ok(Html::new(String::new()))
    }
}

impl<T: AotEscape> AotEscape for Option<T> {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        match self {
            Some(inner) => inner.aot_escape(budget),
            None => Ok(Html::new(String::new())),
        }
    }
}

impl<T: AotEscape + ?Sized> AotEscape for &T {
    #[inline]
    fn aot_escape(&self, budget: &mut AotBudget) -> Result<Html> {
        (**self).aot_escape(budget)
    }
}

/// Budgeted `e(value)` helper for AOT templates.
#[inline]
pub fn e_metered<T: AotEscape + ?Sized>(value: &T, budget: &mut AotBudget) -> Result<Html> {
    value.aot_escape(budget)
}

/// Budgeted `nl2br(text)` helper for AOT templates.
pub fn nl2br_metered(text: &str, budget: &mut AotBudget) -> Result<Html> {
    let mut escaped = String::with_capacity(text.len().min(budget.remaining_output()));
    crate::encode::escape_parts(text, true, |part| budget.write_str(&mut escaped, part))?;
    let mut out = String::with_capacity(escaped.len().min(budget.remaining_output()));
    let bytes = escaped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                budget.write_str(&mut out, "<br />\r")?;
                if bytes.get(i + 1) == Some(&b'\n') {
                    budget.write_str(&mut out, "\n")?;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'\n' => {
                budget.write_str(&mut out, "<br />\n")?;
                if bytes.get(i + 1) == Some(&b'\r') {
                    budget.write_str(&mut out, "\r")?;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            _ => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
                    i += 1;
                }
                budget.write_str(&mut out, &escaped[start..i])?;
            }
        }
    }
    Ok(Html::new(out))
}

/// Flag list accepted by `@json` / `@js` (`&[&str]`, `[&str; N]`, `Vec<String>`, etc.).
pub trait AotFlagList {
    /// Collects borrowed flag names.
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>);
}

impl AotFlagList for str {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.push(self);
    }
}

impl AotFlagList for String {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.push(self.as_str());
    }
}

impl AotFlagList for [&str] {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend_from_slice(self);
    }
}

impl<const N: usize> AotFlagList for [&str; N] {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend_from_slice(self.as_slice());
    }
}

impl AotFlagList for Vec<&str> {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend_from_slice(self.as_slice());
    }
}

impl AotFlagList for [String] {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend(self.iter().map(String::as_str));
    }
}

impl<const N: usize> AotFlagList for [String; N] {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend(self.iter().map(String::as_str));
    }
}

impl AotFlagList for Vec<String> {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.extend(self.iter().map(String::as_str));
    }
}

impl<T: AotFlagList + ?Sized> AotFlagList for &T {
    fn collect_flags<'a>(&'a self, out: &mut Vec<&'a str>) {
        (**self).collect_flags(out);
    }
}

/// Budgeted string case conversion (`to_lowercase` / `to_uppercase`) for AOT templates.
#[doc(hidden)]
pub fn metered_str_case(
    text: &str,
    upper: bool,
    ascii: bool,
    budget: &mut AotBudget,
) -> Result<String> {
    // Upper-case/lower-case expansion in Unicode is at most 3x UTF-8 bytes; check input length first.
    budget.charge_output(text.len())?;
    let converted = match (upper, ascii) {
        (true, true) => text.to_ascii_uppercase(),
        (false, true) => text.to_ascii_lowercase(),
        (true, false) => text.to_uppercase(),
        (false, false) => text.to_lowercase(),
    };
    if converted.len() > text.len() {
        budget.charge_output(converted.len() - text.len())?;
    }
    Ok(converted)
}

/// Converts a depth expression into `i32` without silent truncation.
#[doc(hidden)]
#[inline]
pub fn checked_json_depth<T: AotCast<i32>>(value: T) -> Result<i32> {
    value.aot_cast()
}

/// Wrapper for autoref-specialized `@props` default fallback when a caller passes `None`.
#[doc(hidden)]
pub struct AotPropWrap<T>(pub T);

/// High-priority prop resolution for `Option<T>` and `AotNull`, falling back to `default` on `None`.
#[doc(hidden)]
pub trait AotPropOption<D> {
    /// Resolved prop value type.
    type Output;
    /// Resolves `self` or evaluates `default` if `None`.
    fn aot_prop_or(self, default: impl FnOnce() -> D) -> Self::Output;
}

/// Fallback prop resolution passing non-`Option` values straight through.
#[doc(hidden)]
pub trait AotPropValue<D> {
    /// Resolved prop value type.
    type Output;
    /// Returns the supplied value, ignoring `default`.
    fn aot_prop_or(self, default: impl FnOnce() -> D) -> Self::Output;
}

impl<D> AotPropOption<D> for &&AotPropWrap<&AotNull> {
    type Output = D;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> D) -> D {
        default()
    }
}

impl<D> AotPropOption<D> for &&AotPropWrap<&&AotNull> {
    type Output = D;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> D) -> D {
        default()
    }
}

impl<D> AotPropOption<D> for &&AotPropWrap<&&&AotNull> {
    type Output = D;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> D) -> D {
        default()
    }
}

impl<'a> AotPropOption<&'a str> for &&AotPropWrap<&'a Option<String>> {
    type Output = &'a str;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> &'a str) -> &'a str {
        self.0.as_deref().unwrap_or_else(default)
    }
}

impl<'a> AotPropOption<&'a str> for &&AotPropWrap<&&'a Option<String>> {
    type Output = &'a str;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> &'a str) -> &'a str {
        (*self.0).as_deref().unwrap_or_else(default)
    }
}

impl<'a> AotPropOption<&'a str> for &&AotPropWrap<&&&'a Option<String>> {
    type Output = &'a str;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> &'a str) -> &'a str {
        (**self.0).as_deref().unwrap_or_else(default)
    }
}

impl<T: Clone> AotPropOption<T> for &&AotPropWrap<&Option<T>> {
    type Output = T;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> T) -> T {
        match self.0 {
            Some(v) => v.clone(),
            None => default(),
        }
    }
}

impl<T: Clone> AotPropOption<T> for &&AotPropWrap<&&Option<T>> {
    type Output = T;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> T) -> T {
        match *self.0 {
            Some(v) => v.clone(),
            None => default(),
        }
    }
}

impl<T: Clone> AotPropOption<T> for &&AotPropWrap<&&&Option<T>> {
    type Output = T;
    #[inline]
    fn aot_prop_or(self, default: impl FnOnce() -> T) -> T {
        match **self.0 {
            Some(v) => v.clone(),
            None => default(),
        }
    }
}

impl<'a, T: ?Sized, D> AotPropValue<D> for &AotPropWrap<&'a T> {
    type Output = &'a T;
    #[inline]
    fn aot_prop_or(self, _default: impl FnOnce() -> D) -> &'a T {
        self.0
    }
}
