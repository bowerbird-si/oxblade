use std::{fmt, rc::Rc};

use crate::{
    ast::AttributePart,
    attributes::{AttributeBag, AttributeValue},
    compile::structural::KeyRecipe,
    engine::RenderBudget,
    error::{Error, ErrorKind, Result},
    eval::{Evaluator, at},
    extend::{
        FrameFacts, LoopPhase, MountSite, OwnedAttribute, StructuralEvent, StructuralFrame,
        StructuralFrames, StructuralLoop,
    },
    library::fault,
    loader::Loader,
    span::Span,
};

use super::{Buffer, EchoPart, Renderer, ViewState, echo_value};

impl ViewState<'_, '_> {
    pub(super) fn structural_source(&self) -> &str {
        self.directive_source.map_or("", |source| {
            source.loader_key.unwrap_or(&source.source.name)
        })
    }

    pub(super) fn mount_site(&self, ordinal: Option<u32>) -> Option<MountSite<'_>> {
        Some(MountSite {
            ordinal: ordinal?,
            source_identity: self.structural_source(),
        })
    }
}

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(super) fn structural_effects(&self, program: Option<&crate::compile::Program>) -> bool {
        self.structural_render.is_some()
            || (self.marker_config.is_some()
                && program.is_some_and(|program| program.structural.has_markers()))
    }

    pub(super) fn structural_snapshot(&self) -> Result<Option<FrameFacts>> {
        let Some(flags) = &self.structural_render else {
            return Ok(None);
        };
        let state = flags.state.as_ref().ok_or_else(missing_state)?;
        let facts = state.0.try_borrow().map_err(|_| reentry())?;
        self.budget.charge_work(facts.frames.len())?;
        Ok(Some(facts.clone()))
    }

    pub(super) fn loop_event(
        &self,
        state: &ViewState<'_, '_>,
        kind: StructuralLoop,
        phase: LoopPhase,
        span: Option<Span>,
    ) -> Result<()> {
        let (Some(flags), Some(span)) = (&self.structural_render, span) else {
            return Ok(());
        };
        let execute = || {
            self.budget.charge_work(1)?;
            let handle = flags.state.as_ref().ok_or_else(missing_state)?;
            let mut facts = handle.0.try_borrow_mut().map_err(|_| reentry())?;
            match phase {
                LoopPhase::Enter => {
                    let current = facts.current_mut().ok_or_else(null_offset)?;
                    current.count = Some(increment(current.count, span)?);
                    facts.frames.push(StructuralFrame::empty());
                }
                LoopPhase::IterationStart => {
                    let current = facts.current_mut().ok_or_else(null_offset)?;
                    current.index = Some(increment(current.index, span)?);
                }
                LoopPhase::NormalTail => {
                    let index = facts.current_mut().and_then(|frame| frame.index);
                    *facts.ensure_current() = StructuralFrame {
                        index,
                        ..StructuralFrame::empty()
                    };
                }
                LoopPhase::Leave(_) => {
                    if !facts.current_is_null {
                        facts.frames.pop();
                    }
                    facts.current_is_null = facts.frames.is_empty();
                }
            }
            if let Some(sink) = &flags.sink {
                drop(facts);
                let facts = handle.0.try_borrow().map_err(|_| reentry())?;
                sink(StructuralEvent::Loop {
                    kind,
                    phase,
                    span,
                    source_identity: state.structural_source(),
                    frames: StructuralFrames(&facts),
                });
            }
            Ok(())
        };
        execute().map_err(|error| at(error, span))
    }

    fn key_attribute(&self) -> Option<&str> {
        self.structural_render.as_ref()?;
        self.env
            .directives
            .compile_config
            .keys()?
            .selection
            .attribute
            .as_deref()
    }

    pub(super) fn structural_bag(
        &self,
        bag: &AttributeBag,
        state: &ViewState<'_, '_>,
        span: Span,
    ) -> Result<()> {
        let Some(name) = self.key_attribute() else {
            return Ok(());
        };
        let execute = || {
            self.budget.charge_work(name.len().saturating_add(1))?;
            // The public Blade getter treats null as a default. The hook
            // distinguishes an authored null entry from a missing key.
            if let Some(value) = bag.all().get(name) {
                self.assign_key(state, name, span, || {
                    charge_attribute(value, &self.budget, crate::value::MAX_OWNED_DATA_DEPTH)?;
                    Ok(OwnedAttribute::Bag(value.clone()))
                })?;
            }
            Ok(())
        };
        execute().map_err(|error| at(error, span))
    }

    fn assign_key(
        &self,
        state: &ViewState<'_, '_>,
        name: &str,
        span: Span,
        value: impl FnOnce() -> Result<OwnedAttribute>,
    ) -> Result<()> {
        let Some(flags) = &self.structural_render else {
            return Ok(());
        };
        self.budget.charge_work(1)?;
        let handle = flags.state.as_ref().ok_or_else(missing_state)?;
        let mut facts = handle.0.try_borrow_mut().map_err(|_| reentry())?;
        let value = Rc::new(value()?);
        facts.ensure_current().attribute = Some(Rc::clone(&value));
        if let Some(sink) = &flags.sink {
            drop(facts);
            let facts = handle.0.try_borrow().map_err(|_| reentry())?;
            sink(StructuralEvent::Attribute {
                name,
                value: value.borrowed(),
                span,
                source_identity: state.structural_source(),
                frames: StructuralFrames(&facts),
            });
        }
        Ok(())
    }

    pub(super) fn structural_text(
        &mut self,
        text: &str,
        node_span: Span,
        (recipes, closers): (&[KeyRecipe], &[Span]),
        eval: &mut Evaluator<'a>,
        state: &ViewState<'_, '_>,
        out: &mut Buffer,
    ) -> Result<()> {
        let mut cursor = 0;
        // Literal marker offsets are relative to the retained text suffix.
        let start = (node_span.end as usize).saturating_sub(text.len());
        let mut closers = closers.iter().copied().peekable();
        let marker = self.marker_config;
        // A trailing CR may have been dropped by the compiler's whitespace pass.
        for recipe in recipes {
            let offset = recipe.span.start.saturating_sub(node_span.start) as usize;
            if offset < cursor || !text.is_char_boundary(offset) {
                continue;
            }
            while let Some(&span) = closers.peek() {
                let at = (span.end as usize).saturating_sub(start);
                if at > offset {
                    break;
                }
                closers.next();
                if let Some(config) = marker
                    && at >= cursor
                    && text.is_char_boundary(at)
                {
                    self.write(out, &text[cursor..at])?;
                    self.marker(out, &config.close, span)?;
                    cursor = at;
                }
            }
            self.write(out, &text[cursor..offset])?;
            cursor = offset;
            for _ in 0..recipe.repeats {
                self.evaluate_recipe(recipe, eval, state)
                    .map_err(|error| at(error, recipe.span))?;
            }
        }
        if let Some(config) = marker {
            for span in closers {
                let at = (span.end as usize).saturating_sub(start);
                if at >= cursor && text.is_char_boundary(at) {
                    self.write(out, &text[cursor..at])?;
                    self.marker(out, &config.close, span)?;
                    cursor = at;
                }
            }
        }
        self.write(out, &text[cursor..])
    }

    fn evaluate_recipe(
        &self,
        recipe: &KeyRecipe,
        eval: &mut Evaluator<'a>,
        state: &ViewState<'_, '_>,
    ) -> Result<()> {
        let Some(name) = self.key_attribute() else {
            return Ok(());
        };
        let mut text = String::new();
        let mut append = |part: &str| {
            self.budget.charge_work(part.len())?;
            text.push_str(part);
            Ok(())
        };
        for part in &recipe.parts {
            match part {
                AttributePart::Text(text) => append(text)?,
                AttributePart::Echo(kind, expr) => {
                    let value = eval.eval(expr)?;
                    echo_value(
                        *kind,
                        &value,
                        self.env.plain_text,
                        self.env.options.double_encode,
                        |part| match part {
                            EchoPart::Text(text) => append(text),
                            EchoPart::Number(number) => append_number(number, &mut append),
                        },
                    )
                    .map_err(|error| at(error, expr.span))?;
                }
            }
        }
        self.assign_key(state, name, recipe.span, || {
            self.budget.charge_work(text.len().saturating_add(1))?;
            Ok(OwnedAttribute::Text(text, recipe.quote))
        })
    }
}

impl FrameFacts {
    fn current_mut(&mut self) -> Option<&mut StructuralFrame> {
        if self.current_is_null {
            None
        } else {
            self.frames.last_mut()
        }
    }

    fn ensure_current(&mut self) -> &mut StructuralFrame {
        if self.current_is_null || self.frames.is_empty() {
            self.frames.push(StructuralFrame::empty());
            self.current_is_null = false;
        }
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }
}

fn increment(value: Option<usize>, span: Span) -> Result<usize> {
    value.map_or(Ok(0), |n| {
        n.checked_add(1)
            .ok_or_else(|| Error::new(ErrorKind::Limit, "structural loop counter overflow", span))
    })
}

pub(super) fn missing_state() -> Error {
    fault("enabled structural frames require a request frame state")
}

fn reentry() -> Error {
    fault("cannot mutate structural frames during observer delivery")
}

fn null_offset() -> Error {
    fault("cannot read an offset on a null structural loop frame")
}

fn charge_attribute(value: &AttributeValue, budget: &RenderBudget, depth: usize) -> Result<()> {
    budget.charge_work(1)?;
    match value {
        AttributeValue::Text(text)
        | AttributeValue::Html(text)
        | AttributeValue::Stringable(text)
        | AttributeValue::Escapable { text, .. } => budget.charge_work(text.len()),
        AttributeValue::Array(values) if depth > 0 => {
            for (name, value) in values {
                budget.charge_work(name.len().saturating_add(1))?;
                charge_attribute(value, budget, depth - 1)?;
            }
            Ok(())
        }
        AttributeValue::Prepended(value) if depth > 0 => charge_attribute(value, budget, depth - 1),
        AttributeValue::Array(_) | AttributeValue::Prepended(_) => {
            Err(crate::library::data_depth_error())
        }
        _ => Ok(()),
    }
}

fn append_number(
    value: impl fmt::Display,
    append: &mut impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    struct Writer<'a, F> {
        append: &'a mut F,
        error: Option<Error>,
    }
    impl<F: FnMut(&str) -> Result<()>> fmt::Write for Writer<'_, F> {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            (self.append)(text).map_err(|error| {
                self.error = Some(error);
                fmt::Error
            })
        }
    }
    let mut writer = Writer {
        append,
        error: None,
    };
    use fmt::Write;
    write!(writer, "{value}").map_err(|_| {
        writer
            .error
            .unwrap_or_else(|| fault("cannot format key value"))
    })
}
