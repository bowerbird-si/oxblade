use crate::{
    ast::{Component, ComponentAttr, ComponentAttrKind, Expr, ExprKind},
    error::{LimitDiagnostic, Result},
    extend::{matching, normalize},
    loader::{Loader, Source},
    span::Span,
    value::{Value, ValueMap},
};

use super::{
    Buffer, Error, Eval, Flow, IndexMap, PreparedResponse, Renderer, ViewState, at, fault,
};

impl<'e, 'a, L: Loader> Renderer<'e, 'a, L> {
    pub(crate) fn render_source(
        mut self,
        name: &str,
        source: Source,
        mut eval: Eval<'a, 'e>,
        fragment: Option<&str>,
    ) -> Result<String> {
        self.install_host(&mut eval)?;
        self.prepare_source_with_eval(name, &source, &mut eval, fragment)
            .map(PreparedResponse::into_clean_text)
    }

    pub(crate) fn prepare_source_with_eval(
        &mut self,
        name: &str,
        source: &Source,
        eval: &mut Eval<'a, 'e>,
        fragment: Option<&str>,
    ) -> Result<PreparedResponse> {
        let result = self
            .named_view(name, source, eval, None, None)
            .map_err(|error| self.diagnostic(error))?;
        if let Some(fragment) = fragment.and_then(|name| self.fragments.shift_remove(name)) {
            Ok(fragment.prepare(self.request))
        } else {
            Ok(result.prepare(self.request))
        }
    }

    pub(crate) fn render_inline_source(
        mut self,
        source: Source,
        eval: Eval<'a, 'e>,
    ) -> Result<String> {
        let mut eval = self.hosted(eval)?;
        self.without_structural(|renderer| renderer.view(&source, &mut eval, None, None))
            .map(|buffer| buffer.text)
            .map_err(|error| self.diagnostic(error))
    }

    pub(crate) fn render_fragments(
        &mut self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        fragments: Option<&[&str]>,
    ) -> Result<String> {
        if fragments.is_some_and(|names| names.len() > self.budget.remaining_expansion()) {
            return Err(LimitDiagnostic::FragmentSelection.error(None));
        }
        let source = self.env.loader.load_entry(name)?;
        let mut eval = self.hosted(self.env.evaluator(
            layers,
            self.request,
            self.budget.clone(),
        ))?;
        if let Some(names) = fragments {
            eval.charge_expansion(names.len())?;
        }
        let full = self
            .named_view(name, &source, &mut eval, None, None)
            .map_err(|error| self.diagnostic(error))?;
        let full_len = full.text.len();
        let full = full.finish();
        let result = (|| {
            let mut output = String::new();
            let mut append = |text: &str, original_len| {
                self.budget.charge_output(original_len)?;
                output.push_str(text);
                Ok(())
            };
            match fragments {
                Some(names) => {
                    for name in names {
                        if let Some(fragment) = self.fragments.get(*name) {
                            append(&fragment.text, fragment.text.len())?;
                        } else {
                            append(&full, full_len)?;
                        }
                    }
                }
                None => {
                    for fragment in self.fragments.values() {
                        append(&fragment.text, fragment.text.len())?;
                    }
                }
            }
            Ok(output)
        })();
        result.map_err(|error| self.diagnostic(error))
    }

    pub(crate) fn render_sections(
        &mut self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
    ) -> Result<IndexMap<String, String>> {
        let source = self.env.loader.load_entry(name)?;
        let mut eval = self.hosted(self.env.evaluator(
            layers,
            self.request,
            self.budget.clone(),
        ))?;
        self.without_structural(|renderer| {
            renderer.named_view(name, &source, &mut eval, None, None)
        })
        .map_err(|error| self.diagnostic(error))?;
        self.sections
            .take_output(&self.budget)
            .map_err(|error| self.diagnostic(error))
    }

    pub(crate) fn render_component(
        mut self,
        name: &str,
        props: ValueMap<'a>,
        eval: Eval<'a, 'e>,
    ) -> Result<String> {
        let mut eval = self.hosted(eval)?;
        let eval = &mut eval;
        let span = Span::default();
        self.budget
            .charge_work(1)
            .map_err(|error| at(error, span))?;
        for name in props.keys() {
            crate::attributes::validate_name(name).map_err(|error| fault(error.to_string()))?;
        }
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
            .component_without_tag(&component, eval, &mut ViewState::default(), &mut out, span)
            .map_err(|error| self.diagnostic(at(error, span)))?;
        if flow != Flow::Normal {
            return Err(fault("component flow exceeds enclosing loop depth"));
        }
        Ok(out.finish())
    }

    pub(crate) fn render_each(
        &mut self,
        name: &str,
        items: &Value<'a>,
        binding: &str,
        empty: Option<&str>,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
    ) -> Result<String> {
        let mut out = Buffer::default();
        let mut eval = self.hosted(self.env.evaluator(
            layers,
            self.request,
            self.budget.clone(),
        ))?;
        let entries = eval.entries(items)?;
        self.without_structural(|renderer| {
            renderer.each_values((name, binding), entries, empty, &mut eval, &mut out, None)
        })
        .map_err(|error| self.diagnostic(error))?;
        Ok(out.text)
    }

    pub(super) fn diagnostic(&mut self, mut error: Error) -> Error {
        for source in self.plain_sources.drain(..) {
            self.sources.add(source.name, source.text.as_ref());
        }
        if let Some(location) = error.span.and_then(|span| self.sources.location(span)) {
            error.append_location(location);
        }
        self.env.loader.diagnose(&error, &self.sources);
        error
    }

    pub(super) fn apply_view_events(&self, name: &str, eval: &mut Eval<'a, '_>) -> Result<()> {
        let extensions = &self.env.extensions;
        if extensions.creators.is_empty() && extensions.composers.is_empty() {
            return Ok(());
        }
        let name = normalize(name);
        for event in
            matching(&extensions.creators, &name).chain(matching(&extensions.composers, &name))
        {
            for (name, value) in event.run(
                &name,
                eval,
                self.callback_request(true)?,
                &extensions.display,
            )? {
                eval.bind(name, value, false);
            }
        }
        Ok(())
    }
}
