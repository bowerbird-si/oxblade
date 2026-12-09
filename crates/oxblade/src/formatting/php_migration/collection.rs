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
    encode::{
        EncodeError, EncodingLimits, JsonFlags, JsonKind, JsonValue, OwnedArrayKey,
        OwnedJsonContainer, OwnedJsonNode, encode_json,
    },
    error::{LimitDiagnostic, Result},
    library::{CallLimits, data_depth_error},
    value::{Arg, Object, Value, ValueMap, expansion_error},
};

/// Render-scoped registry that deterministically clears live [`PhpCollection`] handles on render
/// exit, breaking cyclic self-references (`$c['self'] = $c`) and `PhpCollection <-> Closure`
/// cycles without leaking memory or overflowing the stack.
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

    /// Deterministically drains all registered live handles iteratively.
    pub(crate) fn clear_all(&self) {
        let handles = match self.handles.try_borrow_mut() {
            Ok(mut list) => std::mem::take(&mut *list),
            Err(_) => return,
        };
        if handles.is_empty() {
            return;
        }
        let mut pending: Vec<Value<'a>> = Vec::new();
        for weak in handles {
            if let Some(handle) = weak.upgrade()
                && let Ok(mut items) = handle.items.try_borrow_mut()
            {
                pending.extend(items.drain(..).map(|(_, v)| v));
            }
        }
        drain_values_iteratively(pending);
    }
}

impl Drop for HandleArena<'_> {
    fn drop(&mut self) {
        self.clear_all();
    }
}

/// Drains arbitrarily deep `Value::List`, `Value::Map`, and `PhpCollection` chains iteratively so
/// dropping deep graphs never recurses on the call stack.
fn drain_values_iteratively<'a>(mut stack: Vec<Value<'a>>) {
    while let Some(value) = stack.pop() {
        match value {
            Value::List(mut items) => stack.append(&mut items),
            Value::Map(mut fields) => stack.extend(fields.drain(..).map(|(_, v)| v)),
            Value::Object(object) => {
                if let Some(handle) = object.php_collection()
                    && Rc::strong_count(&object) == 1
                    && let Ok(mut items) = handle.items.try_borrow_mut()
                {
                    stack.extend(items.drain(..).map(|(_, v)| v));
                }
            }
            _ => {}
        }
    }
}

/// A render-local PHP `Illuminate\Support\Collection` handle with shared reference identity.
#[doc(hidden)]
#[derive(Debug)]
pub struct PhpCollection<'a> {
    items: RefCell<ValueMap<'a>>,
}

impl Drop for PhpCollection<'_> {
    fn drop(&mut self) {
        let mut map = match self.items.try_borrow_mut() {
            Ok(mut items) => std::mem::take(&mut *items),
            Err(_) => return,
        };
        if map.is_empty() {
            return;
        }
        let pending = map.drain(..).map(|(_, v)| v).collect();
        drain_values_iteratively(pending);
    }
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

    pub(crate) fn identity(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    pub(crate) fn len(&self) -> usize {
        self.items.try_borrow().map_or(0, |items| items.len())
    }

    /// Charges work proportional to cloning all entries (keys and values) out of this collection.
    pub(crate) fn charge_entries_work(&self, budget: &crate::engine::RenderBudget) -> Result<()> {
        if !budget.has_work_limit() {
            return Ok(());
        }
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        budget.charge_work(items.len())?;
        for (key, value) in items.iter() {
            budget.charge_work(key.len())?;
            value.charge_copy(budget)?;
        }
        Ok(())
    }

    /// Checks whether a canonical PHP key is present (even if its stored value is `null`).
    pub(crate) fn contains_key(&self, key: &str) -> Result<bool> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        Ok(items.contains_key(key))
    }

    /// Evaluates PHP `isset($c[$key])` / `ArrayAccess::offsetExists` without cloning the value.
    pub(crate) fn offset_exists(&self, key: &str) -> Result<bool> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        Ok(items.get(key).is_some_and(|value| !value.is_null()))
    }

    /// Evaluates PHP `empty($c[$key])` without cloning the stored value.
    pub(crate) fn offset_is_empty(&self, key: &str) -> Result<bool> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        Ok(items
            .get(key)
            .is_none_or(|value| !super::super::php_values::php_truth(value)))
    }

    /// Reads the canonical PHP keys without cloning stored values.
    pub(crate) fn keys(&self, mut limits: CallLimits<'_>) -> Result<Vec<Value<'a>>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        limits.charge_entries(items.len())?;
        let mut out = Vec::with_capacity(items.len());
        for key in items.keys() {
            limits.charge_work(key.len())?;
            let normalized = match PhpKeyRef::from_string(key) {
                PhpKeyRef::Int(n) => Value::Int(n),
                PhpKeyRef::String(s) => Value::string(s.to_owned()),
            };
            out.push(normalized);
        }
        Ok(out)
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

    /// Reads the first or last item in O(1) without cloning the rest of the collection.
    pub(crate) fn endpoint(&self, last: bool, limits: CallLimits<'_>) -> Result<Option<Value<'a>>> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| render_error("re-entrant PHP Collection access"))?;
        let entry = if last { items.last() } else { items.first() };
        let Some((_, value)) = entry else {
            return Ok(None);
        };
        limits.charge_copy(value)?;
        Ok(Some(value.clone()))
    }

    /// Reads and mutates a leaf key along a nested `PhpCollection` key path, supporting compound
    /// assignments (`+=`, etc.) through arbitrary `PhpCollection` nesting.
    pub(crate) fn update_path(
        &self,
        keys: &[String],
        limits: &mut CallLimits<'_>,
        change: impl FnOnce(Option<&Value<'a>>) -> Result<Value<'a>>,
    ) -> Result<()> {
        let Some((last, prefix)) = keys.split_last() else {
            return Err(render_error("PHP Collection write requires a key"));
        };
        if prefix.is_empty() {
            let old = self.get_key(last, *limits)?;
            let next = change(old.as_ref())?;
            return self.set_path(keys, false, next, limits);
        }
        let mut current: Option<Value<'a>> = None;
        for key in prefix {
            let child = match &current {
                None => {
                    let items = self
                        .items
                        .try_borrow()
                        .map_err(|_| render_error("re-entrant PHP Collection access"))?;
                    items.get(key).cloned()
                }
                Some(holder) => {
                    let Some(handle) = holder.php_collection() else {
                        return Err(render_error(
                            "indirect modification of overloaded Collection element has no effect",
                        ));
                    };
                    let items = handle
                        .items
                        .try_borrow()
                        .map_err(|_| render_error("re-entrant PHP Collection access"))?;
                    items.get(key).cloned()
                }
            };
            let Some(child) = child else {
                return Err(render_error(
                    "indirect modification of overloaded Collection element has no effect",
                ));
            };
            if child.php_collection().is_none() {
                return Err(render_error(
                    "indirect modification of overloaded Collection element has no effect",
                ));
            }
            current = Some(child);
        }
        let Some(leaf_val) = current else {
            unreachable!()
        };
        let Some(leaf) = leaf_val.php_collection() else {
            unreachable!()
        };
        let old = leaf.get_key(last, *limits)?;
        let next = change(old.as_ref())?;
        leaf.set_path(std::slice::from_ref(last), false, next, limits)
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
        for (key, value) in items.iter() {
            limits.charge_work(key.len())?;
            limits.charge_copy(value)?;
        }
        Ok(array_value(items.clone()))
    }

    /// Recursively converts this collection and any nested `PhpCollection` handles into plain arrays.
    pub(crate) fn to_array_value(&self, limits: CallLimits<'_>) -> Result<Value<'a>> {
        let mut active = HashSet::new();
        let mut budget = ToArrayBudget {
            entries: limits.expansion,
            bytes: limits.output,
        };
        to_array_handle(self, limits.data_depth(), limits, &mut budget, &mut active)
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
                if !exists && items.len() >= limits.expansion {
                    return Err(expansion_error());
                }
                limits.charge_work(1 + key.len())?;
                items.insert(key.clone(), value);
                Ok(())
            }
            Some((key, rest)) => {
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
        max_output: usize,
    ) -> std::result::Result<Vec<(OwnedArrayKey, Value<'a>)>, EncodeError> {
        let items = self
            .items
            .try_borrow()
            .map_err(|_| EncodeError::Recursion)?;
        if items.len() > max_entries {
            return Err(EncodeError::ExpansionLimit);
        }
        if items.len() > max_output {
            return Err(EncodeError::OutputLimit);
        }
        let mut out = Vec::with_capacity(items.len());
        for (key, value) in items.iter() {
            let key = match PhpKeyRef::from_string(key) {
                PhpKeyRef::Int(n) => OwnedArrayKey::Integer(n),
                PhpKeyRef::String(s) => {
                    if s.len() > max_output {
                        return Err(EncodeError::OutputLimit);
                    }
                    OwnedArrayKey::String(s.as_bytes().to_vec())
                }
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
        for (key, item) in items.iter() {
            limits.charge_work(key.len())?;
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
    /// Mutating Laravel methods (`put`, `push`, `add`, `prepend`, `unshift`, `forget`, `transform`,
    /// `get_or_put`, `offset_set`, `offset_unset`) mutate the handle in place and return the same
    /// handle. Callback-forwarding methods (`pipe`, `pipe_through`, `when`, `unless`, `when_empty`,
    /// `when_not_empty`, `unless_empty`, `unless_not_empty`) pass the live handle rather than a
    /// plain snapshot. Pure collection-returning methods return a fresh `PhpCollection` handle.
    /// `all()` returns a plain array preserving inner handles; `to_array()` recursively converts
    /// nested handles to plain arrays.
    pub(crate) fn dispatch_method(
        receiver: &Value<'a>,
        name: &str,
        mut args: Vec<Arg<'a, '_>>,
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
            "to_string" | "to_json" | "to_pretty_json" => {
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

        let (min_args, max_args) = crate::collections::method_arity(name)?;
        if !(min_args..=max_args).contains(&args.len()) {
            return Some(Err(render_error(format!(
                "{name} expects {min_args}..={max_args} arguments, got {}",
                args.len()
            ))));
        }

        match name {
            "offset_set" => {
                let [Arg::Value(index), Arg::Value(value)] = args.as_slice() else {
                    return Some(Err(render_error("expected a value, received a closure")));
                };
                if let Err(error) = limits.charge_copy(value) {
                    return Some(Err(error));
                }
                if index.is_null() {
                    let mut guard = match handle.items.try_borrow_mut() {
                        Ok(guard) => guard,
                        Err(_) => {
                            return Some(Err(render_error("re-entrant PHP Collection mutation")));
                        }
                    };
                    if guard.len() >= limits.expansion {
                        return Some(Err(expansion_error()));
                    }
                    if let Err(error) = limits.charge_work(guard.len() + 1) {
                        return Some(Err(error));
                    }
                    let key = match next_append_key(&guard) {
                        Ok(key) => key,
                        Err(error) => return Some(Err(error)),
                    };
                    guard.insert(key, value.clone());
                } else {
                    if let Err(error) = limits.charge_text(index) {
                        return Some(Err(error));
                    }
                    if let Some(text) = index.as_str()
                        && let Err(error) = limits.check_bytes(Some(text.len()))
                    {
                        return Some(Err(error));
                    }
                    let key = match array_key(index) {
                        Ok(key) => key,
                        Err(error) => return Some(Err(error)),
                    };
                    if let Err(error) = limits.charge_work(1 + key.len()) {
                        return Some(Err(error));
                    }
                    let mut guard = match handle.items.try_borrow_mut() {
                        Ok(guard) => guard,
                        Err(_) => {
                            return Some(Err(render_error("re-entrant PHP Collection mutation")));
                        }
                    };
                    if !guard.contains_key(&key) && guard.len() >= limits.expansion {
                        return Some(Err(expansion_error()));
                    }
                    guard.insert(key, value.clone());
                }
                return Some(Ok(receiver.clone()));
            }
            "offset_unset" => {
                let [Arg::Value(index)] = args.as_slice() else {
                    return Some(Err(render_error("expected a value, received a closure")));
                };
                if let Err(error) = limits.charge_text(index) {
                    return Some(Err(error));
                }
                if let Some(text) = index.as_str()
                    && let Err(error) = limits.check_bytes(Some(text.len()))
                {
                    return Some(Err(error));
                }
                let key = match array_key(index) {
                    Ok(key) => key,
                    Err(error) => return Some(Err(error)),
                };
                if let Err(error) = limits.charge_work(1 + key.len()) {
                    return Some(Err(error));
                }
                let mut guard = match handle.items.try_borrow_mut() {
                    Ok(guard) => guard,
                    Err(_) => return Some(Err(render_error("re-entrant PHP Collection mutation"))),
                };
                if let Some(pos) = guard.get_index_of(&key) {
                    if let Err(error) = limits.charge_work(guard.len() - pos) {
                        return Some(Err(error));
                    }
                    guard.shift_remove_index(pos);
                }
                return Some(Ok(receiver.clone()));
            }
            "get_or_put" => {
                let key_val = match &args[0] {
                    Arg::Value(v) => v,
                    Arg::Closure(_) => {
                        return Some(Err(render_error("expected a value, received a closure")));
                    }
                };
                if let Err(error) = limits.charge_copy(key_val) {
                    return Some(Err(error));
                }
                let key = match crate::collections::collection_key(key_val) {
                    Ok(key) => key,
                    Err(error) => return Some(Err(error)),
                };
                if let Err(error) = limits.charge_work(1 + key.len()) {
                    return Some(Err(error));
                }
                let present = match handle.items.try_borrow() {
                    Ok(items) => items.contains_key(&key),
                    Err(_) => return Some(Err(render_error("re-entrant PHP Collection access"))),
                };
                if !present {
                    // Evaluate the fallback with no active RefCell borrow so re-entrant mutations
                    // on `receiver` succeed and are preserved when inserting `key`.
                    let val = match &mut args[1] {
                        Arg::Closure(call) => match call.call(&[]) {
                            Ok(val) => val,
                            Err(error) => return Some(Err(error)),
                        },
                        Arg::Value(v) => {
                            if let Err(error) = limits.charge_copy(v) {
                                return Some(Err(error));
                            }
                            v.scalar()
                        }
                    };
                    let mut guard = match handle.items.try_borrow_mut() {
                        Ok(guard) => guard,
                        Err(_) => {
                            return Some(Err(render_error("re-entrant PHP Collection mutation")));
                        }
                    };
                    if !guard.contains_key(&key) && guard.len() >= limits.expansion {
                        return Some(Err(expansion_error()));
                    }
                    guard.insert(key, val);
                }
                return Some(Ok(receiver.clone()));
            }
            "pipe" => {
                return Some((|| {
                    limits.charge_copy(receiver)?;
                    match &mut args[0] {
                        Arg::Closure(call) => call.call(std::slice::from_ref(receiver)),
                        Arg::Value(_) => Err(render_error("expected a closure argument")),
                    }
                })());
            }
            "pipe_through" => {
                return Some((|| {
                    let list = match &args[0] {
                        Arg::Value(v) => crate::collections::unwrapped(v),
                        Arg::Closure(_) => {
                            return Err(render_error("expected a value, received a closure"));
                        }
                    };
                    if list.php_collection().is_none() && !crate::collections::is_collection(list) {
                        return Err(render_error("expected a list or map"));
                    }
                    let callbacks = value_to_items(list, limits)?;
                    limits.charge_copy(receiver)?;
                    let mut value = receiver.clone();
                    for (_, callback) in callbacks {
                        let Value::Object(object) = callback else {
                            return Err(render_error("pipe_through expects a list of closures"));
                        };
                        value = object.call(&[value]).ok_or_else(|| {
                            render_error("pipe_through expects a list of closures")
                        })??;
                    }
                    Ok(value)
                })());
            }
            "when" | "unless" | "when_empty" | "when_not_empty" | "unless_empty"
            | "unless_not_empty" => {
                return Some((|| {
                    let (test, invert, start) = match name {
                        "when" | "unless" => {
                            let cond = match &mut args[0] {
                                Arg::Closure(call) => {
                                    limits.charge_copy(receiver)?;
                                    call.call(std::slice::from_ref(receiver))?
                                }
                                Arg::Value(v) => {
                                    limits.charge_copy(v)?;
                                    v.scalar()
                                }
                            };
                            (
                                crate::collections::collection_bool(&cond)?,
                                name == "unless",
                                1,
                            )
                        }
                        _ => {
                            let is_empty = handle
                                .items
                                .try_borrow()
                                .map_err(|_| render_error("re-entrant PHP Collection access"))?
                                .is_empty();
                            (
                                is_empty,
                                matches!(name, "when_not_empty" | "unless_empty"),
                                0,
                            )
                        }
                    };
                    let condition = test != invert;
                    let chosen = start + usize::from(!condition);
                    limits.charge_copy(receiver)?;
                    match args.get_mut(chosen) {
                        Some(Arg::Closure(call)) => {
                            let result = call.call(&[
                                receiver.clone(),
                                Value::Bool(if start == 0 { condition } else { test }),
                            ])?;
                            if result.is_null() {
                                limits.charge_copy(receiver)?;
                                Ok(receiver.clone())
                            } else {
                                Ok(result)
                            }
                        }
                        Some(Arg::Value(v)) if v.is_null() => Ok(receiver.clone()),
                        Some(Arg::Value(_)) => Err(render_error("expected a closure argument")),
                        None => Ok(receiver.clone()),
                    }
                })());
            }
            _ => {}
        }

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
        let nested_depth = nested_collection_depth(name, &args);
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

        if let Some(depth) = nested_depth {
            return Some(wrap_nested_collections(
                &value,
                depth,
                limits.data_depth(),
                limits,
                arena,
            ));
        }

        if returns_collection(name) {
            return Some(Self::from_value(&value, limits, arena).map(|h| Value::Object(h)));
        }

        Some(Ok(value))
    }
}

/// Wrapper preserving [`PhpCollection::identity`] as the root ancestor when encoding directly via
/// [`Object::display`].
struct SelfHandle<'r, 'a>(&'r PhpCollection<'a>);

impl JsonValue for SelfHandle<'_, '_> {
    fn json_kind(&self) -> JsonKind<'_> {
        JsonKind::Null
    }

    fn json_identity(&self) -> usize {
        self.0.identity()
    }

    fn json_owned_container<'b>(
        &'b self,
        max_entries: usize,
        max_output: usize,
    ) -> Option<std::result::Result<OwnedJsonContainer<'b>, EncodeError>> {
        Some(
            self.0
                .snapshot_for_json(max_entries, max_output)
                .map(|items| {
                    let boxed = items
                        .into_iter()
                        .map(|(k, v)| (k, Box::new(v) as Box<dyn OwnedJsonNode<'b> + 'b>))
                        .collect();
                    (false, boxed)
                }),
        )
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
                if let Err(error) = limits.charge_text(index) {
                    return Some(Err(error));
                }
                if let Some(text) = index.as_str()
                    && let Err(error) = limits.check_bytes(Some(text.len()))
                {
                    return Some(Err(error));
                }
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
                if let Err(error) = limits.charge_text(index) {
                    return Some(Err(error));
                }
                if let Some(text) = index.as_str()
                    && let Err(error) = limits.check_bytes(Some(text.len()))
                {
                    return Some(Err(error));
                }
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
        let defaults = crate::engine::Limits::default();
        encode_json(
            &SelfHandle(self),
            Some(JsonFlags::default()),
            Some(defaults.depth as i32 + 1),
            EncodingLimits {
                output: defaults.output,
                expansion: defaults.expansion,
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
            .map(|(key, value)| {
                let key = match PhpKeyRef::from_string(key) {
                    PhpKeyRef::Int(n) => Value::Int(n),
                    PhpKeyRef::String(s) => Value::string(s.to_owned()),
                };
                (key, value.clone())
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
        for (key, item) in items.iter() {
            limits.charge_work(key.len())?;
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
                limits.charge_work(k.len())?;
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
                limits.charge_work(k.len())?;
                out.insert(k.clone(), Value::Json(v).scalar());
            }
            Ok(out)
        }
        Value::Object(object) if let Some(len) = object.native_seq_len() => {
            if len > limits.expansion {
                return Err(expansion_error());
            }
            limits.charge_work(len)?;
            let mut out = ValueMap::with_capacity(len);
            for i in 0..len {
                let Some(item) = object.native_seq_get(i) else {
                    break;
                };
                limits.charge_copy(&item)?;
                out.insert(i.to_string(), item.into_scalar());
            }
            Ok(out)
        }
        Value::Object(object) if object.is_native_map() => {
            if let Some(budget) = limits.work {
                value.charge_entries_work(budget)?;
            }
            let entries = object.entries(limits.expansion)?;
            let mut out = ValueMap::with_capacity(entries.len());
            for (k, v) in entries {
                let k = match k {
                    Value::Str(s) => s.into_owned(),
                    Value::Int(n) => n.to_string(),
                    _ => continue,
                };
                limits.charge_copy(&v)?;
                out.insert(k, v.into_scalar());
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

struct ToArrayBudget {
    entries: usize,
    bytes: usize,
}

impl ToArrayBudget {
    fn charge_entries(&mut self, count: usize) -> Result<()> {
        self.entries = self
            .entries
            .checked_sub(count)
            .ok_or_else(expansion_error)?;
        Ok(())
    }

    fn charge_bytes(&mut self, count: usize) -> Result<()> {
        self.bytes = self
            .bytes
            .checked_sub(count)
            .ok_or_else(|| LimitDiagnostic::Output.error(None))?;
        Ok(())
    }
}

fn to_array_handle<'a>(
    handle: &PhpCollection<'a>,
    remaining: usize,
    limits: CallLimits<'_>,
    budget: &mut ToArrayBudget,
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
        budget.charge_entries(items.len())?;
        limits.charge_work(items.len())?;
        for key in items.keys() {
            budget.charge_bytes(key.len())?;
            limits.charge_work(key.len())?;
        }
        items.clone()
    };
    let mut out = ValueMap::with_capacity(snapshot.len());
    for (k, v) in snapshot {
        let converted = match to_array_value_inner(v, remaining, limits, budget, active) {
            Ok(converted) => converted,
            Err(error) => {
                active.remove(&id);
                return Err(error);
            }
        };
        out.insert(k, converted);
    }
    active.remove(&id);
    Ok(array_value(out))
}

fn to_array_value_inner<'a>(
    value: Value<'a>,
    remaining: usize,
    limits: CallLimits<'_>,
    budget: &mut ToArrayBudget,
    active: &mut HashSet<usize>,
) -> Result<Value<'a>> {
    if let Some(handle) = value.php_collection() {
        return to_array_handle(handle, remaining, limits, budget, active);
    }
    match value {
        Value::Str(ref text) | Value::Html(ref text) => {
            budget.charge_bytes(text.len())?;
            limits.charge_work(text.len())?;
            Ok(value)
        }
        Value::Json(Json::String(text)) => {
            budget.charge_bytes(text.len())?;
            limits.charge_work(text.len())?;
            Ok(value)
        }
        Value::List(items) => {
            let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            budget.charge_entries(items.len())?;
            limits.charge_work(items.len())?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(to_array_value_inner(
                    item, remaining, limits, budget, active,
                )?);
            }
            Ok(Value::List(out))
        }
        Value::Map(fields) => {
            let remaining = remaining.checked_sub(1).ok_or_else(data_depth_error)?;
            budget.charge_entries(fields.len())?;
            limits.charge_work(fields.len())?;
            let mut out = ValueMap::with_capacity(fields.len());
            for (k, v) in fields {
                budget.charge_bytes(k.len())?;
                limits.charge_work(k.len())?;
                out.insert(
                    k,
                    to_array_value_inner(v, remaining, limits, budget, active)?,
                );
            }
            Ok(Value::Map(out))
        }
        other => Ok(other),
    }
}

fn wrap_nested_collections<'a>(
    value: &Value<'a>,
    depth: usize,
    remaining_data_depth: usize,
    limits: CallLimits<'_>,
    arena: Option<&HandleArena<'a>>,
) -> Result<Value<'a>> {
    if depth == 0 {
        return PhpCollection::from_value(value, limits, arena).map(|h| Value::Object(h));
    }
    let remaining = remaining_data_depth
        .checked_sub(1)
        .ok_or_else(data_depth_error)?;
    let outer = value_to_items(value, limits)?;
    let mut wrapped = ValueMap::with_capacity(outer.len());
    for (k, v) in outer {
        let child = wrap_nested_collections(&v, depth - 1, remaining, limits, arena)?;
        wrapped.insert(k, child);
    }
    Ok(Value::Object(PhpCollection::new(wrapped, arena)))
}

fn is_in_place_mutator(name: &str) -> bool {
    matches!(
        name,
        "put" | "push" | "add" | "prepend" | "unshift" | "forget" | "transform"
    )
}

fn nested_collection_depth(name: &str, args: &[Arg<'_, '_>]) -> Option<usize> {
    match name {
        "group_by" => match args.first() {
            Some(Arg::Value(v)) => {
                let v = crate::collections::unwrapped(v);
                if crate::collections::is_list(v) {
                    Some(crate::collections::size(v))
                } else {
                    Some(1)
                }
            }
            _ => Some(1),
        },
        "partition" | "chunk" | "chunk_by" | "chunk_while" | "sliding" | "split" | "split_in"
        | "map_to_groups" => Some(1),
        _ => None,
    }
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
            | "collapse_with_keys"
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
            | "sort_recursive"
            | "sort_recursive_desc"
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
            | "multiply"
            | "prepend_keys_with"
            | "divide"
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
        "chunk"
            | "group_by"
            | "sort"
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
            | "where_in"
            | "where_in_strict"
            | "where_not_in"
            | "where_not_in_strict"
            | "only"
            | "except"
            | "forget"
            | "group_by"
    )
}

/// Checks whether a value is or contains a [`PhpCollection`] handle within `depth`, metering work.
pub(crate) fn contains_php_collection(
    value: &Value<'_>,
    depth: usize,
    limits: CallLimits<'_>,
) -> Result<bool> {
    if depth == 0 {
        return Ok(false);
    }
    if value.php_collection().is_some() {
        return Ok(true);
    }
    match value {
        Value::Map(fields) => {
            limits.charge_work(fields.len())?;
            for item in fields.values() {
                if contains_php_collection(item, depth - 1, limits)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Value::List(items) => {
            limits.charge_work(items.len())?;
            for item in items {
                if contains_php_collection(item, depth - 1, limits)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Ok(false),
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

fn plain_container_len(value: &Value<'_>) -> Option<usize> {
    match value {
        Value::List(items) => Some(items.len()),
        Value::Map(fields) => Some(fields.len()),
        Value::Json(Json::Array(items)) => Some(items.len()),
        Value::Json(Json::Object(fields)) => Some(fields.len()),
        _ => None,
    }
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
            let a_ref = a
                .items
                .try_borrow()
                .map_err(|_| render_error("re-entrant PHP Collection access"))?;
            let b_ref = b
                .items
                .try_borrow()
                .map_err(|_| render_error("re-entrant PHP Collection access"))?;
            let result = if a_ref.len() != b_ref.len() {
                Ok(false)
            } else {
                let mut equal = Ok(true);
                for (k, av) in a_ref.iter() {
                    if let Err(error) = limits.charge_work(1 + k.len()) {
                        equal = Err(error);
                        break;
                    }
                    let Some(bv) = b_ref.get(k) else {
                        equal = Ok(false);
                        break;
                    };
                    match loose_eq_inner(av, bv, remaining, limits, visited) {
                        Ok(true) => {}
                        Ok(false) => {
                            equal = Ok(false);
                            break;
                        }
                        Err(error) => {
                            equal = Err(error);
                            break;
                        }
                    }
                }
                equal
            };
            visited.remove(&pair);
            result
        }
        (Some(_), None) => Ok(match right.scalar() {
            Value::Bool(b) => b,
            _ => false,
        }),
        (None, Some(_)) => Ok(match left.scalar() {
            Value::Bool(b) => b,
            _ => false,
        }),
        (None, None) => match (plain_container_len(left), plain_container_len(right)) {
            (Some(_), Some(_)) => {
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
            }
            (Some(len), None) => Ok(match right.scalar() {
                Value::Bool(b) => (len != 0) == b,
                Value::Null => len == 0,
                _ => false,
            }),
            (None, Some(len)) => Ok(match left.scalar() {
                Value::Bool(b) => (len != 0) == b,
                Value::Null => len == 0,
                _ => false,
            }),
            (None, None) => super::super::php_values::loose_eq_plain(left, right, limits),
        },
    }
}
