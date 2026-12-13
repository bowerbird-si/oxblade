use std::sync::Arc;

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    compile::Program,
    engine::{Environment, RenderBudget, RequestContext},
    error::{Error, Frame, LimitDiagnostic, Result},
    library::{boolean, fault},
    loader::{Loader, Source, component_views, missing_view},
    parser::{self, EchoOptions},
    render::Renderer,
    span::SourceMap,
    value::{Value, ValueMap, check_owned_layer},
};

impl<L: Loader> Environment<L> {
    /// Evaluates a registered condition, as Laravel's `Blade::check` does.
    pub fn check_condition(&self, name: &str, values: &[Value<'_>]) -> Result<bool> {
        let callback = self
            .extensions
            .conditions
            .get(name)
            .map(|(callback, _)| callback)
            .or_else(|| {
                self.extensions
                    .legacy_conditions
                    .contains(name)
                    .then(|| self.helpers.get(name))
                    .flatten()
            })
            .ok_or_else(|| fault(format!("unknown condition `{name}`")))?;
        boolean(&callback(values)?)
    }

    /// Tokenizes authored text with the registered syntax, without running source hooks.
    #[doc(hidden)]
    pub fn lex_authored_source(&self, source: &str) -> crate::lexer::Lexed {
        crate::lexer::lex(
            crate::span::FileId(0),
            source,
            &self.directives,
            crate::lexer::Mode::Template,
        )
    }

    /// Compiles a source with this environment's extensions and registers its diagnostic spans.
    pub fn compile_source(&self, source: &Source, sources: &mut SourceMap) -> Result<Arc<Program>> {
        super::compile(
            &self.loader,
            source,
            sources,
            &self.directives,
            &self.extensions,
            None,
            true,
        )
    }

    pub(crate) fn compile_region_source(
        &self,
        source: &Source,
        sources: &mut SourceMap,
        budget: &RenderBudget,
    ) -> Result<Arc<Program>> {
        super::compile(
            &self.loader,
            source,
            sources,
            &self.directives,
            &self.extensions,
            Some(budget),
            true,
        )
    }

    /// Parses a view for static checking using the configured directive and source hooks.
    ///
    /// Plain input keeps all parser diagnostics. Source transformation failures surface as
    /// compilation diagnostics because the original text may no longer correspond to the spans.
    pub fn parse_source(
        &self,
        source: &Source,
        sources: &mut SourceMap,
    ) -> Result<crate::parser::Parsed> {
        if self.has_source_transforms() {
            return super::compile(
                &self.loader,
                source,
                sources,
                &self.directives,
                &self.extensions,
                None,
                false,
            )
            .map(|program| crate::parser::Parsed {
                template: program.template().clone(),
                errors: Vec::new(),
            });
        }
        let file = sources
            .add(&source.name, source.text.as_ref())
            .ok_or_else(|| LimitDiagnostic::ViewSourceSize.error(None))?;
        let (parsed, echo_spans) = parser::parse_with_echo_sources(
            file,
            &source.text,
            &self.directives,
            EchoOptions {
                memo: None,
                callbacks: &self.extensions.echo_sources,
                budget: None,
            },
        );
        sources.set_edit_source(file, Some(parsed.template.span.end), echo_spans);
        Ok(parsed)
    }

    /// Compiles each supplied view and collects all load and compile failures for a cache check.
    ///
    /// The caller enumerates views through its application's loader or finder.
    pub fn compile_views<'n>(&self, names: impl IntoIterator<Item = &'n str>) -> Vec<Error> {
        names
            .into_iter()
            .filter_map(|name| {
                let mut sources = SourceMap::new();
                self.loader
                    .load_entry(name)
                    .and_then(|source| self.compile_source(&source, &mut sources))
                    .err()
                    .map(|error| {
                        let mut error = error.with_frame(Frame {
                            name: name.into(),
                            span: None,
                        });
                        if let Some(location) = error.span.and_then(|span| sources.location(span)) {
                            error.append_location(location);
                        }
                        self.loader.diagnose(&error, &sources);
                        error
                    })
            })
            .collect()
    }

    /// Tests whether a named view can be found.
    pub fn exists(&self, name: &str) -> Result<bool> {
        Ok(self.loader.find(name)?.is_some())
    }

    /// Renders the first existing view from a list of candidates.
    pub fn first<'a>(&self, names: &[&str], data: ValueMap<'a>) -> Result<String> {
        let data = check_owned_layer(data)?;
        for &name in names {
            if let Some(source) = self.loader.find(name)? {
                let request = RequestContext::default();
                let renderer = Renderer::new(self, &request);
                let eval = self.evaluator([data], &request, renderer.budget.clone());
                return renderer.render_source(name, source, eval, None);
            }
        }
        Err(missing_view(""))
    }

    /// Renders a child view and binds it under the supplied key.
    ///
    /// An HTML render binds trusted HTML. A plain-text render binds a string that
    /// an HTML parent escapes normally.
    pub fn nest<'a>(
        &self,
        data: &mut ValueMap<'a>,
        key: impl Into<String>,
        child: &str,
        child_data: ValueMap<'a>,
    ) -> Result<()> {
        let rendered = self.render(child, child_data)?;
        let value = if self.plain_text {
            Value::string(rendered)
        } else {
            Value::html(rendered)
        };
        if let Some(mut previous) = data.insert(key.into(), value) {
            previous.reject_if_too_deep();
        }
        Ok(())
    }

    /// Renders a view when the condition is true, or returns an empty string.
    pub fn render_when<'a>(
        &self,
        condition: bool,
        name: &str,
        data: ValueMap<'a>,
    ) -> Result<String> {
        if condition {
            self.render(name, data)
        } else {
            drop(check_owned_layer(data)?);
            Ok(String::new())
        }
    }

    /// Renders a view when the condition is false, or returns an empty string.
    pub fn render_unless<'a>(
        &self,
        condition: bool,
        name: &str,
        data: ValueMap<'a>,
    ) -> Result<String> {
        self.render_when(!condition, name, data)
    }

    /// Renders a partial for each item with local `key` and item bindings.
    ///
    /// Empty collections can use a fallback view or explicitly trusted `raw|` text.
    pub fn render_each<'a>(
        &self,
        name: &str,
        items: Value<'a>,
        binding: &str,
        empty: Option<&str>,
    ) -> Result<String> {
        self.render_each_layers(name, items, binding, empty, [], &RequestContext::default())
    }

    /// Renders repeated isolated views using the supplied shared layers and request facts.
    pub fn render_each_layers<'a>(
        &self,
        name: &str,
        mut items: Value<'a>,
        binding: &str,
        empty: Option<&str>,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
    ) -> Result<String> {
        items.reject_if_too_deep();
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.render_each(name, &items, binding, empty, layers)
        })
    }

    /// Renders a view and returns the completed section contents.
    pub fn render_sections<'a>(
        &self,
        name: &str,
        data: ValueMap<'a>,
    ) -> Result<IndexMap<String, String>> {
        self.render_section_layers(name, [data], &RequestContext::default())
    }

    /// Captures every section using the supplied layers and request facts.
    ///
    /// With an opted-in [`crate::engine::RenderState`], returns a metered snapshot
    /// of all completed sections in the active trust mode without clearing them.
    pub fn render_section_layers<'a>(
        &self,
        name: &str,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
    ) -> Result<IndexMap<String, String>> {
        self.with_view_layers(name, layers, request, |renderer, layers| {
            renderer.render_sections(name, layers)
        })
    }

    /// Renders a Blade string using the environment's full extension configuration.
    pub fn render_str<'a>(&self, template: &str, data: ValueMap<'a>) -> Result<String> {
        let request = RequestContext::default();
        let renderer = Renderer::new(self, &request);
        let eval = self.evaluator([data], &request, renderer.budget.clone());
        renderer.render_inline_source(Source::new("<inline>", template), eval)
    }

    /// Renders a registered or anonymous component with the given props and an empty slot.
    pub fn render_component<'a>(&self, name: &str, props: ValueMap<'a>) -> Result<String> {
        let props = check_owned_layer(props)?;
        let request = RequestContext::default();
        let renderer = Renderer::new(self, &request);
        let eval = self.evaluator([], &request, renderer.budget.clone());
        renderer.render_component(name, props, eval)
    }

    /// Converts typed, serializable view data, applying named display handlers by shape.
    ///
    /// The serializer bounds nesting at 128 levels. Custom serializers must use
    /// bounded stack space for work they do before calling oxblade's serializer
    /// methods, including when delegating to serde_json's map-key serializer.
    pub fn shape_data<'a>(&self, data: &(impl crate::Shape + Serialize)) -> Result<ValueMap<'a>> {
        super::display_data(data, &self.extensions.display)
    }

    /// Renders a typed view with its named display handlers.
    ///
    /// Models must meet the serialization requirements in [`Self::shape_data`].
    pub fn render_model<T: crate::View>(&self, model: &T) -> Result<String> {
        self.render(T::NAME, self.shape_data(model)?)
    }

    /// Returns the view that a registered include directive targets.
    pub fn registered_include_alias(&self, name: &str) -> Option<&str> {
        self.aliases.get(name).map(String::as_str)
    }

    /// Returns the exact class or view name an alias targets.
    pub fn registered_component_alias(&self, name: &str) -> Option<&str> {
        self.component_aliases.get(name).map(String::as_str)
    }

    /// Lists anonymous component candidates in resolution order before loader-specific fallback.
    pub fn anonymous_component_candidates(&self, name: &str) -> Vec<String> {
        let mut candidates = Vec::new();
        if let Some((namespace, local)) = name.split_once("::") {
            candidates.extend(component_views(&format!("{namespace}::components.{local}")));
            if let Some(directory) = self.anonymous_component_namespaces.get(namespace) {
                candidates.extend(component_views(local).into_iter().map(|view| {
                    let logical = view.strip_prefix("components.").unwrap_or(&view);
                    format!("{directory}.{logical}")
                }));
            }
        }
        candidates.extend(component_views(name));
        candidates
    }

    /// Returns shapes added by view callbacks in the order they are applied.
    pub fn view_shapes(
        &self,
        view: &str,
        types: &mut crate::shape::TypeRegistry,
    ) -> Vec<crate::shape::TypeDesc> {
        let name = super::normalize(view);
        super::matching(&self.extensions.creators, &name)
            .chain(super::matching(&self.extensions.composers, &name))
            .map(|event| (event.describe)(types))
            .collect()
    }
}
