//! Render-scoped reference-identity handles for template-created PHP `Collection` objects.

use std::{
    cell::RefCell,
    collections::HashSet,
    rc::{Rc, Weak},
};

use laravel_rust_format_core::php::PhpKeyRef;
use serde_json::Value as Json;

use super::{array_key, array_value, render_error};
use crate::{
    encode::{EncodingLimits, JsonFlags, JsonKind, OwnedArrayKey, encode_json},
    error::Result,
    library::{CallLimits, data_depth_error},
    value::{Arg, Object, Value, ValueMap, expansion_error},
};

/// Render-scoped registry that deterministically clears live [`PhpCollection`] handles on drop,
/// breaking any cyclic self-references (`$c['self'] = $c`) without leaking memory.
///
/// The backing `Vec` starts empty (`capacity == 0`), so renders that never construct a
/// `PhpCollection` perform zero heap allocations and zero cleanup work.
#[derive(Default)]
pub(crate) struct HandleArena<'a> {
    handles: RefCell<Vec<Weak<PhpCollection<'a>>>>,
}

impl<'a> HandleArena<'a> {
    pub(crate) fn register(&self, handle: &Rc<PhpCollection<'a>>) {
        if let Ok(mut list) = self.handles.try_borrow_mut() {
            list.push(Rc::downgrade(handle));
        }
    }
}

impl Drop for HandleArena<'_> {
    fn drop(&mut self) {
        let handles = self.handles.get_mut();
        for weak in handles.drain(..) {
            if let Some(handle) = weak.upgrade() {
                handle.clear_for_drop();
            }
        }
    }
}

/// A render-local PHP `Illuminate\Support\Collection` handle with shared reference identity.
#[doc(hidden)]
#[derive(Debug)]
pub struct PhpCollection<'a> {
    items: RefCell<ValueMap<'a>>,
}

impl<'a> PhpCollection<'a> {
    /// Creates a new handle and registers it with the render's cycle-breaking arena when supplied.
    pub(crate) fn new(items: ValueMap<'a>, arena: Option<&HandleArena<'a>>) -> Rc<Self> {
        let handle = Rc::new(Self {
            items: RefCell::new(items),
        });
        if let Some(arena) = arena {
            arena.register(&handle);
        }
        handle
    }

    /// Constructs a fresh `PhpCollection` from any runtime value following Laravel's
    /// `Collection::getArrayableItems` rules (shallow-copying items if `value` is already a
    /// `PhpCollection`, preserving inner handles).
    pub(crate) fn from_value(
        value: &Value<'a>,
        limits: CallLimits<'_>,
        arena: Option<&HandleArena<'a>>,
    ) -> Result<Rc<Self>> {
        let items = value_to_items(value, limits)?;
        Ok(Self::new(items, arena))
    }

    pub(crate) fn clear_for_drop(&self) {
        if let Ok(mut items) = self.items.try_borrow_mut() {
            items.clear();
        }
    }

    pub(crate) fn identity(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    pub(crate) fn len(&self) -> usize {
        self.items.try_borrow().map_or(0, |items| items.len())
    }

    /// Reads an item by canonical PHP key.
    pub(crate) fn get_key(&self, key: &str, limits: CallLimits<'_>) -> Result<Option<Value<'a>>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        let Some(value) = items.get(key) else {
            return Ok(None);
        };
        limits.charge_copy(value)?;
        Ok(Some(value.clone()))
    }

    /// Snapshots `(key, value)` pairs for plain-array conversion (`all()`), keeping inner handles.
    pub(crate) fn all_value(&self, limits: CallLimits<'_>) -> Result<Value<'a>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        if items.len() > limits.expansion {
            return Err(expansion_error());
        }
        limits.charge_work(items.len())?;
        for value in items.values() {
            limits.charge_copy(value)?;
        }
        Ok(array_value(items.clone()))
    }

    /// Recursively converts this collection and any nested `PhpCollection` handles into plain arrays.
    pub(crate) fn to_array_value(&self, limits: CallLimits<'_>) -> Result<Value<'a>> {
        let mut active = HashSet::new();
        let mut limits = limits;
        to_array_handle(self, limits.data_depth(), &mut limits, &mut active)
    }

    /// Mutates a key path in place on this `PhpCollection` handle.
    ///
    /// Matches PHP 8.4 / Laravel 13 `ArrayAccess`:
    /// - A single remaining key (or append with no remaining keys) mutates this collection directly.
    /// - Deeper writes recurse only when the immediate child is itself a `PhpCollection` handle;
    ///   indirect modification of a plain array returned by `offsetGet` fails as Laravel does.
    pub(crate) fn set_path(
        &self,
        keys: &[String],
        append: bool,
        value: Value<'a>,
        limits: &mut CallLimits<'_>,
    ) -> Result<()> {
        match keys.split_first() {
            None if append => {
                let mut items = self
                    .items
                    .try_borrow_mut()
                    .map_err(|_| render_error("re-entrant PHP Collection mutation"))?;
                limits.charge_entries(items.len().saturating_add(1))?;
                let next_key = next_append_key(&items)?;
                items.insert(next_key, value);
                Ok(())
            }
            None => Err(render_error("PHP Collection write requires a key")),
            Some((key, [])) if !append => {
                let mut items = self
                    .items
                    .try_borrow_mut()
                    .map_err(|_| render_error("re-entrant PHP Collection mutation"))?;
                let exists = items.contains_key(key);
                limits.charge_entries(items.len().saturating_add(usize::from(!exists)))?;
                items.insert(key.clone(), value);
                Ok(())
            }
            Some((key, rest)) => {
                // Release borrow before recursing in case the child aliases `self`.
                let child = {
                    let items = self
                        .items
                        .try_borrow()
                        .map_err(|_| render_error("re-entrant PHP Collection access"))?;
                    items.get(key).cloned()
                };
                if let Some(child_handle) = child.as_ref().and_then(Value::php_collection) {
                    child_handle.set_path(rest, append, value, limits)
                } else {
                    Err(render_error(
                        "indirect modification of overloaded Collection element has no effect",
                    ))
                }
            }
        }
    }

    /// Snapshots entries as owned JSON pairs, releasing the `RefCell` borrow before encoding.
    pub(crate) fn snapshot_for_json(
        &self,
        max_entries: usize,
    ) -> std::result::Result<Vec<(OwnedArrayKey, Value<'a>)>, crate::encode::EncodeError> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| crate::encode::EncodeError::Recursion)?;
        if items.len() > max_entries {
            return Err(crate::encode::EncodeError::ExpansionLimit);
        }
        let mut out = Vec::with_capacity(items.len());
        for (key, value) in items.iter() {
            let key = match PhpKeyRef::from_string(key) {
                PhpKeyRef::Int(n) => OwnedArrayKey::Integer(n),
                PhpKeyRef::String(s) => OwnedArrayKey::String(s.as_bytes().to_vec()),
            };
            out.push((key, value.clone()));
        }
        Ok(out)
    }

    /// Encodes this collection as PHP JSON (`Collection::__toString()` / `toJson()`).
    pub(crate) fn display_with_limits(
        receiver: &Value<'a>,
        flags: JsonFlags,
        limits: CallLimits<'_>,
    ) -> Result<String> {
        let enc_limits = EncodingLimits {
            output: limits.output,
            expansion: limits.expansion,
            work: limits.work,
        };
        encode_json(
            receiver,
            Some(flags),
            Some(limits.data_depth() as i32 + 1),
            enc_limits,
        )
        .map(|(text, _)| text)
        .map_err(|error| {
            error.limit_diagnostic().map_or_else(
                || render_error(error.to_string()),
                |diagnostic| diagnostic.error(None),
            )
        })
    }

    /// Snapshots `self.items` into a plain `Value::List` / `Value::Map` for delegating to
    /// `crate::collections`, releasing the `RefCell` borrow before any user closure runs.
    fn snapshot_as_plain(&self, limits: CallLimits<'_>) -> Result<Value<'a>> {
        self.all_value(limits)
    }

    /// Snapshots `self.items` as a keyed `Value::Map`, preserving all keys even when currently
    /// packed `0..N` (required for PHP key-preserving methods such as `sort`, `rev`, `unique`).
    fn snapshot_as_map(&self, limits: CallLimits<'_>) -> Result<Value<'a>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        if items.len() > limits.expansion {
            return Err(expansion_error());
        }
        limits.charge_work(items.len())?;
        for item in items.values() {
            limits.charge_copy(item)?;
        }
        Ok(Value::Map(items.clone()))
    }

    /// Replaces `self.items` from a plain `Value::List` / `Value::Map` result.
    fn replace_from_plain(&self, updated: Value<'a>, limits: CallLimits<'_>) -> Result<()> {
        let items = value_to_items(&updated, limits)?;
        let mut guard = self
            .items
            .try_borrow_mut()
            .map_err(|_| render_error("re-entrant PHP Collection mutation"))?;
        *guard = items;
        Ok(())
    }

    /// Dispatches collection methods on a `Value::Object(PhpCollection)` receiver.
    ///
    /// Mutating Laravel methods (`put`, `push`, `add`, `prepend`, `unshift`, `forget`, `transform`)
    /// mutate the handle in place and return the same handle. Pure collection-returning methods
    /// return a fresh `PhpCollection` handle. `all()` returns a plain array preserving inner
    /// handles; `to_array()` recursively converts nested handles to plain arrays.
    pub(crate) fn dispatch_method(
        receiver: &Value<'a>,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: CallLimits<'_>,
        arena: Option<&HandleArena<'a>>,
    ) -> Option<Result<Value<'a>>> {
        let handle = receiver.php_collection()?;
        match name {
            "all" => {
                if !args.is_empty() {
                    return Some(Err(render_error("all takes no arguments")));
                }
                return Some(handle.all_value(limits));
            }
            "to_array" => {
                if !args.is_empty() {
                    return Some(Err(render_error("to_array takes no arguments")));
                }
                return Some(handle.to_array_value(limits));
            }
            "to_json" | "to_pretty_json" => {
                if !args.is_empty() {
                    return Some(Err(render_error(format!("{name} takes no arguments"))));
                }
                let flags = if name == "to_pretty_json" {
                    JsonFlags::PRETTY_PRINT
                } else {
                    JsonFlags::default()
                };
                return Some(Self::display_with_limits(receiver, flags, limits).map(Value::string));
            }
            "len" | "count" => {
                if !args.is_empty() {
                    return Some(Err(render_error(format!("{name} takes no arguments"))));
                }
                return Some(Ok(Value::Int(handle.len() as i64)));
            }
            "is_empty" => {
                if !args.is_empty() {
                    return Some(Err(render_error("is_empty takes no arguments")));
                }
                return Some(Ok(Value::Bool(handle.len() == 0)));
            }
            "is_not_empty" => {
                if !args.is_empty() {
                    return Some(Err(render_error("is_not_empty takes no arguments")));
                }
                return Some(Ok(Value::Bool(handle.len() > 0)));
            }
            "prepend" if args.len() == 1 => {
                let Arg::Value(item) = &args[0] else {
                    return Some(Err(render_error("prepend requires a value")));
                };
                if let Err(error) = limits.charge_copy(item) {
                    return Some(Err(error));
                }
                let mut guard = match handle.items.try_borrow_mut() {
                    Ok(guard) => guard,
                    Err(_) => return Some(Err(render_error("re-entrant PHP Collection mutation"))),
                };
                if guard.len() >= limits.expansion {
                    return Some(Err(expansion_error()));
                }
                if let Err(error) = limits.charge_work(guard.len() + 1) {
                    return Some(Err(error));
                }
                // Match PHP `array_unshift`: insert at 0 and reindex all integer keys from 0.
                let mut reindexed = ValueMap::with_capacity(guard.len() + 1);
                reindexed.insert("0".into(), item.clone());
                let mut next_int = 1i64;
                for (k, v) in guard.drain(..) {
                    match PhpKeyRef::from_string(&k) {
                        PhpKeyRef::Int(_) => {
                            reindexed.insert(next_int.to_string(), v);
                            next_int += 1;
                        }
                        PhpKeyRef::String(_) => {
                            reindexed.insert(k, v);
                        }
                    }
                }
                *guard = reindexed;
                return Some(Ok(receiver.clone()));
            }
            "offset_exists" | "offset_get" => {
                return handle.method_with_limits(name, args, limits);
            }
            _ => {}
        }

        crate::collections::method_arity(name)?;

        // Snapshot before invoking `crate::collections` so user closures inside `map`, `filter`,
        // `transform`, etc. never observe an active `RefCell` borrow.
        // Key-preserving PHP Collection operations must see a keyed `Value::Map` even when the
        // current keys are packed `0..N`, so `crate::collections` keeps original PHP keys.
        let snapshot = if preserves_php_keys_on_packed(name) {
            match handle.snapshot_as_map(limits) {
                Ok(snapshot) => snapshot,
                Err(error) => return Some(Err(error)),
            }
        } else {
            match handle.snapshot_as_plain(limits) {
                Ok(snapshot) => snapshot,
                Err(error) => return Some(Err(error)),
            }
        };
        let args = if accepts_collection_args(name) {
            let mut unwrapped = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    Arg::Value(value) if value.php_collection().is_some() => {
                        let Some(other) = value.php_collection() else {
                            unreachable!()
                        };
                        match other.snapshot_as_plain(limits) {
                            Ok(plain) => unwrapped.push(Arg::Value(plain)),
                            Err(error) => return Some(Err(error)),
                        }
                    }
                    other => unwrapped.push(other),
                }
            }
            unwrapped
        } else {
            args
        };
        let result = crate::collections::method_with_limits(name, &snapshot, args, limits)?;
        let value = match result {
            Ok(value) => value,
            Err(error) => return Some(Err(error)),
        };

        if is_in_place_mutator(name) {
            if let Err(error) = handle.replace_from_plain(value, limits) {
                return Some(Err(error));
            }
            return Some(Ok(receiver.clone()));
        }

        if matches!(name, "each" | "tap") {
            return Some(Ok(receiver.clone()));
        }

        if returns_nested_collections(name) {
            return Some(wrap_nested_collections(&value, limits, arena));
        }

        if returns_collection(name) {
            return Some(Self::from_value(&value, limits, arena).map(|h| Value::Object(h)));
        }

        Some(Ok(value))
    }
}

impl<'a> Object<'a> for PhpCollection<'a> {
    fn type_name(&self) -> &'static str {
        "Collection"
    }

    fn php_collection(&self) -> Option<&PhpCollection<'a>> {
        Some(self)
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        self.method_with_limits(name, args, CallLimits::default())
    }

    fn method_with_limits(
        &self,
        name: &str,
        args: Vec<Arg<'a, '_>>,
        limits: CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        match name {
            "offset_exists" => {
                let [Arg::Value(index)] = args.as_slice() else {
                    return Some(Err(render_error("offset_exists requires one key")));
                };
                let key = match array_key(index) {
                    Ok(key) => key,
                    Err(error) => return Some(Err(error)),
                };
                let items = match self.items.try_borrow() {
                    Ok(items) => items,
                    Err(_) => return Some(Err(render_error("re-entrant PHP Collection access"))),
                };
                Some(Ok(Value::Bool(
                    items.get(&key).is_some_and(|v| !v.is_null()),
                )))
            }
            "offset_get" => {
                let [Arg::Value(index)] = args.as_slice() else {
                    return Some(Err(render_error("offset_get requires one key")));
                };
                let key = match array_key(index) {
                    Ok(key) => key,
                    Err(error) => return Some(Err(error)),
                };
                Some(
                    self.get_key(&key, limits)
                        .map(|opt| opt.unwrap_or(Value::Null)),
                )
            }
            _ => None,
        }
    }

    fn display(&self) -> Result<String> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("Recursion detected"))?;
        let snapshot = array_value(items.clone());
        drop(items);
        encode_json(
            &snapshot,
            Some(JsonFlags::default()),
            Some(65),
            EncodingLimits {
                output: crate::engine::Limits::default().output,
                expansion: crate::engine::Limits::default().expansion,
                work: None,
            },
        )
        .map(|(text, _)| text)
        .map_err(|error| {
            error.limit_diagnostic().map_or_else(
                || render_error(error.to_string()),
                |diagnostic| diagnostic.error(None),
            )
        })
    }

    fn entries(&self, limit: usize) -> Result<Vec<(Value<'a>, Value<'a>)>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        if items.len() > limit {
            return Err(expansion_error());
        }
        Ok(items
            .iter()
            .map(|(k, v)| {
                let key = match PhpKeyRef::from_string(k) {
                    PhpKeyRef::Int(n) => Value::Int(n),
                    PhpKeyRef::String(s) => Value::string(s.to_owned()),
                };
                (key, v.clone())
            })
            .collect())
    }

    fn json_kind(&self) -> JsonKind<'_> {
        // `Value::json_owned_container` handles `PhpCollection` via owned snapshot entries.
        JsonKind::Null
    }
}

pub(crate) fn next_append_key(fields: &ValueMap<'_>) -> Result<String> {
    let highest = fields
        .keys()
        .filter_map(|key| match PhpKeyRef::from_string(key) {
            PhpKeyRef::Int(key) => Some(key),
            PhpKeyRef::String(_) => None,
        })
        .max();
    let key = highest
        .map_or(Some(0), |key| key.checked_add(1))
        .ok_or_else(|| render_error("PHP array append key overflow"))?;
    Ok(key.to_string())
}

fn value_to_items<'a>(value: &Value<'a>, limits: CallLimits<'_>) -> Result<ValueMap<'a>> {
    if let Some(handle) = value.php_collection() {
        let items = handle
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        if items.len() > limits.expansion {
            return Err(expansion_error());
        }
        limits.charge_work(items.len())?;
        for item in items.values() {
            limits.charge_copy(item)?;
        }
        return Ok(items.clone());
    }
    match value {
        Value::Null | Value::Json(Json::Null) => Ok(ValueMap::new()),
        Value::List(items) => {
            if items.len() > limits.expansion {
                return Err(expansion_error());
            }
            limits.charge_work(items.len())?;
            let mut out = ValueMap::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                limits.charge_copy(item)?;
                out.insert(i.to_string(), item.clone());
            }
            Ok(out)
        }
        Value::Map(fields) => {
            if fields.len() > limits.expansion {
                return Err(expansion_error());
            }
            limits.charge_work(fields.len())?;
            let mut out = ValueMap::with_capacity(fields.len());
            for (k, v) in fields {
                limits.charge_copy(v)?;
                out.insert(k.clone(), v.clone());
            }
            Ok(out)
        }
        Value::Json(Json::Array(items)) => {
            if items.len() > limits.expansion {
                return Err(expansion_error());
            }
            limits.charge_work(items.len())?;
            let mut out = ValueMap::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                out.insert(i.to_string(), Value::Json(item).scalar());
            }
            Ok(out)
        }
        Value::Json(Json::Object(fields)) => {
            if fields.len() > limits.expansion {
                return Err(expansion_error());
            }
            limits.charge_work(fields.len())?;
            let mut out = ValueMap::with_capacity(fields.len());
            for (k, v) in fields {
                out.insert(k.clone(), Value::Json(v).scalar());
            }
            Ok(out)
        }
        other => {
            limits.charge_copy(other)?;
            let mut out = ValueMap::with_capacity(1);
            out.insert("0".into(), other.clone());
            Ok(out)
        }
    }
}

fn to_array_handle<'a>(
    handle: &PhpCollection<'a>,
    remaining: usize,
    limits: &mut CallLimits<'_>,
    active: &mut HashSet<usize>,
) -> Result<Value<'a>> {
    let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
    let id = handle.identity();
    if !active.insert(id) {
        return Err(render_error("Recursion detected"));
    }
    let snapshot = {
        let items = handle
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        limits.charge_entries(items.len())?;
        items.clone()
    };
    let mut out = ValueMap::with_capacity(snapshot.len());
    for (k, v) in snapshot {
        let converted = to_array_value_inner(v, remaining, limits, active)?;
        out.insert(k, converted);
    }
    active.remove(&id);
    Ok(array_value(out))
}

fn to_array_value_inner<'a>(
    value: Value<'a>,
    remaining: usize,
    limits: &mut CallLimits<'_>,
    active: &mut HashSet<usize>,
) -> Result<Value<'a>> {
    if let Some(handle) = value.php_collection() {
        return to_array_handle(handle, remaining, limits, active);
    }
    match value {
        Value::List(items) => {
            let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(items.len())?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(to_array_value_inner(item, remaining, limits, active)?);
            }
            Ok(Value::List(out))
        }
        Value::Map(fields) => {
            let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            limits.charge_entries(fields.len())?;
            let mut out = ValueMap::with_capacity(fields.len());
            for (k, v) in fields {
                out.insert(k, to_array_value_inner(v, remaining, limits, active)?);
            }
            Ok(Value::Map(out))
        }
        other => Ok(other),
    }
}

fn wrap_nested_collections<'a>(
    value: &Value<'a>,
    limits: CallLimits<'_>,
    arena: Option<&HandleArena<'a>>,
) -> Result<Value<'a>> {
    let outer = value_to_items(value, limits)?;
    let mut wrapped = ValueMap::with_capacity(outer.len());
    for (k, v) in outer {
        let child = PhpCollection::from_value(&v, limits, arena)?;
        wrapped.insert(k, Value::Object(child));
    }
    Ok(Value::Object(PhpCollection::new(wrapped, arena)))
}

fn is_in_place_mutator(name: &str) -> bool {
    matches!(
        name,
        "put" | "push" | "add" | "prepend" | "unshift" | "forget" | "transform"
    )
}

fn returns_nested_collections(name: &str) -> bool {
    matches!(
        name,
        "partition"
            | "chunk"
            | "chunk_while"
            | "sliding"
            | "split"
            | "split_in"
            | "group_by"
            | "map_to_groups"
    )
}

fn returns_collection(name: &str) -> bool {
    matches!(
        name,
        "collect"
            | "to_base"
            | "filter"
            | "reject"
            | "where"
            | "where_by"
            | "where_strict"
            | "where_null"
            | "where_not_null"
            | "where_in"
            | "where_in_strict"
            | "where_not_in"
            | "where_not_in_strict"
            | "where_between"
            | "where_not_between"
            | "where_instance_of"
            | "diff"
            | "diff_using"
            | "diff_assoc"
            | "diff_assoc_using"
            | "diff_keys"
            | "diff_keys_using"
            | "intersect"
            | "intersect_using"
            | "intersect_assoc"
            | "intersect_assoc_using"
            | "intersect_by_keys"
            | "only_values"
            | "except_values"
            | "map"
            | "map_spread"
            | "map_to_dictionary"
            | "map_with_keys"
            | "flat_map"
            | "pluck"
            | "key_by"
            | "count_by"
            | "values"
            | "keys"
            | "flip"
            | "only"
            | "except"
            | "select"
            | "collapse"
            | "flatten"
            | "slice"
            | "take"
            | "take_until"
            | "take_while"
            | "skip"
            | "skip_until"
            | "skip_while"
            | "nth"
            | "for_page"
            | "pad"
            | "reverse"
            | "rev"
            | "sort"
            | "sort_desc"
            | "sort_by"
            | "sort_by_desc"
            | "sort_keys"
            | "sort_keys_desc"
            | "sort_keys_using"
            | "unique"
            | "unique_strict"
            | "duplicates"
            | "duplicates_strict"
            | "merge"
            | "merge_recursive"
            | "replace"
            | "replace_recursive"
            | "union"
            | "concat"
            | "combine"
            | "zip"
            | "cross_join"
            | "dot"
            | "undot"
            | "splice"
            | "pop"
            | "shift"
            | "pull"
    )
}

fn preserves_php_keys_on_packed(name: &str) -> bool {
    matches!(
        name,
        "sort"
            | "sort_desc"
            | "sort_by"
            | "sort_by_desc"
            | "rev"
            | "unique"
            | "unique_strict"
            | "duplicates"
            | "duplicates_strict"
            | "only"
            | "except"
            | "filter"
            | "reject"
            | "slice"
            | "skip"
            | "skip_until"
            | "skip_while"
            | "take"
            | "take_until"
            | "take_while"
            | "forget"
            | "pull"
            | "pop"
            | "shift"
    )
}

fn accepts_collection_args(name: &str) -> bool {
    matches!(
        name,
        "merge"
            | "merge_recursive"
            | "replace"
            | "replace_recursive"
            | "concat"
            | "union"
            | "combine"
            | "zip"
            | "cross_join"
    )
}

/// Checks whether a value is or contains a [`PhpCollection`] handle within `depth`.
pub(crate) fn contains_php_collection(value: &Value<'_>, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    if value.php_collection().is_some() {
        return true;
    }
    match value {
        Value::Map(fields) => fields
            .values()
            .any(|v| contains_php_collection(v, depth - 1)),
        Value::List(items) => items.iter().any(|v| contains_php_collection(v, depth - 1)),
        _ => false,
    }
}

/// PHP loose equality (`==`) supporting [`PhpCollection`] handles at any nesting depth.
pub(crate) fn loose_eq_with_collections(
    left: &Value<'_>,
    right: &Value<'_>,
    limits: CallLimits<'_>,
) -> Result<bool> {
    let mut visited = HashSet::new();
    loose_eq_inner(left, right, limits.data_depth(), limits, &mut visited)
}

fn loose_eq_inner(
    left: &Value<'_>,
    right: &Value<'_>,
    remaining: usize,
    limits: CallLimits<'_>,
    visited: &mut HashSet<(usize, usize)>,
) -> Result<bool> {
    limits.charge_work(1)?;
    match (left.php_collection(), right.php_collection()) {
        (Some(a), Some(b)) => {
            if a.identity() == b.identity() {
                return Ok(true);
            }
            let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            let pair = (a.identity(), b.identity());
            if !visited.insert(pair) {
                return Err(render_error(
                    "Nesting level too deep - recursive dependency",
                ));
            }
            let (a_items, b_items) = {
                let a_ref = a
                    .items
                    .try_borrow()
                    .map_err(|_| render_error("re-entrant PHP Collection access"))?;
                let b_ref = b
                    .items
                    .try_borrow()
                    .map_err(|_| render_error("re-entrant PHP Collection access"))?;
                if a_ref.len() != b_ref.len() {
                    visited.remove(&pair);
                    return Ok(false);
                }
                (a_ref.clone(), b_ref.clone())
            };
            let mut equal = true;
            for (k, av) in &a_items {
                limits.charge_work(1 + k.len())?;
                let Some(bv) = b_items.get(k) else {
                    equal = false;
                    break;
                };
                if !loose_eq_inner(av, bv, remaining, limits, visited)? {
                    equal = false;
                    break;
                }
            }
            visited.remove(&pair);
            Ok(equal)
        }
        (Some(_), None) => Ok(match right.scalar() {
            Value::Bool(b) => b,
            _ => false,
        }),
        (None, Some(_)) => Ok(match left.scalar() {
            Value::Bool(b) => b,
            _ => false,
        }),
        (None, None) => {
            // If either side is a plain container that may hold collections, compare element-wise.
            if matches!(
                left,
                Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
            ) && matches!(
                right,
                Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_))
            ) {
                let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
                let left_items = value_to_items(left, limits)?;
                let right_items = value_to_items(right, limits)?;
                if left_items.len() != right_items.len() {
                    return Ok(false);
                }
                for (k, lv) in &left_items {
                    limits.charge_work(1 + k.len())?;
                    let Some(rv) = right_items.get(k) else {
                        return Ok(false);
                    };
                    if !loose_eq_inner(lv, rv, remaining, limits, visited)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else {
                super::super::php_values::loose_eq_plain(left, right, limits)
            }
        }
    }
}
