#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use oxblade::{
    ast::{EchoKind, NodeKind},
    compile::Program,
    engine::Environment,
    error::{Error, ErrorKind, Result},
    loader::{CompileConfig, Loader, MemoryLoader, Source},
    region::Registration,
    span::FileId,
};

type Cache = HashMap<(Source, FileId, CompileConfig), Arc<Program>>;

#[derive(Clone, Default)]
struct CachingLoader {
    views: MemoryLoader,
    cache: Rc<RefCell<Cache>>,
    calls: Rc<RefCell<Vec<(Source, CompileConfig)>>>,
    reject_raw: bool,
}

impl Loader for CachingLoader {
    fn load(&self, name: &str) -> Result<Source> {
        self.views.load(name)
    }

    fn compile_with_config(
        &self,
        source: &Source,
        file: FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        self.calls
            .borrow_mut()
            .push((source.clone(), config.clone()));
        let key = (source.clone(), file, config.clone());
        if let Some(program) = self.cache.borrow().get(&key) {
            return Ok(Arc::clone(program));
        }
        let program = compile()?;
        if self.reject_raw
            && let Some(node) = program
                .template()
                .nodes
                .iter()
                .find(|node| matches!(node.kind, NodeKind::Echo(EchoKind::Raw, _)))
        {
            return Err(Error::new(ErrorKind::Check, "raw echo rejected", node.span));
        }
        let program = Arc::new(program);
        self.cache.borrow_mut().insert(key, Arc::clone(&program));
        Ok(program)
    }
}

#[test]
fn template_expansion_runs_through_the_loader_check() {
    let loader = CachingLoader {
        reject_raw: true,
        ..Default::default()
    };
    let env = Environment::builder(loader.clone())
        .directive("badge", "<span>{!! {0} !!}</span>")
        .unwrap()
        .build();
    let error = env
        .render_str("@badge('<b>x</b>')", Default::default())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Check);
    assert!(error.message.contains("raw echo rejected"), "{error}");
    assert_eq!(loader.calls.borrow().len(), 1);
    assert!(loader.cache.borrow().is_empty());
}

#[test]
fn template_text_partitions_the_shared_cache_even_for_an_unchanged_source() {
    let loader = CachingLoader {
        views: MemoryLoader::new()
            .view("page", "@include('chip')@include('chip')")
            .view("chip", "@chip('new')"),
        ..Default::default()
    };
    for (tag, expected) in [("b", "<b>new</b><b>new</b>"), ("i", "<i>new</i><i>new</i>")] {
        let env = Environment::builder(loader.clone())
            .directive("chip", format!("<{tag}>{{{{ {{0}} }}}}</{tag}>"))
            .unwrap()
            .build();
        for _ in 0..2 {
            assert_eq!(env.render("page", Default::default()).unwrap(), expected);
        }
    }

    let calls = loader.calls.borrow();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].0, calls[2].0);
    assert_ne!(calls[0].1, calls[2].1);
    assert_ne!(calls[1].1, calls[3].1);
    assert_eq!(calls[1].1.cache_slot(), calls[3].1.cache_slot());
    assert_eq!(loader.cache.borrow().len(), 4);
}

#[test]
fn identified_hooks_run_once_per_source_and_partition_shared_cache_by_version() {
    let loader = CachingLoader {
        views: MemoryLoader::new()
            .view("page", "@include('chip')@include('chip')")
            .view("chip", "ORIGINAL"),
        ..Default::default()
    };
    let prepare_calls = Arc::new(AtomicUsize::new(0));
    let precompiler_calls = Arc::new(AtomicUsize::new(0));
    for version in ["1", "1", "2"] {
        let prepares = Arc::clone(&prepare_calls);
        let precompiles = Arc::clone(&precompiler_calls);
        let env = Environment::builder(loader.clone())
            .prepare_source_with_registration(
                Registration::new("example.prepare", "1"),
                move |text| {
                    prepares.fetch_add(1, Ordering::Relaxed);
                    text.replace("ORIGINAL", "PREPARED")
                },
            )
            .precompiler_with_registration(
                Registration::new("example.precompile", version),
                move |text| {
                    precompiles.fetch_add(1, Ordering::Relaxed);
                    text.replace("PREPARED", "done")
                },
            )
            .build();
        for _ in 0..2 {
            assert_eq!(env.render("page", Default::default()).unwrap(), "donedone");
        }
    }

    let calls = loader.calls.borrow();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[1], calls[3]);
    assert_eq!(calls[1].0, calls[5].0);
    assert_ne!(calls[1].1, calls[5].1);
    assert_eq!(loader.cache.borrow().len(), 4);
    assert_eq!(prepare_calls.load(Ordering::Relaxed), 6);
    assert_eq!(precompiler_calls.load(Ordering::Relaxed), 6);
}

#[test]
fn transformed_program_cache_preserves_diagnostics_and_refreshes_when_source_changes() {
    let loader = CachingLoader::default();
    let env = Environment::builder(loader.clone())
        .prepare_source_with_registration(Registration::new("example.prefix", "1"), |text| {
            format!("prefix\n{text}")
        })
        .directive("chip", "{{ {0} }}")
        .unwrap()
        .build();
    let first = env
        .render_str("@chip(missing)", Default::default())
        .unwrap_err();
    let cached = env
        .render_str("@chip(missing)", Default::default())
        .unwrap_err();
    assert!(first.message.contains("at <inline>:3:"), "{first}");
    assert_eq!(first.message, cached.message);
    assert_eq!(first.span, cached.span);
    assert_eq!(loader.calls.borrow().len(), 1);
    assert_eq!(
        env.render_str("@chip('ok')", Default::default()).unwrap(),
        "prefix\nok"
    );
    assert_eq!(loader.calls.borrow().len(), 2);
}
