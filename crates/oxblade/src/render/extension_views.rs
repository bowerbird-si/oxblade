use crate::{
    ast::{Component, ComponentAttr, ComponentAttrKind, Expr, ExprKind},
    error::Result,
    extend::{matching, normalize},
    loader::{Loader, Source},
    span::Span,
    value::{Value, ValueMap},
};

use super::{Buffer, Error, Evaluator, Flow, IndexMap, Renderer, ViewState, at, fault};

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(crate) fn render_source(
        mut self,
        name: &str,
        source: Source,
        eval: Evaluator<'a>,
        fragment: Option<&str>,
    ) -> Result<String> {
        let result = self
            .named_view(name, source, eval, None, None)
            .map_err(|error| self.diagnostic(error))?;
        Ok(fragment
            .and_then(|name| self.fragments.remove(name))
            .unwrap_or(result.text))
    }

    pub(crate) fn render_sections(
        mut self,
        name: &str,
        source: Source,
        eval: Evaluator<'a>,
    ) -> Result<IndexMap<String, String>> {
        self.named_view(name, source, eval, None, None)
            .map_err(|error| self.diagnostic(error))?;
        Ok(self
            .sections
            .into_iter()
            .map(|(key, buffer)| (key, buffer.text))
            .collect())
    }

    pub(crate) fn render_component(
        mut self,
        name: &str,
        props: ValueMap<'a>,
        eval: &mut Evaluator<'a>,
    ) -> Result<String> {
        let span = Span::default();
        let attributes = props
            .into_iter()
            .enumerate()
            .map(|(index, (name, value))| {
                let binding = format!("__oxblade_prop_{index}");
                eval.bind(binding.clone(), value, false);
                ComponentAttr {
                    span,
                    kind: ComponentAttrKind::Bound {
                        name,
                        value: Expr {
                            span,
                            kind: ExprKind::Path(vec![binding]),
                        },
                    },
                }
            })
            .collect();
        let component = Component {
            name: name.into(),
            attributes,
            body: Vec::new(),
            self_closing: true,
        };
        let mut out = Buffer::default();
        let flow = self
            .component(&component, eval, &mut ViewState::default(), &mut out, span)
            .map_err(|error| self.diagnostic(at(error, span)))?;
        if flow != Flow::Normal {
            return Err(fault("component flow exceeds enclosing loop depth"));
        }
        Ok(out.text)
    }

    pub(crate) fn render_each(
        mut self,
        name: &str,
        items: &Value<'a>,
        binding: &str,
        empty: Option<&str>,
        eval: &Evaluator<'a>,
    ) -> Result<String> {
        let mut out = Buffer::default();
        self.each_values(
            (name, binding),
            eval.entries(items)?,
            empty,
            eval,
            &mut out,
            None,
        )
        .map_err(|error| self.diagnostic(error))?;
        Ok(out.text)
    }

    pub(super) fn diagnostic(&self, mut error: Error) -> Error {
        if let Some(location) = error.span.and_then(|span| self.sources.location(span)) {
            error.message.push_str(&format!(
                " at {}:{}:{}",
                location.name, location.line, location.column
            ));
        }
        self.env.loader.diagnose(&error, &self.sources);
        error
    }

    pub(super) fn apply_view_events(&self, name: &str, eval: &mut Evaluator<'a>) -> Result<()> {
        let extensions = &self.env.extensions;
        if extensions.creators.is_empty() && extensions.composers.is_empty() {
            return Ok(());
        }
        let name = normalize(name);
        for event in
            matching(&extensions.creators, &name).chain(matching(&extensions.composers, &name))
        {
            for (name, value) in event.run(&name, eval, &extensions.display)? {
                eval.bind(name, value, false);
            }
        }
        Ok(())
    }
}
