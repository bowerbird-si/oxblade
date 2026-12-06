use std::sync::{Mutex, PoisonError};

use indexmap::IndexMap;

use crate::{ast::SectionEnd, engine::RenderBudget, error::Result, library::php_space};

use super::Buffer;

pub(super) enum SectionStore<'r> {
    Local(Sections),
    Shared(&'r Mutex<Sections>),
}

impl<'r> SectionStore<'r> {
    pub(super) fn new(shared: Option<&'r Mutex<Sections>>) -> Self {
        shared.map_or_else(|| Self::Local(Sections::default()), Self::Shared)
    }

    pub(super) fn is_shared(&self) -> bool {
        matches!(self, Self::Shared(_))
    }

    pub(super) fn read<T>(&self, read: impl FnOnce(&Sections) -> T) -> T {
        match self {
            Self::Local(sections) => read(sections),
            Self::Shared(sections) => {
                read(&sections.lock().unwrap_or_else(PoisonError::into_inner))
            }
        }
    }

    pub(super) fn update<T>(&mut self, update: impl FnOnce(&mut Sections) -> T) -> T {
        match self {
            Self::Local(sections) => update(sections),
            Self::Shared(sections) => {
                update(&mut sections.lock().unwrap_or_else(PoisonError::into_inner))
            }
        }
    }

    pub(super) fn clear_local(&mut self) {
        if let Self::Local(sections) = self {
            sections.entries.clear();
        }
    }

    pub(super) fn take_output(
        &mut self,
        budget: &RenderBudget,
    ) -> Result<IndexMap<String, String>> {
        match self {
            Self::Local(sections) => Ok(std::mem::take(&mut sections.entries)
                .into_iter()
                .map(|(key, buffer)| (key, buffer.text))
                .collect()),
            Self::Shared(sections) => {
                let sections = sections.lock().unwrap_or_else(PoisonError::into_inner);
                let mut output = IndexMap::new();
                for (key, buffer) in &sections.entries {
                    budget.charge_work(1 + key.len() + buffer.text.len())?;
                    budget.charge_expansion(1)?;
                    budget.charge_output(key.len())?;
                    budget.charge_output(buffer.text.len())?;
                    output.insert(key.clone(), buffer.text.clone());
                }
                Ok(output)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Sections {
    entries: IndexMap<String, Buffer>,
    shared: bool,
}

impl Sections {
    pub(super) fn shared() -> Self {
        Self {
            shared: true,
            ..Self::default()
        }
    }

    pub(super) fn has_content(&self, name: &str, budget: &RenderBudget) -> Result<bool> {
        let Some(section) = self.entries.get(name) else {
            return Ok(false);
        };
        if self.shared {
            budget.charge_work(section.text.len())?;
        }
        Ok(!matches!(section.text.trim_matches(php_space), "" | "0"))
    }

    pub(super) fn write(
        &self,
        out: &mut Buffer,
        name: &str,
        budget: &RenderBudget,
    ) -> Result<bool> {
        let Some(section) = self.entries.get(name) else {
            return Ok(false);
        };
        if self.shared {
            write_shared(out, section, budget, 0)?;
        } else {
            budget.charge_output(section.text.len())?;
            out.text.push_str(&section.text);
        }
        Ok(true)
    }

    pub(super) fn define(
        &mut self,
        name: &str,
        capture: Buffer,
        end: &SectionEnd,
        budget: &RenderBudget,
        buffers: &mut Vec<Buffer>,
    ) -> Result<()> {
        let Some(existing) = self.entries.get_mut(name) else {
            if self.shared {
                budget.charge_expansion(1)?;
                budget.charge_output(name.len())?;
            }
            self.entries.insert(name.to_owned(), capture);
            return Ok(());
        };
        match end {
            SectionEnd::Append => {
                budget.charge_output(capture.text.len())?;
                existing.append_reusing(capture, buffers);
            }
            SectionEnd::Overwrite => *existing = capture,
            _ if existing.parents.is_empty() => {}
            _ => {
                // Keep the original section until all charges and substitutions succeed.
                let mut merged = Buffer::default();
                let mut start = 0;
                for &position in &existing.parents {
                    let prefix = &existing.text[start..position];
                    budget.charge_output(prefix.len())?;
                    merged.text.push_str(prefix);
                    budget.charge_buffer_copy(&capture.text, &capture.parents)?;
                    merged.append_reusing(capture.clone(), buffers);
                    start = position;
                }
                let suffix = &existing.text[start..];
                budget.charge_output(suffix.len())?;
                merged.text.push_str(suffix);
                *existing = merged;
            }
        }
        Ok(())
    }
}

pub(super) fn write_shared(
    out: &mut Buffer,
    section: &Buffer,
    budget: &RenderBudget,
    prepaid_bytes: usize,
) -> Result<()> {
    const ESCAPED_PARENT: &str = "@@parent";
    let text = section.text.as_str();
    let scan_work = text.len().saturating_add(section.parents.len());
    budget.charge_work(scan_work)?;
    // Blade resolves escapes before removing parent placeholders. Their offsets
    // remain boundaries even though the placeholders have no stored text here.
    let spans = section
        .parents
        .iter()
        .copied()
        .chain(std::iter::once(text.len()))
        .scan(0, |start, end| {
            let span = &text[*start..end];
            *start = end;
            Some(span)
        });
    let escaped_count: usize = spans
        .clone()
        .map(|span| span.matches(ESCAPED_PARENT).count())
        .sum();
    if escaped_count != 0 {
        budget.charge_work(scan_work)?;
    }
    budget.charge_output((text.len() - escaped_count).saturating_sub(prepaid_bytes))?;
    if escaped_count == 0 {
        out.text.push_str(text);
    } else {
        for span in spans {
            let mut start = 0;
            for (position, _) in span.match_indices(ESCAPED_PARENT) {
                out.text.push_str(&span[start..position]);
                out.text.push_str("@parent");
                start = position + ESCAPED_PARENT.len();
            }
            out.text.push_str(&span[start..]);
        }
    }
    Ok(())
}
