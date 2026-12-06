use std::{
    collections::HashMap,
    sync::{Arc, PoisonError, RwLock},
};

use crate::{
    compile::Program,
    error::{Error, LimitDiagnostic, Result},
    loader::{Loader, Source},
    parser::EchoOptions,
    span::{File, FileId, SourceMap},
};

use super::Environment;

#[derive(Default)]
pub(super) struct Programs(RwLock<HashMap<String, Compiled>>);

struct Compiled {
    text: Arc<str>,
    program: Arc<Program>,
    prepared: Option<Arc<File>>,
}

impl<L: Loader> Environment<L> {
    pub(crate) fn has_source_transforms(&self) -> bool {
        !self.extensions.prepare.is_empty()
            || !self.extensions.precompilers.is_empty()
            || !self.directives.compile_config.templates().is_empty()
    }

    pub(crate) fn cached_transformed_program(
        &self,
        source: &Source,
        sources: &mut SourceMap,
    ) -> Result<Arc<Program>> {
        if self.extensions.has_unkeyed_source_hook || self.structural_component_lookup() {
            return self.compile_source(source, sources);
        }
        let file = sources.next_file_id().ok_or_else(source_limit)?;
        if let Some((program, Some(prepared))) = self.program_hit(source, file) {
            sources.push_file(prepared);
            return Ok(program);
        }
        let program = self.compile_source(source, sources)?;
        self.store_program(source, &program, sources.file(file).cloned());
        Ok(program)
    }

    pub(crate) fn cached_program(&self, source: &Source, file: FileId) -> Result<Arc<Program>> {
        // The shared loader key sees resolved view names. This outer
        // source-only cache must not mask a changed anonymous view winner.
        let cache = !self.structural_component_lookup()
            || !crate::lexer::may_project_component_tags(&source.text);
        if cache && let Some((program, _)) = self.program_hit(source, file) {
            return Ok(program);
        }
        u32::try_from(source.text.len()).map_err(|_| source_limit())?;
        let program = crate::extend::compile_program(
            &self.loader,
            source,
            file,
            &self.directives,
            EchoOptions {
                memo: None,
                callbacks: &self.extensions.echo_sources,
                budget: None,
            },
        )?;
        if cache {
            self.store_program(source, &program, None);
        }
        Ok(program)
    }

    fn structural_component_lookup(&self) -> bool {
        let config = &self.directives.compile_config;
        config.has_structural() && config.component_tags_enabled()
    }

    fn program_hit(
        &self,
        source: &Source,
        file: FileId,
    ) -> Option<(Arc<Program>, Option<Arc<File>>)> {
        let programs = self
            .programs
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let hit = programs.get(&source.name)?;
        if hit.program.template.span.file == file
            && (Arc::ptr_eq(&hit.text, &source.text) || hit.text == source.text)
        {
            return Some((Arc::clone(&hit.program), hit.prepared.clone()));
        }
        None
    }

    fn store_program(&self, source: &Source, program: &Arc<Program>, prepared: Option<Arc<File>>) {
        // Never hold the lock while loading or compiling. Concurrent misses may compile
        // independently. Each render keeps its own Arc and subsequent hits verify the source.
        self.programs
            .0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                source.name.clone(),
                Compiled {
                    text: Arc::clone(&source.text),
                    program: Arc::clone(program),
                    prepared,
                },
            );
    }
}

fn source_limit() -> Error {
    LimitDiagnostic::ViewSourceSize.error(None)
}
