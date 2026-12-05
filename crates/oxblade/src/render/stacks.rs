use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use indexmap::IndexMap;

use crate::{engine::RenderBudget, error::Result, extend::DirectiveOutput, span::Span};

use super::Buffer;

#[derive(Default)]
struct Stack {
    push: IndexMap<usize, Vec<Buffer>>,
    prepend: IndexMap<usize, Vec<Buffer>>,
}

impl Stack {
    fn buffers(&self) -> impl Iterator<Item = &Buffer> {
        self.prepend
            .values()
            .rev()
            .flat_map(|group| group.iter().rev())
            .chain(self.push.values().flatten())
    }
}

#[derive(Default)]
pub(super) struct StackState {
    stacks: HashMap<String, Stack>,
    explicit_once: HashSet<String>,
    source_once: HashSet<Span>,
}

impl StackState {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.stacks.contains_key(name)
    }

    pub(super) fn reserve_capture(&self, name: &str, budget: &RenderBudget) -> Result<()> {
        budget.charge_expansion(1)?;
        if !self.contains(name) {
            budget.charge_output(name.len())?;
        }
        Ok(())
    }

    pub(super) fn add(&mut self, depth: usize, name: &str, buffer: Buffer, prepend: bool) {
        let stack = if let Some(stack) = self.stacks.get_mut(name) {
            stack
        } else {
            self.stacks.entry(name.to_owned()).or_default()
        };
        let groups = if prepend {
            &mut stack.prepend
        } else {
            &mut stack.push
        };
        groups.entry(depth).or_default().push(buffer);
    }

    pub(super) fn write(
        &self,
        name: &str,
        out: &mut Buffer,
        budget: &RenderBudget,
    ) -> Result<bool> {
        let Some(stack) = self.stacks.get(name) else {
            return Ok(false);
        };
        budget.charge_output(stack.buffers().map(|buffer| buffer.text.len()).sum())?;
        for buffer in stack.buffers() {
            out.append(buffer.clone());
        }
        Ok(true)
    }

    pub(super) fn mark_explicit_once(&mut self, key: &str, budget: &RenderBudget) -> Result<bool> {
        if self.explicit_once.contains(key) {
            return Ok(false);
        }
        budget.charge_expansion(1)?;
        budget.charge_output(key.len())?;
        Ok(self.explicit_once.insert(key.to_owned()))
    }

    pub(super) fn mark_source_once(&mut self, key: Span, budget: &RenderBudget) -> Result<bool> {
        if self.source_once.contains(&key) {
            return Ok(false);
        }
        budget.charge_expansion(1)?;
        Ok(self.source_once.insert(key))
    }

    pub(super) fn clear(&mut self) {
        self.stacks.clear();
        self.explicit_once.clear();
        self.source_once.clear();
    }
}

/// Access to the current render's stacks and explicit `@once` keys.
pub struct StackContext<'r> {
    state: &'r RefCell<StackState>,
    budget: &'r RenderBudget,
    depth: usize,
    double_encode: bool,
}

impl<'r> StackContext<'r> {
    pub(super) fn new(
        state: &'r RefCell<StackState>,
        budget: &'r RenderBudget,
        depth: usize,
        double_encode: bool,
    ) -> Self {
        Self {
            state,
            budget,
            depth,
            double_encode,
        }
    }

    /// Captures output for a named `@stack`, with the same ordering as `@push`.
    ///
    /// Write untrusted text with [`DirectiveOutput::escaped`].
    pub fn push(
        &self,
        stack: &str,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.capture(stack, false, write)
    }

    /// Captures output for a named `@stack`, with the same ordering as `@prepend`.
    ///
    /// Write untrusted text with [`DirectiveOutput::escaped`].
    pub fn prepend(
        &self,
        stack: &str,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.capture(stack, true, write)
    }

    /// Runs the closure on the first use of an explicit key in this render.
    ///
    /// The key is shared with template `@once`, `@pushOnce`, and `@prependOnce`.
    pub fn once(&self, key: &str, run: impl FnOnce() -> Result<()>) -> Result<()> {
        let first = self
            .state
            .borrow_mut()
            .mark_explicit_once(key, self.budget)?;
        if first {
            run()?;
        }
        Ok(())
    }

    fn capture(
        &self,
        stack: &str,
        prepend: bool,
        write: impl FnOnce(&mut DirectiveOutput<'_>) -> Result<()>,
    ) -> Result<()> {
        self.state.borrow().reserve_capture(stack, self.budget)?;
        let mut buffer = Buffer::default();
        write(&mut DirectiveOutput {
            parents: &mut buffer.parents,
            text: &mut buffer.text,
            budget: self.budget,
            double_encode: self.double_encode,
        })?;
        self.state
            .borrow_mut()
            .add(self.depth, stack, buffer, prepend);
        Ok(())
    }
}
