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

#[derive(PartialEq, Eq, Hash)]
pub(super) enum OnceKey {
    Explicit(String),
    Source(Span),
}

#[derive(Default)]
pub(super) struct StackState {
    stacks: HashMap<String, Stack>,
    once: HashSet<OnceKey>,
}

impl StackState {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.stacks.contains_key(name)
    }

    pub(super) fn add(&mut self, depth: usize, name: String, buffer: Buffer, prepend: bool) {
        let stack = self.stacks.entry(name).or_default();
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

    pub(super) fn mark_once(&mut self, key: OnceKey) -> bool {
        self.once.insert(key)
    }

    pub(super) fn clear(&mut self) {
        self.stacks.clear();
        self.once.clear();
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
            .mark_once(OnceKey::Explicit(key.to_owned()));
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
        let mut buffer = Buffer::default();
        write(&mut DirectiveOutput {
            text: &mut buffer.text,
            budget: self.budget,
            double_encode: self.double_encode,
        })?;
        self.state
            .borrow_mut()
            .add(self.depth, stack.to_owned(), buffer, prepend);
        Ok(())
    }
}
