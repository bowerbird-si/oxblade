#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use oxblade::{
    check::{Checker, DiagnosticKind, Scope},
    compile::Program,
    engine::Environment,
    error::{Error, ErrorKind, Result},
    loader::{CompileConfig, Loader, MemoryLoader, Source},
    region::Registration,
    span::{FileId, SourceMap},
    value::{Value, ValueMap},
};

const ECHO: Registration = Registration::new("example.echo", "1");

fn greeting(source: &str) -> Result<Option<String>> {
    Ok(source.trim().eq("GREETING").then(|| "'HELLO'".to_owned()))
}

fn named(name: &str, value: Value<'static>) -> ValueMap<'static> {
    ValueMap::from([(name.to_owned(), value)])
}

#[test]
fn rewrites_escaped_echoes_in_text_and_component_attributes() {
    let loader = MemoryLoader::new()
        .view("components.card", "[{{ title }}]")
        .view("page", "{{ GREETING }}|<x-card title=\"{{ GREETING }}\" />");
    let env = Environment::builder(loader)
        .echo_source(ECHO, greeting)
        .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "HELLO|[HELLO]"
    );
}

#[test]
fn an_unchanged_source_keeps_its_exact_positions() {
    for registered in [false, true] {
        let builder = Environment::builder(MemoryLoader::new());
        let env = if registered {
            builder.echo_source(ECHO, |_| Ok(None)).build()
        } else {
            builder.build()
        };
        let error = env
            .render_str("ab{{ 'x' | upper }}cd", Default::default())
            .unwrap_err();
        assert_eq!(error.to_string(), "unexpected token `|` at <inline>:1:10");
    }
}

#[test]
fn transforms_run_in_registration_order_on_each_others_result() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let first = Arc::clone(&seen);
    let second = Arc::clone(&seen);
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(Registration::new("example.first", "1"), move |source| {
            first.lock().unwrap().push(source.to_owned());
            Ok(Some(format!("({source}) + '!'")))
        })
        .echo_source(Registration::new("example.second", "1"), move |source| {
            second.lock().unwrap().push(source.to_owned());
            Ok(Some(format!("({source}) + '?'")))
        })
        .build();
    assert_eq!(
        env.render_str("{{ name }}", named("name", Value::string("Jane")))
            .unwrap(),
        "Jane!?"
    );
    assert_eq!(*seen.lock().unwrap(), [" name ", "( name ) + '!'"]);
}

#[test]
fn a_transform_error_is_reported_at_the_echo() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |source| {
            if source.contains('|') {
                Err(Error::new(
                    ErrorKind::Syntax,
                    "filter expected after `|`",
                    None,
                ))
            } else {
                Ok(None)
            }
        })
        .build();
    let error = env
        .render_str("ab{{ 'a' | }}cd", Default::default())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Syntax);
    assert_eq!(
        error.to_string(),
        "filter expected after `|` at <inline>:1:5"
    );
    let span = error.span.expect("the echo's range");
    assert_eq!((span.start, span.end), (4, 11));

    assert_eq!(
        env.render_str("ab{{ 'a' }}cd", Default::default()).unwrap(),
        "abacd"
    );
}

#[test]
fn positions_in_rewritten_source_stay_inside_the_echo() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |_| Ok(Some("'a' +".to_owned())))
        .build();
    let error = env
        .render_str("12345{{ A }}67890", Default::default())
        .unwrap_err();
    assert_eq!(error.to_string(), "expected an expression at <inline>:1:11");
    let span = error.span.expect("the echo's range");
    assert_eq!((span.start, span.end), (10, 10));
}

#[test]
fn a_transform_may_not_exceed_the_template_expansion_limit() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |_| Ok(Some("x".repeat(8 * 1024 * 1024 + 1))))
        .build();
    let error = env.render_str("{{ A }}", Default::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(
        error.to_string(),
        "echo source transform exceeds 8 MiB at <inline>:1:3"
    );
}

#[test]
fn raw_legacy_escaped_and_protected_echos_are_not_transformed() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = Arc::clone(&calls);
    let template = concat!(
        "{!! GREETING !!}|{{{ GREETING }}}|@{{ GREETING }}|",
        "@verbatim{{ GREETING }}@endverbatim|{{-- {{ GREETING }} --}}|",
        "@code let x = 1; @endcode|{{ GREETING }}"
    );
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, move |source| {
            record.lock().unwrap().push(source.to_owned());
            greeting(source)
        })
        .build();
    assert_eq!(
        env.render_str(template, named("GREETING", Value::html("Jane")))
            .unwrap(),
        "Jane|Jane|{{ GREETING }}|{{ GREETING }}|||HELLO"
    );
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn blade_comments_are_removed_before_the_transform() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, move |source| {
            record.lock().unwrap().push(source.to_owned());
            greeting(source)
        })
        .build();
    assert_eq!(
        env.render_str("{{ GREETING {{-- note --}} }}", Default::default())
            .unwrap(),
        "HELLO"
    );
    assert_eq!(*seen.lock().unwrap(), [" GREETING  "]);

    let keep = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |_| Ok(None))
        .build();
    assert_eq!(
        keep.render_str("{{ 'a' {{-- note --}} }}", Default::default())
            .unwrap(),
        "a"
    );
}

type Cache = HashMap<(Source, FileId, CompileConfig), Arc<Program>>;

#[derive(Clone, Default)]
struct CachingLoader {
    views: MemoryLoader,
    cache: Rc<RefCell<Cache>>,
    calls: Rc<RefCell<Vec<(Source, CompileConfig)>>>,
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
        let program = Arc::new(compile()?);
        self.cache.borrow_mut().insert(key, Arc::clone(&program));
        Ok(program)
    }
}

#[test]
fn the_registration_partitions_a_shared_cache_by_identity_and_version() {
    let loader = CachingLoader {
        views: MemoryLoader::new().view("page", "{{ GREETING }}"),
        ..Default::default()
    };
    for (registration, expected) in [
        (Registration::new("example.echo", "2"), "HI"),
        (ECHO, "HELLO"),
        (ECHO, "HELLO"),
    ] {
        let env = Environment::builder(loader.clone())
            .echo_source(registration, move |source| {
                Ok(source
                    .trim()
                    .eq("GREETING")
                    .then(|| format!("'{expected}'")))
            })
            .build();
        for _ in 0..2 {
            assert_eq!(env.render("page", Default::default()).unwrap(), expected);
        }
    }
    let before = loader.calls.borrow().len();
    Environment::builder(loader.clone())
        .build()
        .render("page", Default::default())
        .unwrap_err();

    let calls = loader.calls.borrow();
    assert_eq!(calls.len(), before + 1);
    assert_ne!(calls[0].1, calls[1].1);
    assert_eq!(calls[1].1, calls[2].1);
    assert_ne!(calls[1].1, calls[before].1);
    assert!(calls[before].1.is_default());
    // The third environment reused the second one's program; the plain one compiled its own.
    assert_eq!(loader.cache.borrow().len(), 3);
}

#[test]
fn the_checker_sees_rewritten_echoes() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |source| {
            Ok(source
                .trim()
                .eq("GREETING")
                .then(|| "no_such_helper()".to_owned()))
        })
        .build();
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(
            &Source::new("view.blade.html", "{{ GREETING }}"),
            &mut sources,
        )
        .unwrap();
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let registry = Default::default();
    let report = Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
    assert!(
        report.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == DiagnosticKind::Error
                && diagnostic.message.contains("no_such_helper")
        }),
        "{:?}",
        report.diagnostics
    );
}
