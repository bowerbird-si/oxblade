use std::sync::Arc;

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    compile::Program,
    engine::{Environment, RequestContext},
    error::{Error, Frame, Result},
    library::{boolean, fault},
    loader::{Loader, Source, missing_view},
    render::Renderer,
    span::SourceMap,
    value::{Value, ValueMap},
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

    /// Compiles a source with this environment's extensions and registers its diagnostic spans.
    pub fn compile_source(&self, source: &Source, sources: &mut SourceMap) -> Result<Arc<Program>> {
        super::compile(
            &self.loader,
            source,
            sources,
            &self.directives,
            &self.extensions,
        )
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
                    .load(name)
                    .and_then(|source| self.compile_source(&source, &mut sources))
                    .err()
                    .map(|error| {
                        let mut error = error.with_frame(Frame {
                            name: name.into(),
                            span: None,
                        });
                        if let Some(location) = error.span.and_then(|span| sources.location(span)) {
                            error.message.push_str(&format!(
                                " at {}:{}:{}",
                                location.name, location.line, location.column
                            ));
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
        for &name in names {
            if let Some(source) = self.loader.find(name)? {
                let request = RequestContext::default();
                let eval = self.evaluator([data], &request);
                return Renderer::new(self, &request).render_source(name, source, eval, None);
            }
        }
        Err(missing_view(&names.join(", ")))
    }

    /// Renders a child view and binds its HTML under the supplied key.
    pub fn nest<'a>(
        &self,
        data: &mut ValueMap<'a>,
        key: impl Into<String>,
        child: &str,
        child_data: ValueMap<'a>,
    ) -> Result<()> {
        data.insert(key.into(), Value::html(self.render(child, child_data)?));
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
        let request = RequestContext::default();
        let eval = self.evaluator([], &request);
        Renderer::new(self, &request).render_each(name, &items, binding, empty, &eval)
    }

    /// Renders a view and returns the completed section contents.
    pub fn render_sections<'a>(
        &self,
        name: &str,
        data: ValueMap<'a>,
    ) -> Result<IndexMap<String, String>> {
        let source = self.loader.load(name)?;
        let request = RequestContext::default();
        let eval = self.evaluator([data], &request);
        Renderer::new(self, &request).render_sections(name, source, eval)
    }

    /// Renders a Blade string using the environment's full extension configuration.
    pub fn render_str<'a>(&self, template: &str, data: ValueMap<'a>) -> Result<String> {
        let request = RequestContext::default();
        let eval = self.evaluator([data], &request);
        Renderer::new(self, &request).render_source(
            "<inline>",
            Source::new("<inline>", template),
            eval,
            None,
        )
    }

    /// Renders a registered or anonymous component with the given props and an empty slot.
    pub fn render_component<'a>(&self, name: &str, props: ValueMap<'a>) -> Result<String> {
        let request = RequestContext::default();
        let mut eval = self.evaluator([], &request);
        Renderer::new(self, &request).render_component(name, props, &mut eval)
    }

    /// Converts typed, serializable view data, applying named display handlers by shape.
    pub fn shape_data<'a>(&self, data: &(impl crate::Shape + Serialize)) -> Result<ValueMap<'a>> {
        super::display_data(data, &self.extensions.display)
    }

    /// Renders a typed view with its named display handlers.
    pub fn render_model<T: crate::View>(&self, model: &T) -> Result<String> {
        self.render(T::NAME, self.shape_data(model)?)
    }

    /// Adds the environment's custom condition signatures to a checker.
    #[cfg(feature = "dev-wp12")]
    pub fn configure_checker(&self, checker: &mut crate::check::Checker<'_>) {
        use crate::{check::Signature, shape::TypeDesc};

        checker
            .conditions
            .extend(
                self.extensions
                    .conditions
                    .iter()
                    .map(|(name, (_, parameters))| {
                        (
                            name.clone(),
                            Signature::new(parameters.clone(), TypeDesc::Bool),
                        )
                    }),
            );
        if !self.extensions.conditions.is_empty() || !self.extensions.legacy_conditions.is_empty() {
            checker.helpers.insert(
                "Blade::check".into(),
                Signature {
                    parameters: vec![TypeDesc::String],
                    variadic: Some(TypeDesc::Any),
                    returns: TypeDesc::Bool,
                },
            );
        }
    }

    /// Returns shapes added by view callbacks in the order they are applied.
    #[cfg(feature = "dev-wp12")]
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
