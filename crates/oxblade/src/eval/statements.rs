use std::rc::Rc;

use crate::{
    ast::{AssignOp, BinaryOp, Expr, ExprKind, Stmt, StmtKind},
    error::Result,
    library::{boolean, fault, integer, key},
    value::{Object, Value, expansion_error},
};

use super::{CodeFlow, Eval, at, binary, lookup_index};

impl<'a, 'h> Eval<'a, 'h> {
    /// Executes statements in the current lexical scope.
    pub(crate) fn execute(&mut self, statements: &[Stmt]) -> Result<()> {
        self.statements(statements)?;
        if self.flow != CodeFlow::Normal {
            self.flow = CodeFlow::Normal;
            let error = fault("code break or continue requires a code loop");
            return Err(statements
                .last()
                .map_or_else(|| error.clone(), |stmt| at(error.clone(), stmt.span)));
        }
        Ok(())
    }

    pub(super) fn statements(&mut self, statements: &[Stmt]) -> Result<()> {
        for statement in statements {
            self.statement(statement)
                .map_err(|error| at(error, statement.span))?;
            if self.flow != CodeFlow::Normal {
                break;
            }
        }
        Ok(())
    }

    fn statement(&mut self, statement: &Stmt) -> Result<()> {
        self.budget.charge_work(1)?;
        match &statement.kind {
            StmtKind::Let {
                pattern,
                mutable,
                value,
                ..
            } => {
                let value = self.eval(value)?;
                self.bind_pattern(pattern, &value, *mutable)?;
            }
            StmtKind::Assign { target, op, value } => {
                let (name, keys) = self.place(target)?;
                let value = self.eval(value)?;
                let budget = self.budget.clone();
                let limits = super::library::CallLimits {
                    work: Some(&budget),
                    ..self.call_limits()
                };
                self.update(&name, &keys, |old| {
                    let op = match op {
                        AssignOp::Set => return Ok(value),
                        AssignOp::Add => BinaryOp::Add,
                        AssignOp::Sub => BinaryOp::Sub,
                        AssignOp::Mul => BinaryOp::Mul,
                        AssignOp::Div => BinaryOp::Div,
                        AssignOp::Rem => BinaryOp::Rem,
                        AssignOp::Xor => BinaryOp::Xor,
                    };
                    let old = old.ok_or_else(|| fault("assignment target does not exist"))?;
                    binary(&op, old, &value, limits)
                })?;
            }
            StmtKind::Expr(expr) => {
                self.eval(expr)?;
            }
            StmtKind::For {
                pattern,
                iterable,
                body,
            } => {
                let value = self.eval(iterable)?;
                for (key, value) in self.entries(&value)? {
                    self.charge_iteration()?;
                    self.scoped(|this| {
                        this.loop_binding(pattern, key, value, true)?;
                        this.block(body)
                    })?;
                    if std::mem::take(&mut self.flow) == CodeFlow::Break {
                        break;
                    }
                }
            }
            StmtKind::While { test, body } => {
                while boolean(&self.eval(test)?)? {
                    self.charge_iteration()?;
                    self.block(body)?;
                    if std::mem::take(&mut self.flow) == CodeFlow::Break {
                        break;
                    }
                }
            }
            StmtKind::Break => self.flow = CodeFlow::Break,
            StmtKind::Continue => self.flow = CodeFlow::Continue,
        }
        Ok(())
    }

    pub(super) fn mutate(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
    ) -> Result<Value<'a>> {
        let (name, keys) = self.place(receiver)?;
        let args = self.arguments(args)?;
        let limit = self.expansion;
        let budget = self.budget.clone();
        let call_limits = super::library::CallLimits {
            work: Some(&budget),
            ..self.call_limits()
        };
        let host = self.host.clone();
        let mut result = Value::Null;
        self.update(&name, &keys, |old| {
            let old = old.ok_or_else(|| fault("mutation target does not exist"))?;
            if !matches!(method, "insert" | "retain") {
                for arg in &args {
                    arg.charge_copy(&budget)?;
                }
                let operands = super::Operands(args.clone(), host.clone());
                let mut callbacks = operands.closures();
                let args = operands.borrow(&mut callbacks, call_limits)?;
                if let Some(updated) =
                    crate::collections::method_with_limits(method, old, args, call_limits)
                {
                    let updated = updated?;
                    if matches!(updated, Value::Object(_))
                        && matches!(updated.type_name(), "list" | "map")
                    {
                        updated.entries(limit)?;
                    } else if crate::collections::size(&updated) > limit {
                        return Err(expansion_error());
                    }
                    return Ok(updated);
                }
            }
            old.charge_entries_work(&budget)?;
            let kind = if matches!(old, Value::Object(object) if object.is_native_map()) {
                "map"
            } else {
                old.type_name()
            };
            match (kind, method, args.as_slice()) {
                ("list", "push" | "prepend", [item]) => {
                    let mut list = old
                        .entries(limit)?
                        .into_iter()
                        .map(|(_, item)| item)
                        .collect::<Vec<_>>();
                    if list.len() >= limit {
                        return Err(expansion_error());
                    }
                    item.charge_copy(&budget)?;
                    if method == "push" {
                        list.push(item.clone());
                    } else {
                        list.insert(0, item.clone());
                    }
                    Ok(Value::List(list))
                }
                ("list", "insert", [index, item]) => {
                    let mut list = old
                        .entries(limit)?
                        .into_iter()
                        .map(|(_, item)| item)
                        .collect::<Vec<_>>();
                    if list.len() >= limit {
                        return Err(expansion_error());
                    }
                    let index = usize::try_from(integer(index)?)
                        .ok()
                        .filter(|index| *index <= list.len())
                        .ok_or_else(|| fault("list insertion index is out of range"))?;
                    item.charge_copy(&budget)?;
                    list.insert(index, item.clone());
                    Ok(Value::List(list))
                }
                ("list", "pop", []) => {
                    let mut list = old
                        .entries(limit)?
                        .into_iter()
                        .map(|(_, item)| item)
                        .collect::<Vec<_>>();
                    result = list.pop().unwrap_or(Value::Null);
                    Ok(Value::List(list))
                }
                ("list", "retain", [Value::Object(callback)]) => {
                    let mut list = Vec::new();
                    for (_, item) in old.entries(limit)? {
                        if retain(
                            callback.as_ref(),
                            std::slice::from_ref(&item),
                            host.as_ref(),
                        )? {
                            list.push(item);
                        }
                    }
                    Ok(Value::List(list))
                }
                ("map", "insert", [field, value]) => {
                    let mut map = as_map(old, limit)?;
                    value.charge_copy(&budget)?;
                    result = map
                        .insert(key(field)?, value.clone())
                        .unwrap_or(Value::Null);
                    if map.len() > limit {
                        return Err(expansion_error());
                    }
                    Ok(Value::Map(map))
                }
                ("map", "retain", [Value::Object(callback)]) => {
                    let mut map = indexmap::IndexMap::new();
                    for (field, item) in old.entries(limit)? {
                        field.charge_copy(&budget)?;
                        item.charge_copy(&budget)?;
                        if retain(
                            callback.as_ref(),
                            &[field.clone(), item.clone()],
                            host.as_ref(),
                        )? {
                            map.insert(key(&field)?, item);
                        }
                    }
                    Ok(Value::Map(map))
                }
                _ => Err(fault(format!(
                    "invalid arguments for {method} on {}",
                    old.type_name()
                ))),
            }
        })?;
        Ok(result)
    }

    fn place(&mut self, expr: &Expr) -> Result<(String, Vec<Value<'a>>)> {
        let mut keys = Vec::new();
        let name = self.place_keys(expr, &mut keys)?;
        Ok((name, keys))
    }

    fn place_keys(&mut self, expr: &Expr, keys: &mut Vec<Value<'a>>) -> Result<String> {
        match &expr.kind {
            ExprKind::Path(path) if path.len() == 1 => Ok(path[0].clone()),
            ExprKind::Field {
                receiver,
                name,
                optional: false,
            } => {
                let root = self.place_keys(receiver, keys)?;
                keys.push(Value::string(name.clone()));
                Ok(root)
            }
            ExprKind::Index {
                receiver,
                index,
                optional: false,
            } => {
                let root = self.place_keys(receiver, keys)?;
                keys.push(self.eval(index)?);
                Ok(root)
            }
            _ => Err(at(
                fault("mutation requires a mutable local binding"),
                expr.span,
            )),
        }
    }

    fn update(
        &mut self,
        name: &str,
        keys: &[Value<'a>],
        change: impl FnOnce(Option<&Value<'a>>) -> Result<Value<'a>>,
    ) -> Result<()> {
        let missing = || fault(format!("`{name}` is not a mutable local binding"));
        let (scope, index) = self
            .scopes
            .iter()
            .enumerate()
            .skip(self.scope_start)
            .rev()
            .find_map(|(index, scope)| {
                let binding = scope.bindings.get_index_of(name);
                let binding = binding.or_else(|| {
                    (scope.view_value(name).is_some()
                        || name == "loop" && scope.loop_state.is_some())
                    .then_some(usize::MAX)
                });
                binding.map(|binding| (index, binding))
            })
            .ok_or_else(missing)?;
        let is_mutable = self.scopes[scope]
            .bindings
            .get_index(index)
            .and_then(|(_, binding)| binding.as_ref())
            .is_some_and(|binding| binding.mutable);
        if !is_mutable {
            if !keys.is_empty()
                && let Some(root) = self.read_binding_ref(scope, index, name)
            {
                let mut limits = self.call_limits();
                if update_through_handle(root, keys, &mut limits, change)? {
                    return Ok(());
                }
            }
            return Err(missing());
        }
        if Rc::strong_count(&self.scopes[scope].bindings) > 1 {
            self.budget.charge_work(self.scopes[scope].bindings.len())?;
        }
        let (_, binding) = Rc::make_mut(&mut self.scopes[scope].bindings)
            .get_index_mut(index)
            .ok_or_else(missing)?;
        let binding = binding
            .as_mut()
            .filter(|binding| binding.mutable)
            .ok_or_else(missing)?;
        let updated = replace(
            Some(binding.value.as_ref()),
            keys,
            self.expansion,
            &self.budget,
            change,
        )?;
        let previous = std::mem::replace(&mut binding.value, Rc::new(updated));
        if scope < self.view_start
            && !self.undo[self.undo_start..]
                .iter()
                .any(|entry| entry.scope == scope && entry.binding == index)
        {
            self.undo.push(super::Undo {
                scope,
                binding: index,
                value: previous,
            });
        }
        Ok(())
    }

    fn read_binding_ref(&self, scope: usize, index: usize, name: &str) -> Option<&Value<'a>> {
        if index != usize::MAX {
            self.scopes[scope]
                .bindings
                .get_index(index)
                .and_then(|(_, binding)| binding.as_ref())
                .map(|binding| binding.value.as_ref())
        } else {
            self.scopes[scope].view_value(name)
        }
    }
}

/// Walks `keys` through an immutable root binding looking for a [`PhpCollection`] handle without
/// cloning the root value. Returns `Ok(true)` if a handle was reached and mutated in place, or
/// `Ok(false)` if no handle was encountered along `keys` (preserving the immutable-binding error
/// for plain arrays and non-indexable bindings).
fn update_through_handle<'a>(
    root: &Value<'a>,
    keys: &[Value<'a>],
    limits: &mut super::library::CallLimits<'_>,
    change: impl FnOnce(Option<&Value<'a>>) -> Result<Value<'a>>,
) -> Result<bool> {
    #[cfg(not(feature = "format"))]
    {
        let _ = (root, keys, limits, change);
        Ok(false)
    }
    #[cfg(feature = "format")]
    {
        let mut current = std::borrow::Cow::Borrowed(root);
        for (pos, index) in keys.iter().enumerate() {
            if let Some(handle) = current.php_collection() {
                let php_keys = collect_php_keys(&keys[pos..], *limits)?;
                handle.update_path(&php_keys, limits, change)?;
                return Ok(true);
            }
            let next = match lookup_index(&current, index, *limits) {
                Ok(Some(next)) => next,
                Ok(None) => return Ok(false),
                Err(error) if error.kind != crate::error::ErrorKind::Limit => return Ok(false),
                Err(error) => return Err(error),
            };
            current = std::borrow::Cow::Owned(next);
        }
        Ok(false)
    }
}

#[cfg(feature = "format")]
fn collect_php_keys(
    keys: &[Value<'_>],
    limits: super::library::CallLimits<'_>,
) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        limits.charge_text(key)?;
        limits.charge_copy(key)?;
        out.push(crate::formatting::php_migration::array_key_pub(key)?);
    }
    Ok(out)
}

fn retain<'a>(
    object: &dyn Object<'a>,
    args: &[Value<'a>],
    host: Option<&crate::closures::SharedHost<'a, '_>>,
) -> Result<bool> {
    boolean(
        &object
            .call_in(args, host)
            .ok_or_else(|| fault("retain requires a closure"))??,
    )
}

fn as_map<'a>(value: &Value<'a>, limit: usize) -> Result<crate::value::ValueMap<'a>> {
    value
        .entries(limit)?
        .into_iter()
        .map(|(field, item)| Ok((key(&field)?, item)))
        .collect()
}

fn replace<'a>(
    value: Option<&Value<'a>>,
    keys: &[Value<'a>],
    limit: usize,
    budget: &crate::engine::RenderBudget,
    change: impl FnOnce(Option<&Value<'a>>) -> Result<Value<'a>>,
) -> Result<Value<'a>> {
    let Some((index, rest)) = keys.split_first() else {
        return change(value);
    };
    let value = value.ok_or_else(|| fault("assignment target does not exist"))?;
    #[cfg(feature = "format")]
    let mut limits = super::library::CallLimits {
        expansion: limit,
        work: Some(budget),
        ..Default::default()
    };
    #[cfg(not(feature = "format"))]
    let limits = super::library::CallLimits {
        expansion: limit,
        work: Some(budget),
        ..Default::default()
    };
    #[cfg(feature = "format")]
    if let Some(handle) = value.php_collection() {
        let php_keys = collect_php_keys(keys, limits)?;
        handle.update_path(&php_keys, &mut limits, change)?;
        return Ok(value.clone());
    }
    let old = lookup_index(value, index, limits)?;
    let next = replace(old.as_ref(), rest, limit, budget, change)?;
    value.charge_entries_work(budget)?;
    let kind = if matches!(value, Value::Object(object) if object.is_native_map()) {
        "map"
    } else {
        value.type_name()
    };
    match kind {
        "list" => {
            let mut list = value
                .entries(limit)?
                .into_iter()
                .map(|(_, item)| item)
                .collect::<Vec<_>>();
            let index = usize::try_from(integer(index)?)
                .ok()
                .and_then(|index| list.get_mut(index))
                .ok_or_else(|| fault("list assignment index is out of range"))?;
            *index = next;
            Ok(Value::List(list))
        }
        "map" => {
            let mut map = as_map(value, limit)?;
            map.insert(key(index)?, next);
            if map.len() > limit {
                return Err(expansion_error());
            }
            Ok(Value::Map(map))
        }
        _ => Err(fault("assignment requires a list or map")),
    }
}

pub(crate) fn is_mutator(name: &str) -> bool {
    matches!(
        name,
        "push"
            | "prepend"
            | "insert"
            | "retain"
            | "pop"
            | "add"
            | "unshift"
            | "shift"
            | "splice"
            | "put"
            | "set"
            | "get_or_put"
            | "forget"
            | "pull"
            | "transform"
            | "offset_set"
            | "offset_unset"
    )
}
