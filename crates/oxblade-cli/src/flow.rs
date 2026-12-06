//! Numeric local types on control-flow edges in converted PHP and Blade.

use std::collections::{BTreeMap, BTreeSet};

use crate::php::{Translator, Ty, branch};

type Types = BTreeMap<String, Ty>;

#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) variables: Types,
    pub(crate) declared: BTreeSet<String>,
    pub(crate) reachable: bool,
}

impl Scope {
    pub(crate) fn edge(&self) -> Option<Types> {
        self.reachable.then(|| self.variables.clone())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Jump {
    Break,
    Continue,
}

#[derive(Default)]
pub(crate) struct Control {
    pub(crate) breaks: Vec<Types>,
    pub(crate) continues: Vec<Types>,
    pub(crate) switch: bool,
    pub(crate) offset: usize,
    // Code statements only have unnumbered jumps. Converted PHP assigns a
    // target-local flag and unwinds intervening loops using ordinary breaks.
    pub(crate) numbered: bool,
    pub(crate) outer_jumps: BTreeSet<usize>,
}

impl Translator<'_> {
    pub(crate) fn scope(&self) -> Scope {
        Scope {
            variables: self.variables.clone(),
            declared: self.declared.clone(),
            reachable: self.reachable,
        }
    }

    pub(crate) fn restore(&mut self, state: Scope) {
        self.variables = state.variables;
        self.declared = state.declared;
        self.reachable = state.reachable;
    }

    /// Keep target-language block declarations lexical. For Blade and loops,
    /// retain the existing nonnumeric inference policy at scope boundaries.
    pub(crate) fn join_paths(&mut self, paths: &[Types], numeric_only: bool) {
        self.reachable = !paths.is_empty();
        for var in &self.declared {
            let at = |path: &Types| path.get(var).copied().unwrap_or(Ty::Unknown);
            if numeric_only
                && !self.variables.get(var).is_some_and(|ty| ty.is_numeric())
                && !paths.iter().any(|path| at(path).is_numeric())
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
        let control = self.controls.get_mut(target)?;
        if self.reachable {
            let edges = match jump {
                Jump::Continue if !control.switch => &mut control.continues,
                _ => &mut control.breaks,
            };
            edges.push(self.variables.clone());
        }
        self.reachable &= conditional;
        Some(target)
    }

    pub(crate) fn widen_loop_types(&mut self, offset: usize) {
        let widening = self.widening.borrow();
        if let Some(carried) = widening.loops.get(&offset) {
            for (var, ty) in carried {
                self.variables.insert(var.clone(), *ty);
            }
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
        bottom: Option<Types>,
        include_empty: bool,
    ) -> Vec<Types> {
        control.continues.extend(bottom);
        if entry.reachable {
            for var in &entry.declared {
                let Some(&entered) = entry.variables.get(var) else {
                    continue;
                };
                if !entered.is_numeric() {
                    continue;
                }
                let mut widening = self.widening.borrow_mut();
                let carried = widening.loops.entry(control.offset).or_default();
                let prev = carried.get(var).copied().unwrap_or(entered);
                let mut ty = prev;
                for edge in &control.continues {
                    let next = edge.get(var).copied().unwrap_or(Ty::Unknown);
                    // The loop facts have finite height: a concrete numeric
                    // type widens to Number, and a nonnumeric join to PhpValue.
                    ty = if ty == Ty::PhpValue || !next.is_numeric() {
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
        if include_empty {
            exits.extend(entry.edge());
        }
        exits
    }
}
