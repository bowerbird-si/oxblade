//! Local types on control-flow edges in converted PHP and Blade.

use std::collections::{BTreeMap, BTreeSet};

use crate::php::{Translator, Ty, WriteShape, branch};

type Types = BTreeMap<String, Ty>;

#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) variables: Types,
    pub(crate) write_shapes: BTreeMap<String, WriteShape>,
    pub(crate) legacy_patterns: BTreeSet<String>,
    pub(crate) declared: BTreeSet<String>,
    pub(crate) mutable_locals: BTreeSet<String>,
    pub(crate) literal_strings: BTreeMap<String, String>,
    pub(crate) reachable: bool,
    pub(crate) locals: BTreeSet<String>,
    pub(crate) escaped: BTreeSet<String>,
    pub(crate) unset: BTreeSet<String>,
    pub(crate) shadowed: BTreeSet<String>,
}

impl Scope {
    pub(crate) fn edge(&self) -> Option<Self> {
        self.reachable.then(|| self.clone())
    }

    fn write_shape(&self, var: &str) -> WriteShape {
        self.write_shapes.get(var).cloned().unwrap_or_else(|| {
            if !self.locals.contains(var)
                && self.unset.contains(var)
                && self
                    .variables
                    .get(var)
                    .is_none_or(|ty| !ty.is_php_collection())
            {
                WriteShape::caller()
            } else {
                WriteShape::new(self.variables.get(var).copied().unwrap_or(Ty::Unknown))
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Jump {
    Break,
    Continue,
}

impl Jump {
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            Self::Break => "break",
            Self::Continue => "continue",
        }
    }

    pub(crate) fn selector(self, depth: usize) -> String {
        match self {
            Self::Break => depth.to_string(),
            Self::Continue => format!("-{depth}"),
        }
    }
}

/// Transfer a code statement's jump to an enclosing Blade loop or switch.
pub(crate) struct BladeJumps {
    pub(crate) depth: usize,
    pub(crate) flag: String,
    pub(crate) routes: BTreeSet<(Jump, usize)>,
    pub(crate) edges: Vec<(Jump, usize, Scope)>,
    pub(crate) prelude: String,
}

impl BladeJumps {
    pub(crate) fn new(depth: usize, flag: String) -> Self {
        Self {
            depth,
            flag,
            routes: BTreeSet::new(),
            edges: Vec::new(),
            prelude: String::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Control {
    pub(crate) breaks: Vec<Scope>,
    pub(crate) continues: Vec<Scope>,
    pub(crate) switch: bool,
    pub(crate) offset: usize,
    // Code statements only have unnumbered jumps. Converted PHP assigns a
    // target-local flag and unwinds intervening loops using ordinary breaks.
    pub(crate) numbered: bool,
    pub(crate) outer_jumps: BTreeSet<usize>,
    pub(crate) exits_to_blade: bool,
    pub(crate) fresh: BTreeSet<String>,
    pub(crate) for_counter: Option<String>,
    pub(crate) entry_shapes: BTreeMap<String, WriteShape>,
    pub(crate) nonempty: Option<bool>,
}

impl Translator<'_> {
    /// Locals with an empty slot still depend on the caller's view data.
    pub(crate) fn model_locals(&self) -> BTreeSet<String> {
        self.declared.difference(&self.unset).cloned().collect()
    }

    pub(crate) fn scope(&self) -> Scope {
        Scope {
            variables: self.variables.clone(),
            write_shapes: self.write_shapes.clone(),
            legacy_patterns: self.legacy_patterns.clone(),
            declared: self.declared.clone(),
            mutable_locals: self.mutable_locals.clone(),
            literal_strings: self.literal_strings.clone(),
            reachable: self.reachable,
            locals: self.locals.clone(),
            escaped: self.escaped.clone(),
            unset: self.unset.clone(),
            shadowed: self.shadowed.clone(),
        }
    }

    pub(crate) fn restore(&mut self, state: Scope) {
        self.variables = state.variables;
        self.write_shapes = state.write_shapes;
        self.legacy_patterns = state.legacy_patterns;
        self.declared = state.declared;
        self.mutable_locals = state.mutable_locals;
        self.literal_strings = state.literal_strings;
        self.reachable = state.reachable;
        self.locals = state.locals;
        self.escaped = state.escaped;
        self.unset = state.unset;
        self.shadowed = state.shadowed;
    }

    pub(crate) fn keep_opaque_escapes(&self, paths: &[Scope]) {
        if !self.wp72() {
            return;
        }
        let mut widening = self.widening.borrow_mut();
        for var in paths.iter().flat_map(|path| &path.locals) {
            if !self.locals.contains(var)
                && (!self.declared.contains(var) || self.unset.contains(var))
                && paths
                    .iter()
                    .any(|path| path.locals.contains(var) && !path.write_shape(var).proven_plain())
                && widening.legacy_escapes.insert(var.clone())
            {
                widening.revision += 1;
            }
        }
    }

    /// Keep target-language block declarations lexical. At Blade and loop
    /// boundaries track numeric and nullable changes, plus hoisted locals.
    pub(crate) fn join_paths(&mut self, paths: &[Scope], numeric_only: bool) {
        self.reachable = !paths.is_empty();
        if numeric_only {
            self.keep_opaque_escapes(paths);
        }
        self.unset.clear();
        for path in paths {
            self.unset.extend(
                path.unset
                    .iter()
                    .filter(|var| self.declared.contains(*var))
                    .cloned(),
            );
            self.escaped.extend(path.escaped.iter().cloned());
            self.locals
                .extend(path.locals.intersection(&self.declared).cloned());
            self.escaped
                .extend(path.locals.difference(&self.declared).cloned());
        }
        if !paths.is_empty() {
            self.mutable_locals
                .retain(|var| paths.iter().all(|path| path.mutable_locals.contains(var)));
            self.literal_strings.retain(|var, value| {
                paths
                    .iter()
                    .all(|path| path.literal_strings.get(var) == Some(value))
            });
        }
        let missing = WriteShape::default();
        for var in &self.declared {
            if let Some(shape) = paths
                .iter()
                .map(|path| path.write_shape(var))
                .reduce(|a, b| a.join(&b))
            {
                if shape != missing {
                    self.write_shapes.insert(var.clone(), shape);
                } else {
                    self.write_shapes.remove(var);
                }
            }
            let at = |path: &Scope| path.variables.get(var).copied().unwrap_or(Ty::Unknown);
            let tracked =
                |ty: Ty| ty.is_numeric() || self.wp72() && matches!(ty, Ty::None | Ty::Array);
            if numeric_only
                && !self.widening.borrow().hoisted.contains(var)
                && !self.variables.get(var).copied().is_some_and(tracked)
                && !paths.iter().any(|path| tracked(at(path)))
            {
                continue;
            }
            if let Some(ty) = paths.iter().map(at).reduce(branch) {
                self.variables.insert(var.clone(), ty);
            }
        }
    }

    pub(crate) fn jump(&mut self, jump: Jump, level: usize, conditional: bool) -> Option<usize> {
        let target = self.controls.len().checked_sub(level)?;
        let state = self.scope().edge();
        let control = self.controls.get_mut(target)?;
        if let Some(state) = state {
            let edges = match jump {
                Jump::Continue if !control.switch => &mut control.continues,
                _ => &mut control.breaks,
            };
            edges.push(state);
        }
        self.reachable &= conditional;
        Some(target)
    }

    pub(crate) fn widen_loop_types(&mut self, offset: usize) {
        let widening = self.widening.borrow();
        if let Some(shapes) = widening.loop_shapes.get(&offset) {
            for (var, shape) in shapes {
                if !self.shadowed.contains(var) {
                    self.write_shapes.insert(var.clone(), shape.clone());
                }
            }
        }
        if let Some(carried) = widening.loops.get(&offset) {
            for (var, ty) in carried {
                self.variables.insert(var.clone(), *ty);
            }
        }
        // The slot may still be empty on entry, but a prior iteration can
        // have assigned it before this read.
        if let Some(slots) = widening.loop_slots.get(&offset) {
            self.locals.extend(
                slots
                    .iter()
                    .filter(|var| !self.shadowed.contains(*var))
                    .cloned(),
            );
        }
    }

    /// Recompute the loop header from its entry and the reachable back-edges.
    /// Exhaustion can leave from any completed iteration. Breaks only influence
    /// the exit, never the loop header. For an empty arm the caller handles the
    /// zero-iteration path separately.
    pub(crate) fn loop_exits(
        &mut self,
        entry: &Scope,
        mut control: Control,
        bottom: Option<Scope>,
        include_empty: bool,
    ) -> Vec<Scope> {
        control.continues.extend(bottom);
        if entry.reachable {
            for var in &entry.declared {
                if self.wp72() && !control.fresh.contains(var) && !control.continues.is_empty() {
                    let first = entry.write_shape(var);
                    let mut widening = self.widening.borrow_mut();
                    let carried = widening.loop_shapes.entry(control.offset).or_default();
                    let prior = carried.get(var).unwrap_or(&first);
                    let shape = control.continues.iter().fold(prior.clone(), |shape, edge| {
                        shape.join(&edge.write_shape(var))
                    });
                    if &shape != prior {
                        carried.insert(var.clone(), shape);
                        widening.revision += 1;
                    }
                }
                if self.wp72()
                    && !control.fresh.contains(var)
                    && entry.unset.contains(var)
                    && !entry.locals.contains(var)
                    && self.uses_local_slot(var)
                    && control
                        .continues
                        .iter()
                        .any(|edge| edge.locals.contains(var))
                {
                    let mut widening = self.widening.borrow_mut();
                    if widening
                        .loop_slots
                        .entry(control.offset)
                        .or_default()
                        .insert(var.clone())
                    {
                        widening.revision += 1;
                    }
                }
                let Some(&entered) = entry.variables.get(var) else {
                    continue;
                };
                if control.fresh.contains(var)
                    || !(entered.is_numeric()
                        || entered == Ty::String
                        || self.wp72()
                            && matches!(entered, Ty::None | Ty::List | Ty::Map | Ty::Array))
                {
                    continue;
                }
                if matches!(entered, Ty::List | Ty::Map)
                    && !control
                        .continues
                        .iter()
                        .any(|edge| edge.variables.get(var) == Some(&Ty::Array))
                {
                    continue;
                }
                let mut widening = self.widening.borrow_mut();
                let carried = widening.loops.entry(control.offset).or_default();
                let prev = carried.get(var).copied().unwrap_or(entered);
                let mut ty = prev;
                for edge in &control.continues {
                    let next = edge.variables.get(var).copied().unwrap_or(Ty::Unknown);
                    // The loop facts have finite height: a concrete numeric
                    // type widens to Number, and a nonnumeric join to PhpValue.
                    ty = if ty == next {
                        ty
                    } else if matches!(ty, Ty::List | Ty::Map | Ty::Array)
                        && matches!(next, Ty::List | Ty::Map | Ty::Array)
                    {
                        Ty::Array
                    } else if !ty.is_numeric() || !next.is_numeric() {
                        Ty::PhpValue
                    } else {
                        branch(ty, next)
                    };
                }
                if ty != prev {
                    carried.insert(var.clone(), ty);
                    widening.revision += 1;
                }
            }
        }
        let mut exits = control.continues;
        exits.append(&mut control.breaks);
        if include_empty && control.nonempty != Some(true) {
            exits.extend(entry.edge());
        }
        exits
    }
}
