//! Translate PHP control flow and assignments using the same CST as expressions.

use std::collections::{BTreeMap, BTreeSet};

use mago_span::HasSpan;
use mago_syntax::cst::*;

use crate::{
    flow::{Control, Jump, Scope},
    php::{
        COLLECTION_OBJECT, IO, Issue, Result, Translator, Ty, UNPROVEN_GROUP, UNSUPPORTED, Value,
        WriteShape, branch, bytes, direct, literal_items, literal_string, name, ungroup, write_key,
    },
};

struct OffsetPath {
    root: String,
    // Traversed from the leaf, then emitted from the root.
    keys: Vec<Value>,
    path: Vec<Option<String>>,
}

#[derive(Default)]
pub(crate) struct LoopHeader {
    pub(crate) fresh: BTreeSet<String>,
    pub(crate) nonempty: Option<bool>,
    bindings: Vec<String>,
    pub(crate) for_init: Option<String>,
    pub(crate) for_counter: Option<String>,
}

impl LoopHeader {
    pub(crate) fn assignments(&self) -> &[String] {
        &self.bindings
    }
}

pub(crate) enum LoopBody<'a> {
    Blade(Option<&'a str>),
    Php(&'a str),
}

impl LoopBody<'_> {
    fn observes_key(self, key: &str) -> bool {
        match self {
            Self::Blade(body) => body.is_none_or(|body| observes_key(body, key)),
            Self::Php(body) => mentions_variable(body, key),
        }
    }
}

impl Translator<'_> {
    pub(crate) fn foreach(&mut self, node: &Foreach<'_>, body: LoopBody<'_>) -> Result<String> {
        let collection = self.expr(node.expression)?;
        if collection.ty == Ty::UnprovenGroupedCollection {
            return Err(UNPROVEN_GROUP);
        }
        // A projected or copied array can have sparse integer keys even
        // when the outer array is still a dense list.
        let legacy_php_keys = collection.ty.is_php_collection();
        let php_keys = legacy_php_keys
            || self.wp72()
                && collection.write_shape.proven_plain()
                && (collection.ty == Ty::Array
                    || collection.ty == Ty::Map && collection.write_shape.may_have_integer_keys()
                    || collection.write_shape.from_offset);
        let declared = self.declared.clone();
        let mutable_locals = self.mutable_locals.clone();
        let target = node.target.value();
        // Under the existing lowering, parse the pattern before checking
        // group shape, and before parsing the key.
        let existing_pattern = if self.wp72() {
            None
        } else {
            Some(self.pattern(target)?)
        };
        let source = self.raw(node);
        self.loop_header.nonempty = match ungroup(node.expression) {
            Expression::Array(a)
                if a.elements
                    .iter()
                    .all(|e| matches!(e, ArrayElement::Value(_) | ArrayElement::KeyValue(_))) =>
            {
                Some(!a.elements.is_empty())
            }
            Expression::LegacyArray(a)
                if a.elements
                    .iter()
                    .all(|e| matches!(e, ArrayElement::Value(_) | ArrayElement::KeyValue(_))) =>
            {
                Some(!a.elements.is_empty())
            }
            _ => None,
        };
        let group = collection.ty.group_item();
        if group.is_some() && direct(node.target.value()).is_none() {
            return Err(Issue(
                "collection-method",
                "bind one whole collection per iteration before reading its items",
            ));
        }
        let mut element = collection.write_shape.member(None);
        element.from_offset = true;
        let key_name = self
            .wp72()
            .then(|| node.target.key().and_then(direct).map(name))
            .flatten();
        let plain_element = self.wp72()
            && element.proven_plain()
            && (legacy_php_keys || collection.write_shape.proven_plain());
        let direct_value = direct(target).is_some();
        let value = if direct_value || existing_pattern.is_some() {
            let value = match existing_pattern {
                Some(pattern) => pattern,
                None => self.pattern(target)?,
            };
            if direct_value {
                self.bind_path(&value, &format!("{}[]", collection.code));
                self.write_shapes.insert(value.clone(), element);
                let ty = group.unwrap_or_else(|| literal_items(node.expression));
                if ty != Ty::Unknown {
                    self.variables.insert(value.clone(), ty);
                }
            }
            if !self.wp72() || plain_element || key_name.as_deref() == Some(value.as_str()) {
                self.foreach_pattern(
                    &value,
                    &declared,
                    &mutable_locals,
                    source,
                    key_name.as_deref(),
                )
            } else {
                value
            }
        } else if !plain_element {
            self.legacy_destructure_pattern(target, &element)?
        } else if positional_array(node.expression).is_some_and(|rows| {
            rows.iter().all(|row| {
                matches!(row, ArrayElement::Value(row)
                if positional_targets(target, row.value, &[], &mut Vec::new()).is_ok())
            })
        }) {
            let value = self.pattern(target)?;
            for target in computed_targets(self, target, &[])? {
                self.write_shapes
                    .insert(target.var, element.project(&target.keys));
            }
            self.foreach_pattern(
                &value,
                &declared,
                &mutable_locals,
                source,
                key_name.as_deref(),
            )
        } else {
            // PHP binds destructured foreach entries by key; Rust's list
            // pattern requires a packed list in iteration order.
            let targets = computed_targets(self, target, &[])?;
            if !distinct_targets(targets.iter().map(|target| &target.var)) {
                return Err(UNSUPPORTED);
            }
            let row = self.fresh_binding("_oxblade_foreach_row");
            let mut prefixes = BTreeMap::<Vec<String>, String>::new();
            for target in targets {
                let mut expression = row.clone();
                for (i, key) in target.codes.iter().enumerate() {
                    let access = format!("php::destructure_get({expression}, {key})");
                    if i + 1 == target.codes.len() {
                        expression = access;
                    } else {
                        let prefix = target.codes[..=i].to_vec();
                        let name = prefixes.entry(prefix).or_insert_with(|| {
                            let name = format!("{row}_{}", self.loop_header.bindings.len());
                            self.loop_header
                                .bindings
                                .push(format!("let {name} = {access};"));
                            name
                        });
                        expression.clone_from(name);
                    }
                }
                if key_name.as_deref() == Some(target.var.as_str()) {
                    // PHP reads this offset before overwriting the local
                    // with the key. Keep the read and its diagnostics.
                    self.loop_header.bindings.push(format!("{expression};"));
                    continue;
                }
                let var = target.var;
                let mut code = String::new();
                self.store_destructured(
                    &mut code,
                    &var,
                    Ty::Unknown,
                    element.project(&target.keys),
                    &expression,
                );
                self.loop_header.fresh.insert(var);
                self.loop_header.bindings.push(code);
            }
            row
        };
        let pattern = match node.target.key() {
            Some(key) => {
                let key_pattern = self.pattern(key)?;
                if direct(key).is_some() {
                    self.bind_path(&key_pattern, &format!("{}[#]", collection.code));
                    self.write_shapes
                        .insert(key_pattern.clone(), WriteShape::plain());
                    if collection.ty == Ty::List {
                        self.variables.insert(key_pattern.clone(), Ty::Int);
                    }
                }
                let key_pattern =
                    self.foreach_pattern(&key_pattern, &declared, &mutable_locals, source, None);
                if php_keys
                    && direct(key).is_some_and(|key| {
                        plain_element && declared.contains(&name(key)) || body.observes_key(key)
                    })
                {
                    return Ok(format!(
                        "[{key_pattern}, {value}] in php::collection_entries({})",
                        collection.code
                    ));
                }
                format!("({key_pattern}, {value})")
            }
            None => value,
        };
        Ok(format!("{pattern} in {}", collection.code))
    }

    fn foreach_pattern(
        &mut self,
        pattern: &str,
        declared: &BTreeSet<String>,
        mutable_locals: &BTreeSet<String>,
        source: &str,
        overwritten_by_key: Option<&str>,
    ) -> String {
        // PHP binds the value (including destructuring) before the key. If
        // both write the same local, only the key is visible to the body.
        let mut bind = |var: &str| {
            if overwritten_by_key == Some(var) {
                "_".into()
            } else {
                self.foreach_binding(var, declared, mutable_locals, source)
            }
        };
        let mut rewritten = String::new();
        let mut start = 0;
        for (i, ch) in pattern
            .char_indices()
            .filter(|(_, ch)| matches!(ch, '[' | ']' | ',' | ' '))
        {
            if i > start {
                rewritten.push_str(&bind(&pattern[start..i]));
            }
            rewritten.push(ch);
            start = i + ch.len_utf8();
        }
        if start < pattern.len() {
            rewritten.push_str(&bind(&pattern[start..]));
        }
        rewritten
    }

    fn foreach_binding(
        &mut self,
        var: &str,
        declared: &BTreeSet<String>,
        mutable_locals: &BTreeSet<String>,
        source: &str,
    ) -> String {
        if var == "_" {
            return var.into();
        }
        self.write_counter(var);
        self.loop_header.fresh.insert(var.into());
        self.locals.insert(var.into());
        self.unset.remove(var);
        self.literal_strings.remove(var);
        let existed = declared.contains(var);
        let was_mutable = mutable_locals.contains(var);
        if !existed && !self.widening.borrow().flexible.contains(var) {
            return var.into();
        }
        let mut captured = format!("_oxblade_foreach_{var}");
        while source.contains(captured.trim_start_matches('_'))
            || self.config.types.contains_key(&captured)
        {
            captured.push('_');
        }
        let mut widening = self.widening.borrow_mut();
        if widening.flexible.insert(var.into()) {
            widening.revision += 1;
        }
        drop(widening);
        let binding = if existed {
            if was_mutable {
                self.mutable_locals.insert(var.into());
            }
            format!("{};", self.store_local(var, &captured))
        } else {
            self.mutable_locals.insert(var.into());
            format!("let mut {var}: Any = {captured};")
        };
        self.loop_header.bindings.push(binding);
        captured
    }

    pub(crate) fn for_loop(&mut self, node: &For<'_>, offset: usize) -> Result<String> {
        let invalid = || {
            Issue(
                "php-raw",
                "express the loop with a Rust range or rewrite the control flow manually. Its PHP bounds or step cannot be inferred",
            )
        };
        let (
            Some(Expression::Assignment(init)),
            Some(test @ Expression::Binary(condition)),
            Some(increment),
        ) = (
            node.initializations.first().copied(),
            node.conditions.first().copied(),
            node.increments.first().copied(),
        )
        else {
            return Err(invalid());
        };
        if node.initializations.len() != 1
            || node.conditions.len() != 1
            || node.increments.len() != 1
            || !init.operator.is_assign()
        {
            return Err(invalid());
        }
        let variable = direct(init.lhs).ok_or_else(invalid)?;
        if direct(condition.lhs) != Some(variable) {
            return Err(invalid());
        }
        let step = match increment {
            Expression::UnaryPostfix(u) if direct(u.operand) == Some(variable) => {
                match u.operator {
                    UnaryPostfixOperator::PostIncrement(_) => 1,
                    UnaryPostfixOperator::PostDecrement(_) => -1,
                }
            }
            Expression::UnaryPrefix(u) if direct(u.operand) == Some(variable) => match u.operator {
                UnaryPrefixOperator::PreIncrement(_) => 1,
                UnaryPrefixOperator::PreDecrement(_) => -1,
                _ => return Err(invalid()),
            },
            Expression::Assignment(a) if direct(a.lhs) == Some(variable) => {
                let v = self
                    .expr(a.rhs)?
                    .code
                    .parse::<i64>()
                    .map_err(|_| invalid())?;
                match a.operator {
                    AssignmentOperator::Addition(_) => v,
                    AssignmentOperator::Subtraction(_) => v.checked_neg().ok_or_else(invalid)?,
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        };
        let start = self.expr(init.rhs)?;
        let end = self.expr(condition.rhs)?;
        if start.ty != Ty::Int {
            return Err(Issue(
                "php-raw",
                "declare the initial counter as int in [types] or precompute it. PHP can keep a string or float counter; a Rust range yields integers",
            ));
        }
        let end = match end.ty {
            Ty::Int | Ty::String => end,
            Ty::Unknown | Ty::PhpValue | Ty::Number => {
                self.warn(format!(
                    "Verify that {} is numeric and does not change during the for-loop.",
                    end.code
                ));
                Value::new(format!("php::numeric_bound({})", end.code), Ty::PhpValue).at(90)
            }
            _ => return Err(invalid()),
        };
        let variable = name(variable);
        let range = match (&condition.operator, step) {
            (BinaryOperator::LessThan(_), 1..) => format!("{}..{}", start.wrap(16), end.wrap(16)),
            (BinaryOperator::LessThanOrEqual(_), 1..) => {
                format!("{}..={}", start.wrap(16), end.wrap(16))
            }
            (BinaryOperator::GreaterThan(_), ..=-1) => {
                if end.code.parse::<i64>().is_ok_and(|value| value < i64::MAX) {
                    format!("(({}) + 1..={}).rev()", end.wrap(16), start.wrap(16))
                } else {
                    format!("php::descending_range({}, {})", start.code, end.code)
                }
            }
            (BinaryOperator::GreaterThanOrEqual(_), ..=-1) => {
                format!("({}..={}).rev()", end.wrap(16), start.wrap(16))
            }
            _ => return Err(invalid()),
        };
        if self.wp72()
            && self.declared.contains(&variable)
            && !self.widening.borrow().legacy_for.contains(&offset)
        {
            self.loop_header.for_counter = Some(variable.clone());
            {
                let mut widening = self.widening.borrow_mut();
                if widening.flexible.insert(variable.clone()) {
                    widening.revision += 1;
                }
                // A nested for can write an enclosing range's fixed binding.
                // Re-lower that range with real counter storage on the next pass.
                if self.shadowed.contains(&variable) && widening.hoisted.insert(variable.clone()) {
                    widening.revision += 1;
                }
            }
            let init = self.assignment(init, self.nested_scope)?;
            let first = self.fresh_binding(&format!("_oxblade_for_first_{offset}"));
            let entry = self.scope();
            self.widen_loop_types(offset);
            let counter = self.expr(condition.lhs)?;
            let numeric = counter.ty.is_numeric();
            let update = match (numeric, increment) {
                (false, Expression::UnaryPostfix(_) | Expression::UnaryPrefix(_)) => {
                    let helper = if step > 0 { "inc" } else { "dec" };
                    format!("php::{helper}({})", counter.code)
                }
                _ => format!("php::add({}, {step})", counter.code),
            };
            let advance = self.store_local(&variable, &update);
            let condition = if numeric {
                self.loop_condition(test)
            } else {
                // A mutated counter can become a nonnumeric string. PHP
                // compares it lexically instead of requiring a numeric bound.
                self.expr(test).map(|test| self.truth(test))
            };
            self.restore(entry);
            let condition = condition?;
            self.loop_header.for_init = Some(format!("{init}; let mut {first} = true;"));
            // Advance on retest, not at the bottom of the body: continue
            // advances the counter, while break leaves it at its current value.
            return Ok(format!(
                "if true {{ if {first} {{ {first} = false; }} else {{ {advance}; }} {condition} }} else {{ false }}"
            ));
        }
        let step = step.unsigned_abs();
        let range = if step == 1 {
            range
        } else {
            format!("({range}).step_by({step})")
        };
        if self.wp72() {
            self.locals.insert(variable.clone());
        }
        self.loop_header.fresh.insert(variable.clone());
        self.shadowed.insert(variable.clone());
        self.variables.insert(variable.clone(), Ty::Int);
        self.declared.insert(variable.clone());
        self.mutable_locals.remove(&variable);
        self.literal_strings.remove(&variable);
        Ok(format!("{variable} in {range}"))
    }

    fn pattern(&mut self, expr: &Expression<'_>) -> Result<String> {
        match expr {
            Expression::Variable(Variable::Direct(v)) => {
                let n = name(bytes(v.name)?);
                self.variables.insert(n.clone(), Ty::Unknown);
                self.write_shapes.remove(&n);
                self.legacy_patterns.insert(n.clone());
                self.declared.insert(n.clone());
                self.mutable_locals.remove(&n);
                self.literal_strings.remove(&n);
                Ok(n)
            }
            Expression::Array(a) => self.pattern_list(a.elements.iter()),
            Expression::List(a) => self.pattern_list(a.elements.iter()),
            Expression::UnaryPrefix(u)
                if matches!(u.operator, UnaryPrefixOperator::Reference(_)) =>
            {
                Err(Issue(
                    "php-raw",
                    "perform the mutation in application code and pass the resulting iterable. Template loop bindings cannot preserve PHP references",
                ))
            }
            _ => Err(UNSUPPORTED),
        }
    }

    fn pattern_list<'a>(
        &mut self,
        elements: impl Iterator<Item = &'a ArrayElement<'a>>,
    ) -> Result<String> {
        let patterns = elements
            .map(|element| match element {
                ArrayElement::Value(v) => self.pattern(v.value),
                ArrayElement::Missing(_) => Ok("_".into()),
                _ => Err(UNSUPPORTED),
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(format!("[{}]", patterns.join(", ")))
    }

    fn write_target(
        &mut self,
        expr: &Expression<'_>,
        setup: &mut String,
        empty_array: &str,
    ) -> Result<Value> {
        if let Expression::ArrayAccess(a) = ungroup(expr) {
            let base = self.write_target(a.array, setup, "{}")?;
            let key = self.expr(a.index)?;
            return self.write_index(&base, &key);
        }
        let value = self.expr(expr)?;
        if self.wp72()
            && let Some(raw) = direct(expr)
        {
            let var = name(raw);
            if self.uses_local_slot(&var) {
                let slot = Self::local_slot(&var);
                if self.unset.remove(&var) {
                    // Materialize the fallback where it can be written. A
                    // conditional expression is a read, not a mutable place.
                    *setup =
                        format!("if {slot}.is_empty() {{ {slot} = [{var} ?? {empty_array}]; }} ");
                }
                self.locals.insert(var.clone());
                let ty = self.variables.get(&var).copied().unwrap_or(Ty::Unknown);
                return Ok(Value::new(format!("{slot}[0]"), ty));
            }
        }
        Ok(value)
    }

    fn write_index(&self, base: &Value, key: &Value) -> Result<Value> {
        if base.ty == Ty::String {
            return Err(Issue(
                "string-offset",
                "perform the PHP byte assignment in the view model. Oxblade strings do not support index writes",
            ));
        }
        Ok(self.typed(format!("{}[{}]", base.wrap(90), key.code), Ty::Unknown))
    }

    fn write_counter(&self, var: &str) {
        if self.wp72() && self.shadowed.contains(var) {
            let mut widening = self.widening.borrow_mut();
            if widening.hoisted.insert(var.to_owned()) {
                widening.revision += 1;
            }
        }
    }

    fn assign_type(&mut self, var: &str, ty: Ty) {
        self.locals.insert(var.to_owned());
        self.unset.remove(var);
        self.write_shapes.remove(var);
        self.literal_strings.remove(var);
        let before = self
            .variables
            .insert(var.to_owned(), ty)
            .unwrap_or(Ty::Unknown);
        if self.declared.contains(var)
            && before != ty
            && (before.is_numeric()
                || ty.is_numeric()
                || self.wp72() && (before == Ty::None || ty == Ty::None))
        {
            let mut widening = self.widening.borrow_mut();
            if widening.flexible.insert(var.to_owned()) {
                widening.revision += 1;
            }
        }
    }

    pub(crate) fn active_for_counters(&self) -> impl Iterator<Item = (usize, &str)> {
        self.controls
            .iter()
            .rev()
            .filter_map(|control| Some((control.offset, control.for_counter.as_deref()?)))
            .chain(
                self.outer_for_counters
                    .iter()
                    .map(|(offset, name)| (*offset, name.as_str())),
            )
    }

    pub(crate) fn assignment(&mut self, a: &Assignment<'_>, nested: bool) -> Result<String> {
        let value = self.expr(a.rhs)?;
        if let Some(raw) = direct(a.lhs) {
            let var = name(raw);
            self.write_counter(&var);
            let assign = a.operator.is_assign();
            if self.wp72()
                && !value.write_shape.proven_plain()
                && let Some((offset, _)) = self
                    .active_for_counters()
                    .find(|(_, counter)| *counter == var)
            {
                let mut widening = self.widening.borrow_mut();
                if widening.legacy_for.insert(offset) {
                    widening.revision += 1;
                }
            }
            if assign {
                self.assign_type(&var, value.ty);
                self.write_shapes
                    .insert(var.clone(), value.write_shape.clone());
                if !self.mutable.contains(&var)
                    && let Some(text) = literal_string(ungroup(a.rhs))
                {
                    self.literal_strings.insert(var.clone(), text.to_owned());
                }
                if self.uses_local_slot(&var) {
                    return Ok(self.store_local(&var, &value.code));
                }
            }
            if assign && self.declared.insert(var.clone()) {
                let is_mutable =
                    self.mutable.contains(&var) || self.widening.borrow().flexible.contains(&var);
                if is_mutable {
                    self.mutable_locals.insert(var.clone());
                } else {
                    self.mutable_locals.remove(&var);
                }
                let mutability = if is_mutable { "mut " } else { "" };
                let annotation = if self.widening.borrow().flexible.contains(&var) {
                    ": Any"
                } else {
                    ""
                };
                return Ok(format!(
                    "let {mutability}{var}{annotation} = {}",
                    value.code
                ));
            }
            if matches!(a.operator, AssignmentOperator::Concat(_)) {
                if !self.declared.contains(&var)
                    || !self.mutable_locals.contains(&var)
                    || self.unset.contains(&var)
                {
                    return Err(UNSUPPORTED);
                }
                let left = self.expr(a.lhs)?;
                if left.may_be_collection_object() || value.may_be_collection_object() {
                    return Err(COLLECTION_OBJECT);
                }
                if left.ty.is_collection() || value.ty.is_collection() {
                    return Err(UNSUPPORTED);
                }
                let before = left.ty;
                let slot = self.uses_local_slot(&var);
                let code = if left.ty == Ty::String && value.ty == Ty::String {
                    if !slot && !self.widening.borrow().flexible.contains(&var) {
                        format!("{var} += {}", value.code)
                    } else {
                        self.store_local(&var, &format!("{} + {}", left.wrap(51), value.wrap(51)))
                    }
                } else {
                    let lhs = if matches!(left.ty, Ty::Int | Ty::String) {
                        left.code
                    } else {
                        self.php_string(left)
                    };
                    let rhs = if matches!(value.ty, Ty::Int | Ty::String) {
                        value.code
                    } else {
                        self.php_string(value)
                    };
                    self.store_local(&var, &format!("format('{{}}{{}}', {lhs}, {rhs})"))
                };
                self.assign_type(&var, Ty::String);
                if before != Ty::String {
                    self.flexible_binding(&var);
                }
                let mut shape = WriteShape::plain();
                shape.non_ascii = true;
                self.write_shapes.insert(var, shape);
                return Ok(code);
            }
            if matches!(a.operator, AssignmentOperator::Coalesce(_)) {
                let declared = self.declared.contains(&var);
                if declared {
                    if !self.mutable_locals.contains(&var) {
                        return Err(UNSUPPORTED);
                    }
                } else if nested || self.widening.borrow().legacy_escapes.contains(&var) {
                    return Err(UNSUPPORTED);
                }
                let current = self.optional_expr(a.lhs)?;
                if (current.may_be_collection_object() || value.may_be_collection_object())
                    && !(current.ty.is_php_collection() && value.ty.is_php_collection())
                {
                    return Err(COLLECTION_OBJECT);
                }
                let ty = if current.ty == Ty::None {
                    value.ty
                } else {
                    branch(current.ty, value.ty)
                };
                let shape = current.write_shape.join(&value.write_shape);
                let rhs = format!("{} ?? {}", current.wrap(21), value.wrap(20));
                let before = self.variables.get(&var).copied().unwrap_or(Ty::Unknown);
                if self.uses_local_slot(&var) {
                    self.assign_type(&var, ty);
                    self.write_shapes.insert(var.clone(), shape);
                    return Ok(self.store_local(&var, &rhs));
                }
                if !declared {
                    self.declared.insert(var.clone());
                    self.assign_type(&var, ty);
                    self.write_shapes.insert(var.clone(), shape);
                    let is_mutable = self.mutable.contains(&var)
                        || self.widening.borrow().flexible.contains(&var);
                    if is_mutable {
                        self.mutable_locals.insert(var.clone());
                    } else {
                        self.mutable_locals.remove(&var);
                    }
                    let mutability = if is_mutable { "mut " } else { "" };
                    let annotation = if self.widening.borrow().flexible.contains(&var) {
                        ": Any"
                    } else {
                        ""
                    };
                    return Ok(format!("let {mutability}{var}{annotation} = {rhs}"));
                }
                self.assign_type(&var, ty);
                if before != ty {
                    self.flexible_binding(&var);
                }
                self.write_shapes.insert(var.clone(), shape);
                return Ok(self.store_local(&var, &rhs));
            }
            if !self.declared.contains(&var) {
                self.warn(format!(
                    "Verify that {var} is a mutable local binding before assignment."
                ));
            }
            let operator = assignment_operator(&a.operator)?;
            let slot = self.uses_local_slot(&var);
            let current = if slot {
                self.expr(a.lhs)?.code
            } else {
                var.clone()
            };
            let left = self.variables.get(&var).copied().unwrap_or(Ty::Unknown);
            let right = value.ty;
            if (((left.needs_php_number() || right.needs_php_number())
                && !left.is_collection()
                && !right.is_collection())
                || operator == "/="
                || (left.is_numeric() && right.is_numeric() && left != right)
                || (operator == "%=" && (left == Ty::Float || right == Ty::Float)))
                && let Some(helper) = match operator {
                    "+=" => Some("add"),
                    "-=" => Some("sub"),
                    "*=" => Some("mul"),
                    "/=" => Some("div"),
                    "%=" => Some("rem"),
                    _ => None,
                }
            {
                let code = format!("php::{helper}({current}, {})", value.code);
                if operator == "%=" {
                    self.assign_type(&var, Ty::Int);
                    return Ok(self.store_local(&var, &code));
                }
                if left == Ty::Float || right == Ty::Float {
                    self.assign_type(&var, Ty::Float);
                    return Ok(self.store_local(&var, &format!("php::floatval({code})")));
                }
                self.assign_type(&var, Ty::Number);
                return Ok(self.store_local(&var, &code));
            }
            if slot {
                self.assign_type(&var, left);
                let op = operator.trim_end_matches('=');
                return Ok(self.store_local(&var, &format!("{current} {op} {}", value.code)));
            }
            return Ok(format!("{var} {operator} {}", value.code));
        }
        if !a.operator.is_assign() {
            return Err(UNSUPPORTED);
        }
        let target = if self.wp72() { ungroup(a.lhs) } else { a.lhs };
        match target {
            Expression::ArrayAccess(_) if self.wp72() => {
                self.php_array_write(a.lhs, false, a.rhs, &value)
            }
            Expression::ArrayAccess(access) => {
                let base = self.write_target(access.array, &mut String::new(), "{}")?;
                let key = self.expr(access.index)?;
                self.native_index_assignment(&base, &key, &value)
            }
            Expression::ArrayAppend(append) => {
                if !self.wp72()
                    || direct(append.array).is_some_and(|raw| {
                        let var = name(raw);
                        self.declared.contains(&var)
                            && self.variables.get(&var) == Some(&Ty::List)
                            && self
                                .write_shapes
                                .get(&var)
                                .is_some_and(|shape| shape.plain_value && !shape.caller)
                    })
                {
                    let mut setup = String::new();
                    let list = self.write_target(append.array, &mut setup, "[]")?;
                    if self.wp72()
                        && let Some(raw) = direct(append.array)
                    {
                        let var = name(raw);
                        let mut shape = self.write_shapes.get(&var).cloned().unwrap_or_default();
                        shape.set_member(None, value.write_shape.clone());
                        self.write_shapes.insert(var, shape);
                    }
                    return Ok(with_write_setup(
                        &setup,
                        format!("{}.push({})", list.wrap(90), value.code),
                    ));
                }
                self.php_array_write(append.array, true, a.rhs, &value)
            }
            Expression::List(_) | Expression::Array(_) if self.wp72() => {
                self.destructure(a, &value)
            }
            Expression::List(_) | Expression::Array(_) => {
                let binding = self.pattern(target)?;
                Ok(format!("let {binding} = {}", value.code))
            }
            _ => Err(UNSUPPORTED),
        }
    }

    fn destructure(&mut self, a: &Assignment<'_>, value: &Value) -> Result<String> {
        let issue = || {
            Issue(
                "php-raw",
                "destructure distinct locals from a proven array source or expand the PHP assignment manually",
            )
        };
        if !value.write_shape.proven_plain() {
            let binding = self.legacy_destructure_pattern(a.lhs, &value.write_shape)?;
            return Ok(format!("let {binding} = {}", value.code));
        }
        let captured = self.fresh_binding("_oxblade_destructure");
        let mut code = format!("if true {{ let {captured} = {}; ", value.code);
        let mut literal = Vec::new();
        if positional_targets(a.lhs, a.rhs, &[], &mut literal).is_ok() {
            if !distinct_targets(literal.iter().map(|(var, _, _)| var)) {
                return Err(issue());
            }
            // Capture and translate the whole RHS before updating any target.
            let sources = literal
                .iter()
                .map(|(_, _, source)| self.expr(source))
                .collect::<Result<Vec<_>>>()?;
            for ((var, path, _), source) in literal.into_iter().zip(sources) {
                self.store_destructured(
                    &mut code,
                    &var,
                    source.ty,
                    source.write_shape,
                    &format!("{captured}{path}"),
                );
            }
        } else if computed_destructure_source(a.lhs, a.rhs, value) {
            let targets = computed_targets(self, a.lhs, &[])?;
            if !distinct_targets(targets.iter().map(|target| &target.var)) {
                return Err(issue());
            }
            let mut prefixes = BTreeMap::<Vec<String>, String>::new();
            for target in targets {
                let mut receiver = captured.clone();
                for (i, key) in target.codes.iter().enumerate() {
                    let expression = format!("php::destructure_get({receiver}, {key})");
                    if i + 1 == target.codes.len() {
                        self.store_destructured(
                            &mut code,
                            &target.var,
                            Ty::Unknown,
                            value.write_shape.project(&target.keys),
                            &expression,
                        );
                    } else {
                        let prefix = target.codes[..=i].to_vec();
                        let next = prefixes.entry(prefix).or_insert_with(|| {
                            let name =
                                self.fresh_binding(&format!("{captured}_{i}_{}", code.len()));
                            code.push_str(&format!("let {name} = {expression}; "));
                            name
                        });
                        receiver.clone_from(next);
                    }
                }
            }
        } else {
            if destructuring_reuses_local(a.lhs, &self.declared)
                || positional_array(a.rhs).is_some()
                || !self.controls.is_empty()
                || self.blade_jumps.is_some()
            {
                return Err(issue());
            }
            return Ok(format!(
                "let {} = {}",
                self.pattern(ungroup(a.lhs))?,
                value.code
            ));
        }
        code.push('}');
        Ok(code)
    }

    fn legacy_destructure_pattern(
        &mut self,
        target: &Expression<'_>,
        shape: &WriteShape,
    ) -> Result<String> {
        let pattern = self.pattern(ungroup(target))?;
        // Keep v0.3.3's positional binding, but don't lose the provenance
        // used by subsequent write guards.
        for binding in computed_targets(self, target, &[])? {
            self.write_shapes
                .insert(binding.var, shape.project(&binding.keys));
        }
        Ok(pattern)
    }

    fn store_destructured(
        &mut self,
        code: &mut String,
        var: &str,
        ty: Ty,
        shape: WriteShape,
        expression: &str,
    ) {
        self.legacy_patterns.insert(var.to_owned());
        self.write_counter(var);
        if !self.declared.contains(var) {
            let mut widening = self.widening.borrow_mut();
            if widening.hoisted.insert(var.to_owned()) {
                widening.revision += 1;
            }
        }
        self.assign_type(var, ty);
        self.write_shapes.insert(var.to_owned(), shape);
        self.flexible_binding(var);
        code.push_str(&self.store_local(var, expression));
        code.push_str("; ");
    }

    fn flexible_binding(&self, var: &str) {
        let mut widening = self.widening.borrow_mut();
        if widening.flexible.insert(var.into()) {
            widening.revision += 1;
        }
    }

    // Keep v0.3.3's native assignment for caller-derived values. A
    // slot, a coalesced root or array_set would make an unsupported
    // write appear to succeed on a copy of a shared PHP object (#122).
    fn legacy_write_root(&mut self, var: &str) -> Result<(Value, String)> {
        let setup = if self.legacy_patterns.contains(var) {
            // Keep the old read-only binding even when PHP's binding
            // lifetime now requires a mutable local or a view-wide slot.
            let value = self.local_value(var.into(), false)?;
            format!("let {var} = {}; ", value.code)
        } else {
            String::new()
        };
        Ok((Value::new(var, self.binding_type(var)), setup))
    }

    fn native_index_assignment(&self, base: &Value, key: &Value, value: &Value) -> Result<String> {
        if base.ty == Ty::Map && key.ty == Ty::String {
            // PHP associative writes can add a key to an inferred record.
            return Ok(format!(
                "{}.insert({}, {})",
                base.wrap(90),
                key.code,
                value.code
            ));
        }
        let target = self.write_index(base, key)?;
        Ok(format!("{} = {}", target.code, value.code))
    }

    fn legacy_offset_write(
        &mut self,
        var: &str,
        keys: &[Value],
        append: bool,
        value: &Value,
    ) -> Result<String> {
        let (mut base, setup) = self.legacy_write_root(var)?;
        for (i, key) in keys.iter().rev().enumerate() {
            if !append && i + 1 == keys.len() {
                let write = self.native_index_assignment(&base, key, value)?;
                return Ok(with_write_setup(&setup, write));
            }
            base = self.write_index(&base, key)?;
        }
        let write = format!("{}.push({})", base.wrap(90), value.code);
        Ok(with_write_setup(&setup, write))
    }

    fn offset_path(&mut self, target: &Expression<'_>) -> Result<OffsetPath> {
        let mut keys = Vec::new();
        let mut path = Vec::new();
        let mut root = target;
        while let Expression::ArrayAccess(access) = ungroup(root) {
            let key = self.expr(access.index)?;
            path.push(write_key(access.index, &key));
            keys.push(key);
            root = access.array;
        }
        path.reverse();
        let Some(raw) = direct(root) else {
            return Err(UNSUPPORTED);
        };
        Ok(OffsetPath {
            root: name(raw),
            keys,
            path,
        })
    }

    fn php_array_write(
        &mut self,
        target: &Expression<'_>,
        append: bool,
        rhs: &Expression<'_>,
        value: &Value,
    ) -> Result<String> {
        let OffsetPath {
            root: var,
            keys,
            mut path,
        } = self.offset_path(target)?;
        let mut receiver = self.binding_shape(&var);
        let receiver_depth = if append {
            path.len()
        } else {
            path.len().saturating_sub(1)
        };
        let object_write = || {
            Issue(
                "collection-method",
                "prove the offset receiver is a plain value or perform the mutation in the view model. Oxblade cannot preserve PHP object handle mutation",
            )
        };
        for key in &path[..receiver_depth] {
            if receiver.caller {
                return self.legacy_offset_write(&var, &keys, append, value);
            }
            if !receiver.plain_value {
                return Err(object_write());
            }
            receiver = receiver.member(key.as_deref());
        }
        if receiver.caller {
            return self.legacy_offset_write(&var, &keys, append, value);
        }
        if !receiver.plain_value
            || (receiver_depth != 0 || receiver.from_offset) && !receiver.is_plain()
        {
            return Err(object_write());
        }
        let array = self.local_value(var.clone(), true)?;
        if array.ty == Ty::String || receiver.non_ascii {
            return Err(Issue(
                "string-offset",
                "perform the PHP byte assignment in the view model. Oxblade strings do not support general index writes",
            ));
        }
        // A literal named key cannot write a PHP string offset. Numeric
        // strings (even with a sign or trailing text) can, so keep the
        // byte-write guard whenever we cannot rule out a string offset.
        let named_key = match ungroup(target) {
            Expression::ArrayAccess(access) => literal_string(ungroup(access.index))
                .and_then(|key| key.as_bytes().first())
                .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_'),
            _ => false,
        };
        if !append
            && (keys.len() > 1 || receiver.from_offset)
            && !named_key
            && !receiver.array_or_empty
        {
            let one_ascii_byte = value.code.parse::<u8>().is_ok_and(|digit| digit < 10)
                || literal_string(ungroup(rhs))
                    .is_some_and(|text| text.len() == 1 && text.is_ascii());
            if !one_ascii_byte || !keys.first().is_some_and(|key| key.ty == Ty::Int) {
                return Err(Issue(
                    "string-offset",
                    "prove the nested receiver is an array or use a literal ASCII byte at an integer offset",
                ));
            }
        }
        if !value.write_shape.proven_plain() || receiver_depth == 0 && !receiver.proven_plain() {
            // Moving a handle into newly created PHP storage can expose
            // it to generic scalar/array consumers. Retain the native
            // assignment and still record what later writes may touch.
            let write = self.legacy_offset_write(&var, &keys, append, value)?;
            let mut shape = self.binding_shape(&var);
            if append {
                path.push(None);
            }
            shape.write(&path, value.write_shape.clone());
            self.write_shapes.insert(var, shape);
            return Ok(write);
        }
        if keys.iter().any(|key| key.ty.is_collection()) {
            return Err(UNSUPPORTED);
        }
        if !self.declared.contains(&var) {
            let mut widening = self.widening.borrow_mut();
            if widening.hoisted.insert(var.clone()) {
                widening.revision += 1;
            }
        }
        // Index zero never makes an existing list sparse, even if it is
        // empty. Retain the list proof for downstream list-only functions.
        let ty = if array.ty == Ty::List
            && (keys
                .last()
                .is_some_and(|key| key.ty == Ty::Int && key.code == "0")
                || append && keys.is_empty())
        {
            Ty::List
        } else {
            Ty::Array
        };
        let keys = keys
            .into_iter()
            .rev()
            .map(|key| key.code)
            .collect::<Vec<_>>();
        let helper = if append { "array_append" } else { "array_set" };
        let result = format!(
            "php::{helper}({} ?? None, [{}], {})",
            array.wrap(21),
            keys.join(", "),
            value.code,
        );
        let mut shape = array.write_shape;
        if append {
            path.push(None);
        }
        shape.write(&path, value.write_shape.clone());
        self.assign_type(&var, ty);
        self.write_shapes.insert(var.clone(), shape);
        self.flexible_binding(&var);
        Ok(self.store_local(&var, &result))
    }

    fn increment(&mut self, operand: &Expression<'_>, increment: bool) -> Result<String> {
        if let Some(raw) = direct(operand) {
            let target = self.expr(operand)?;
            let var = name(raw);
            self.write_counter(&var);
            if self.uses_local_slot(&var) {
                let value = match (self.wp72(), increment) {
                    (true, true) => format!("php::inc({})", target.code),
                    (true, false) => format!("php::dec({})", target.code),
                    (false, true) => format!("php::add({}, 1)", target.code),
                    (false, false) => format!("php::sub({}, 1)", target.code),
                };
                self.assign_type(&var, target.ty);
                return Ok(self.store_local(&var, &value));
            }
            if target.ty == Ty::Number {
                let helper = if increment { "add" } else { "sub" };
                return Ok(format!("{0} = php::{helper}({0}, 1)", target.code));
            }
        }
        if self.wp72()
            && matches!(ungroup(operand), Expression::ArrayAccess(_))
            && let Ok(OffsetPath { root, keys, path }) = self.offset_path(operand)
        {
            let mut receiver = self.binding_shape(&root);
            let caller = path[..path.len() - 1].iter().any(|key| {
                let caller = receiver.caller;
                receiver = receiver.member(key.as_deref());
                caller
            }) || receiver.caller;
            if caller {
                let (mut base, setup) = self.legacy_write_root(&root)?;
                for key in keys.iter().rev() {
                    base = self.write_index(&base, key)?;
                }
                let op = if increment { "+=" } else { "-=" };
                return Ok(with_write_setup(&setup, format!("{} {op} 1", base.code)));
            }
        }
        let mut setup = String::new();
        let target = self.write_target(operand, &mut setup, "{}")?;
        let operator = if increment { "+=" } else { "-=" };
        let one = if target.ty == Ty::Float { "1.0" } else { "1" };
        Ok(with_write_setup(
            &setup,
            format!("{} {operator} {one}", target.code),
        ))
    }

    pub(crate) fn statement(&mut self, stmt: &Statement<'_>, depth: usize) -> Result<String> {
        let code = match stmt {
            Statement::Expression(e) => {
                let code = match e.expression {
                    Expression::Assignment(a) => {
                        self.assignment(a, self.nested_scope || depth > 1)?
                    }
                    Expression::UnaryPostfix(u) => self.increment(
                        u.operand,
                        matches!(u.operator, UnaryPostfixOperator::PostIncrement(_)),
                    )?,
                    Expression::UnaryPrefix(u)
                        if matches!(
                            u.operator,
                            UnaryPrefixOperator::PreIncrement(_)
                                | UnaryPrefixOperator::PreDecrement(_)
                        ) =>
                    {
                        self.increment(
                            u.operand,
                            matches!(u.operator, UnaryPrefixOperator::PreIncrement(_)),
                        )?
                    }
                    expr => self.expr(expr)?.code,
                };
                format!("{code};")
            }
            Statement::Foreach(node) => {
                let state = self.scope();
                let header = self.foreach(node, LoopBody::Php(self.raw(&node.body)))?;
                self.php_loop(
                    state,
                    node,
                    node.body.statements(),
                    depth,
                    format!("for {header}"),
                )?
            }
            Statement::For(node) => {
                let before = self.scope();
                let header = self.for_loop(node, self.statement_offset(node))?;
                let (state, keyword) = if self.loop_header.for_init.is_some() {
                    (self.scope(), "while")
                } else {
                    (before, "for")
                };
                self.php_loop(
                    state,
                    node,
                    node.body.statements(),
                    depth,
                    format!("{keyword} {header}"),
                )?
            }
            Statement::While(node) => {
                let state = self.scope();
                self.widen_loop_types(self.statement_offset(node));
                let condition = self.loop_condition(node.condition)?;
                self.php_loop(
                    state,
                    node,
                    node.body.statements(),
                    depth,
                    format!("while {condition}"),
                )?
            }
            Statement::If(node) => self.if_statement(node, depth)?,
            Statement::Block(b) => {
                let (code, exit) = self.translated_body(b.statements.as_slice(), depth)?;
                if let Some(edge) = exit.edge() {
                    self.join_paths(&[edge], false);
                } else {
                    self.reachable = false;
                }
                format!("if true {code}")
            }
            Statement::Continue(c) => self.php_jump(Jump::Continue, c.level)?,
            Statement::Break(b) => self.php_jump(Jump::Break, b.level)?,
            Statement::Echo(_) | Statement::EchoTag(_) => return Err(IO),
            Statement::Noop(_) => String::new(),
            _ => return Err(UNSUPPORTED),
        };
        Ok(code)
    }

    pub(crate) fn statement_offset(&self, node: &impl HasSpan) -> usize {
        self.origin + (node.span().start.offset as usize).saturating_sub(6)
    }

    pub(crate) fn jump_flag(&self, offset: usize, to_blade: bool) -> String {
        let kind = if to_blade { "blade_jump" } else { "jump" };
        let mut flag = format!("_oxblade_{kind}_{offset}");
        while self.source.contains(flag.trim_start_matches('_'))
            || self.config.types.contains_key(&flag)
        {
            flag.push('_');
        }
        flag
    }

    fn php_jump(&mut self, jump: Jump, level: Option<&Expression<'_>>) -> Result<String> {
        let explicit = level.is_some();
        let level = match level {
            Some(expr) if matches!(ungroup(expr), Expression::Literal(Literal::Integer(_))) => self
                .expr(expr)?
                .code
                .parse()
                .ok()
                .filter(|level| *level > 0)
                .ok_or(UNSUPPORTED)?,
            Some(_) => return Err(UNSUPPORTED),
            None => 1,
        };
        let code_depth = self.controls.len();
        if self.wp72() && (explicit || level > code_depth) {
            let entry_shapes = code_depth
                .checked_sub(level)
                .and_then(|target| self.controls.get(target))
                .map_or(&self.php_entry_shapes, |control| &control.entry_shapes);
            if self.write_shapes.iter().any(|(var, shape)| {
                !shape.proven_plain()
                    && entry_shapes.get(var) != Some(shape)
                    // An implicit continue does not export the locals
                    // declared within that iteration.
                    && (explicit || jump != Jump::Continue || entry_shapes.contains_key(var))
            }) {
                // v0.3.3 could not lower this jump. Do not expose a
                // template-created or caller-owned object at its new exit.
                return Err(UNSUPPORTED);
            }
        }
        if level > code_depth {
            let depth = level - code_depth;
            let state = self.reachable.then(|| self.scope());
            let bridge = self
                .blade_jumps
                .as_mut()
                .filter(|bridge| depth <= bridge.depth)
                .ok_or(UNSUPPORTED)?;
            bridge.routes.insert((jump, depth));
            if let Some(state) = state {
                bridge.edges.push((jump, depth, state));
            }
            self.reachable = false;
            for control in &mut self.controls {
                control.exits_to_blade = true;
            }
            return Ok(format!(
                "{} = {}; break;",
                bridge.flag,
                jump.selector(depth)
            ));
        }
        let target = self.jump(jump, level, false).ok_or(UNSUPPORTED)?;
        if level == 1 {
            return Ok(format!("{};", jump.keyword()));
        }
        let value = match jump {
            Jump::Break => 1,
            Jump::Continue => 2,
        };
        let offset = self.controls[target].offset;
        self.controls[target].numbered = true;
        for control in &mut self.controls[target + 1..] {
            control.outer_jumps.insert(offset);
        }
        let flag = self.jump_flag(offset, false);
        Ok(format!("{flag} = {value}; break;"))
    }

    fn php_loop(
        &mut self,
        state: Scope,
        node: &impl HasSpan,
        statements: &[Statement<'_>],
        depth: usize,
        header: String,
    ) -> Result<String> {
        let offset = self.statement_offset(node);
        let loop_header = std::mem::take(&mut self.loop_header);
        self.widen_loop_types(offset);
        self.controls.push(Control {
            offset,
            fresh: loop_header.fresh,
            for_counter: loop_header.for_counter,
            entry_shapes: state.write_shapes.clone(),
            nonempty: loop_header.nonempty,
            ..Control::default()
        });
        self.reachable &= loop_header.nonempty != Some(false);
        let result = self.translated_body(statements, depth);
        let control = self.controls.pop().ok_or(UNSUPPORTED)?;
        self.restore(state.clone());
        let (body, bottom) = result?;
        let indent = "    ".repeat(depth);
        let mut code = String::new();
        if let Some(init) = loop_header.for_init {
            code.push_str(&format!("{init}\n{indent}"));
        }
        if control.numbered {
            let flag = self.jump_flag(offset, false);
            code.push_str(&format!("let mut {flag} = 0;\n{indent}"));
        }
        let insert = loop_header.bindings.join(&format!("\n{indent}    "));
        if insert.is_empty() {
            code.push_str(&format!("{header} {body}"));
        } else {
            code.push_str(&format!("{header} {{\n{indent}    {insert}{}", &body[1..]));
        }
        for &target in &control.outer_jumps {
            let flag = self.jump_flag(target, false);
            if self
                .controls
                .last()
                .is_some_and(|parent| parent.offset == target)
            {
                code.push_str(&format!(
                    "\n{indent}if {flag} == 1 {{ {flag} = 0; break; }} else if {flag} == 2 {{ {flag} = 0; continue; }}"
                ));
            } else {
                code.push_str(&format!("\n{indent}if {flag} != 0 {{ break; }}"));
            }
        }
        if control.exits_to_blade
            && let Some(bridge) = &self.blade_jumps
        {
            let flag = &bridge.flag;
            code.push_str(&format!("\n{indent}if {flag} != 0 {{ break; }}"));
        }
        let exits = self.loop_exits(&state, control, bottom.edge(), true);
        self.join_paths(&exits, true);
        Ok(code)
    }

    fn if_statement(&mut self, node: &If<'_>, depth: usize) -> Result<String> {
        let arms = if_arms(node);
        let top_level = depth == 1 && !self.nested_scope;
        let plain = definite_if_assignments(&arms, false);
        let mut candidates = plain.clone();
        if top_level {
            let legacy_escapes = &self.widening.borrow().legacy_escapes;
            for var in definite_if_assignments(&arms, true) {
                if !plain.contains(&var)
                    && (legacy_escapes.contains(&var)
                        || (!self.wp72() && self.escaped.contains(&var)))
                {
                    continue;
                }
                candidates.insert(var);
            }
        }
        let hoisted = candidates
            .difference(&self.declared)
            .cloned()
            .collect::<Vec<_>>();
        let mut code = String::new();
        let indent = "    ".repeat(depth);
        for var in hoisted {
            if self.wp72() {
                let incoming = self.local_value(var.clone(), true)?.write_shape;
                self.write_shapes.insert(var.clone(), incoming);
            }
            code.push_str(&format!("let mut {var}: Any = {var} ?? None;\n{indent}"));
            self.declared.insert(var.clone());
            self.mutable_locals.insert(var);
        }
        if depth == 1
            && let Some(bridge) = &mut self.blade_jumps
        {
            // These declarations belong to the PHP block, not to the
            // synthetic loop used if this statement jumps to Blade.
            bridge.prelude = std::mem::take(&mut code);
        }
        let mut outcomes = Vec::new();
        for (i, (condition, statements)) in arms.iter().enumerate() {
            if i != 0 {
                code.push_str(" else ");
            }
            if let Some(condition) = condition {
                let value = self.expr(condition)?;
                code.push_str(&format!("if {} ", self.truth(value)));
            }
            let (body, exit) = self.translated_body(statements, depth)?;
            code.push_str(&body);
            outcomes.extend(exit.edge());
        }
        if !matches!(arms.last(), Some((None, _))) {
            outcomes.extend(self.scope().edge());
            self.keep_opaque_escapes(&outcomes);
        }
        self.join_paths(&outcomes, false);
        Ok(code)
    }

    fn translated_body(
        &mut self,
        statements: &[Statement<'_>],
        depth: usize,
    ) -> Result<(String, Scope)> {
        let state = self.scope();
        let statements = if let [Statement::Block(b)] = statements {
            b.statements.as_slice()
        } else {
            statements
        };
        let indent = "    ".repeat(depth + 1);
        let mut lines = Vec::new();
        for stmt in statements {
            let code = match self.statement(stmt, depth + 1) {
                Ok(code) => code,
                Err(issue) => {
                    self.restore(state);
                    return Err(issue);
                }
            };
            if !code.is_empty() {
                lines.push(format!("{indent}{code}"));
            }
        }
        if self.declared != state.declared {
            self.warn(
                "Verify PHP variables declared inside control flow are unused outside that scope.",
            );
        }
        let exit = self.scope();
        self.restore(state);
        Ok((
            format!("{{\n{}\n{}}}", lines.join("\n"), "    ".repeat(depth)),
            exit,
        ))
    }
}

fn positional_array<'a, 'php>(expr: &'a Expression<'php>) -> Option<&'a [ArrayElement<'php>]> {
    match ungroup(expr) {
        Expression::Array(array) => Some(array.elements.nodes),
        Expression::LegacyArray(array) => Some(array.elements.nodes),
        _ => None,
    }
}

type DestructureTarget<'a, 'php> = (String, String, &'a Expression<'php>);

fn positional_targets<'a, 'php>(
    target: &Expression<'php>,
    source: &'a Expression<'php>,
    path: &[usize],
    result: &mut Vec<DestructureTarget<'a, 'php>>,
) -> Result<()> {
    if let Some(raw) = direct(target) {
        let suffix = path.iter().map(|index| format!("[{index}]")).collect();
        result.push((name(raw), suffix, source));
        return Ok(());
    }
    let elements = match ungroup(target) {
        Expression::List(list) => list.elements.nodes,
        Expression::Array(array) => array.elements.nodes,
        _ => return Err(UNSUPPORTED),
    };
    let source = positional_array(source).ok_or(UNSUPPORTED)?;
    if elements.len() != source.len() {
        return Err(UNSUPPORTED);
    }
    for (index, (target, item)) in elements.iter().zip(source).enumerate() {
        let ArrayElement::Value(item) = item else {
            return Err(UNSUPPORTED);
        };
        match target {
            ArrayElement::Missing(_) => {}
            ArrayElement::Value(target) => {
                let mut path = path.to_vec();
                path.push(index);
                positional_targets(target.value, item.value, &path, result)?;
            }
            _ => return Err(UNSUPPORTED),
        }
    }
    Ok(())
}

fn distinct_targets<'a>(mut targets: impl Iterator<Item = &'a String>) -> bool {
    let mut distinct = BTreeSet::new();
    targets.all(|var| distinct.insert(var))
}

fn computed_destructure_source(
    target: &Expression<'_>,
    source: &Expression<'_>,
    value: &Value,
) -> bool {
    match ungroup(source) {
        Expression::Variable(Variable::Direct(_)) => value.write_shape.array_or_empty,
        Expression::ArrayAccess(_) => true,
        Expression::Binary(binary)
            if matches!(binary.operator, BinaryOperator::NullCoalesce(_)) =>
        {
            positional_targets(target, binary.rhs, &[], &mut Vec::new()).is_ok()
        }
        Expression::Match(branch) => branch
            .arms
            .iter()
            .all(|arm| positional_targets(target, arm.expression(), &[], &mut Vec::new()).is_ok()),
        _ => false,
    }
}

struct ComputedTarget {
    var: String,
    keys: Vec<String>,
    codes: Vec<String>,
}

fn computed_targets(
    translator: &mut Translator<'_>,
    target: &Expression<'_>,
    path: &[(String, String)],
) -> Result<Vec<ComputedTarget>> {
    if let Some(raw) = direct(target) {
        return Ok(vec![ComputedTarget {
            var: name(raw),
            keys: path.iter().map(|(key, _)| key.clone()).collect(),
            codes: path.iter().map(|(_, code)| code.clone()).collect(),
        }]);
    }
    let entries = match ungroup(target) {
        Expression::List(list) => list.elements.nodes,
        Expression::Array(array) => array.elements.nodes,
        _ => return Err(UNSUPPORTED),
    };
    let keyed = entries
        .iter()
        .any(|entry| matches!(entry, ArrayElement::KeyValue(_)));
    let mut distinct_keys = BTreeSet::new();
    let mut targets = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let (target, key, key_code) = match entry {
            ArrayElement::Value(entry) if !keyed => {
                (entry.value, index.to_string(), index.to_string())
            }
            ArrayElement::Missing(_) if !keyed => continue,
            ArrayElement::KeyValue(entry) if keyed => {
                let key = translator.expr(entry.key)?;
                let label = write_key(entry.key, &key).ok_or(UNSUPPORTED)?;
                (entry.value, label, key.code)
            }
            _ => return Err(UNSUPPORTED),
        };
        if !distinct_keys.insert(key.clone()) {
            return Err(UNSUPPORTED);
        }
        let mut path = path.to_vec();
        path.push((key, key_code));
        targets.extend(computed_targets(translator, target, &path)?);
    }
    Ok(targets)
}

fn destructuring_reuses_local(target: &Expression<'_>, declared: &BTreeSet<String>) -> bool {
    if let Some(raw) = direct(target) {
        return declared.contains(&name(raw));
    }
    let entries = match ungroup(target) {
        Expression::Array(array) => &array.elements,
        Expression::List(list) => &list.elements,
        _ => return false,
    };
    entries.iter().any(|entry| match entry {
        ArrayElement::Value(entry) => destructuring_reuses_local(entry.value, declared),
        ArrayElement::KeyValue(entry) => destructuring_reuses_local(entry.value, declared),
        _ => false,
    })
}

fn with_write_setup(setup: &str, write: String) -> String {
    if setup.is_empty() {
        write
    } else {
        format!("if true {{ {setup}{write}; }}")
    }
}

type IfArm<'node, 'php> = (Option<&'node Expression<'php>>, &'node [Statement<'php>]);

fn if_arms<'node, 'php>(node: &'node If<'php>) -> Vec<IfArm<'node, 'php>> {
    let mut arms = vec![(Some(node.condition), node.body.statements())];
    match &node.body {
        IfBody::Statement(body) => {
            arms.extend(
                body.else_if_clauses
                    .iter()
                    .map(|arm| (Some(arm.condition), std::slice::from_ref(arm.statement))),
            );
            if let Some(arm) = &body.else_clause {
                arms.push((None, std::slice::from_ref(arm.statement)));
            }
        }
        IfBody::ColonDelimited(body) => {
            arms.extend(
                body.else_if_clauses
                    .iter()
                    .map(|arm| (Some(arm.condition), arm.statements.as_slice())),
            );
            if let Some(arm) = &body.else_clause {
                arms.push((None, arm.statements.as_slice()));
            }
        }
    }
    arms
}

// A local survives an if only when every path through it initializes the local.
// A loop or an if without else cannot prove initialization.
fn definite_if_assignments(arms: &[IfArm<'_, '_>], include_coalesce: bool) -> BTreeSet<String> {
    if !matches!(arms.last(), Some((None, _))) {
        return BTreeSet::new();
    }
    let mut branches = arms
        .iter()
        .map(|(_, stmts)| definite_assignments(stmts, include_coalesce));
    let mut definite = branches.next().unwrap_or_default();
    for branch in branches {
        definite.retain(|name| branch.contains(name));
    }
    definite
}

fn definite_assignments(statements: &[Statement<'_>], include_coalesce: bool) -> BTreeSet<String> {
    let mut bindings = BTreeSet::new();
    for statement in statements {
        match statement {
            Statement::Expression(e) => {
                if let Expression::Assignment(a) = e.expression
                    && (a.operator.is_assign()
                        || (include_coalesce
                            && matches!(a.operator, AssignmentOperator::Coalesce(_))))
                    && let Some(local) = direct(a.lhs)
                {
                    bindings.insert(name(local));
                }
            }
            Statement::Block(b) => bindings.extend(definite_assignments(
                b.statements.as_slice(),
                include_coalesce,
            )),
            Statement::If(node) => {
                bindings.extend(definite_if_assignments(&if_arms(node), include_coalesce))
            }
            _ => {}
        }
    }
    bindings
}

fn assignment_operator(operator: &AssignmentOperator) -> Result<&'static str> {
    match operator {
        AssignmentOperator::Assign(_) => Ok("="),
        AssignmentOperator::Addition(_) => Ok("+="),
        AssignmentOperator::Subtraction(_) => Ok("-="),
        AssignmentOperator::Multiplication(_) => Ok("*="),
        AssignmentOperator::Division(_) => Ok("/="),
        AssignmentOperator::Modulo(_) => Ok("%="),
        _ => Err(UNSUPPORTED),
    }
}

// A view reached through an include can see the caller's loop locals even
// when the variable is not mentioned in the include's argument list.
fn observes_key(body: &str, key: &str) -> bool {
    crate::reader::read(body)
        .into_iter()
        .any(|token| match token.kind {
            crate::reader::Kind::Directive { name, .. }
                if name.to_ascii_lowercase().starts_with("include") =>
            {
                true
            }
            crate::reader::Kind::Comment
            | crate::reader::Kind::Verbatim
            | crate::reader::Kind::Text => false,
            _ => mentions_variable(token.raw, key),
        })
}

fn mentions_variable(source: &str, variable: &str) -> bool {
    if source.match_indices(variable).any(|(start, _)| {
        source[start + variable.len()..]
            .chars()
            .next()
            .is_none_or(|ch| ch != '_' && !ch.is_alphanumeric())
    }) {
        return true;
    }
    let name = variable.trim_start_matches('$');
    (source.contains(&format!("'{name}'")) || source.contains(&format!("\"{name}\"")))
        && source.to_ascii_lowercase().contains("compact")
}
