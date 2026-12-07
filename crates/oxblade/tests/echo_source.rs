#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use oxblade::{
    check::{Checker, DiagnosticKind, Scope},
    compile::Program,
    engine::{Environment, RenderBudget, RequestContext},
    error::{Error, ErrorKind, LimitKind, Result},
    loader::{CompileConfig, Loader, MemoryLoader, Source},
    region::{
        RegionEntry, RegionIdentity, RegionSelection, RegionState, Registration,
        SelectionDescriptor,
    },
    span::{FileId, SourceMap, Span},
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
fn the_public_directive_table_retains_its_auto_traits() {
    fn assert_traits<T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe>() {}
    assert_traits::<oxblade::lexer::DirectiveTable>();
}

#[test]
fn downstream_code_can_construct_and_match_the_original_field_variant() {
    use oxblade::ast::{Expr, ExprKind, Literal};

    let field = ExprKind::Field {
        receiver: Box::new(Expr {
            span: Span::default(),
            kind: ExprKind::Literal(Literal::Null),
        }),
        name: "field".into(),
        optional: true,
    };
    let ExprKind::Field {
        receiver,
        name,
        optional,
    } = field
    else {
        unreachable!();
    };
    assert!(matches!(receiver.kind, ExprKind::Literal(Literal::Null)));
    assert_eq!(name, "field");
    assert!(optional);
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
                    Span::new(FileId(99), 40, 42),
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
    assert_eq!(error.span, Some(Span::new(FileId(0), 4, 11)));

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
fn rewritten_spans_use_utf8_boundaries_in_the_original_echo() {
    let source = Source::new("view.blade.html", "prefix\n{{é}}");
    let env = Environment::builder(MemoryLoader::new().view("page", source.text.as_ref()))
        .echo_source(ECHO, |_| Ok(Some("a#".to_owned())))
        .build();
    let mut sources = SourceMap::new();
    let parsed = env.parse_source(&source, &mut sources).unwrap();
    let span = parsed.errors[0].span.unwrap();
    assert_eq!(span.slice(&source.text), Some("é"));
    let location = sources.location(span).unwrap();
    assert_eq!((location.line, location.column), (2, 3));

    let error = env.render("page", Default::default()).unwrap_err();
    assert_eq!(error.span, Some(span));
    assert_eq!(error.to_string(), "unexpected token `#` at page:2:3");
}

#[test]
fn a_rewritten_field_diagnostic_points_to_the_mapped_name_token() {
    for (authored, replacement, expected_span, column) in [
        ("pré\n{{x}}", "'s'.missing", (8, 8), 4),
        (
            "pré\n{{FIELD_WITH_PADDING_HERE}}",
            "('s'.missing)",
            (12, 19),
            8,
        ),
    ] {
        for use_loader_cache in [false, true] {
            let source = Source::new("view.blade.html", authored);
            let builder = Environment::builder(CachingLoader::default())
                .echo_source(ECHO, move |_| Ok(Some(replacement.to_owned())));
            let builder = if use_loader_cache {
                builder.prepare_source_with_registration(
                    Registration::new("example.identity", "1"),
                    str::to_owned,
                )
            } else {
                builder
            };
            let env = builder.build();
            for _ in 0..2 {
                let mut sources = SourceMap::new();
                let parsed = env.parse_source(&source, &mut sources).unwrap();
                assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
                let registry = Default::default();
                let report =
                    Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
                let diagnostic = report
                    .diagnostics
                    .iter()
                    .find(|diagnostic| diagnostic.code == "unknown-field")
                    .unwrap();
                assert_eq!(
                    diagnostic.span,
                    Span::new(FileId(0), expected_span.0, expected_span.1)
                );
                let location = sources.location(diagnostic.span).unwrap();
                assert_eq!(
                    (location.name, location.line, location.column),
                    ("view.blade.html", 2, column)
                );
            }
        }
    }
}

#[test]
fn the_checker_only_offers_fixes_for_exact_authored_text() {
    let source = Source::new("view.blade.html", "pré\n{{x}}\n@if(1)@endif");
    for use_loader_cache in [false, true] {
        let builder = Environment::builder(CachingLoader::default())
            .echo_source(ECHO, |_| Ok(Some("if 1 { 'a' } else { 'b' }".to_owned())));
        let builder = if use_loader_cache {
            builder.prepare_source_with_registration(
                Registration::new("example.identity", "1"),
                str::to_owned,
            )
        } else {
            builder
        };
        let env = builder.build();
        for _ in 0..2 {
            let mut sources = SourceMap::new();
            let parsed = env.parse_source(&source, &mut sources).unwrap();
            assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
            let registry = Default::default();
            let report =
                Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
            let conditions = report
                .diagnostics
                .iter()
                .filter(|d| d.code == "condition-type");
            let mut conditions = conditions.collect::<Vec<_>>();
            conditions.sort_by_key(|d| d.span.start);
            let [rewritten, authored] = conditions.as_slice() else {
                panic!("expected two condition diagnostics, got {conditions:?}");
            };
            assert_eq!(rewritten.span, Span::new(FileId(0), 8, 8));
            assert!(rewritten.fix.is_none());
            let json = report.to_json(&sources);
            let rewritten_json = json["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["code"] == "condition-type" && d["location"]["start"] == 8)
                .unwrap();
            assert!(rewritten_json["fix"].is_null());
            let fix = authored.fix.as_ref().unwrap();
            assert_eq!(fix.span.slice(&source.text), Some("1"));
            assert_eq!(fix.replacement, "1 != 0");
        }
    }
}

#[test]
fn the_checker_suppresses_fixes_in_generated_directive_text() {
    let source = Source::new("view.blade.html", "@testCondition");
    let env = Environment::builder(MemoryLoader::new())
        .directive("testCondition", "@if(1)@endif")
        .unwrap()
        .build();
    let mut sources = SourceMap::new();
    let parsed = env.parse_source(&source, &mut sources).unwrap();
    let registry = Default::default();
    let report = Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
    let diagnostic = report
        .diagnostics
        .iter()
        .find(|d| d.code == "condition-type")
        .unwrap();
    assert!(diagnostic.fix.is_none());
}

#[test]
fn a_transform_may_not_exceed_the_template_expansion_limit() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |_| Ok(Some("x".repeat(8 * 1024 * 1024 + 1))))
        .build();
    let error = env.render_str("{{ A }}", Default::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(LimitKind::SourceSize));
    assert!(!error.limit_kind().unwrap().is_budget());
    assert_eq!(
        error.to_string(),
        "echo source transform exceeds 8 MiB at <inline>:1:3"
    );
}

#[test]
fn a_compilation_shares_the_rewrite_limit_across_echoes_and_attributes() {
    // Whitespace makes the replacement large without building a large expression tree.
    let replacement = format!("1{}", " ".repeat(32 * 1024 - 1));
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, move |_| Ok(Some(replacement.clone())))
        .build();
    let at_limit = "{{ A }}".repeat(256);
    assert_eq!(
        env.render_str(&at_limit, Default::default()).unwrap(),
        "1".repeat(256)
    );
    let template = format!("{at_limit}<x-card title=\"{{{{ A }}}}\" />");
    let error = env.render_str(&template, Default::default()).unwrap_err();
    assert_eq!(error.limit_kind(), Some(LimitKind::SourceSize));
    assert_eq!(
        error.span.unwrap().start as usize,
        template.rfind(" A ").unwrap()
    );
}

#[test]
fn even_intermediate_replacements_count_toward_the_rewrite_limit() {
    let env = Environment::builder(MemoryLoader::new())
        .echo_source(ECHO, |_| Ok(Some(" ".repeat(8 * 1024 * 1024))))
        .echo_source(Registration::new("example.second", "1"), |_| {
            Ok(Some("1".to_owned()))
        })
        .build();
    let error = env.render_str("{{ A }}", Default::default()).unwrap_err();
    assert_eq!(error.limit_kind(), Some(LimitKind::SourceSize));
    assert_eq!(error.span.unwrap().slice("{{ A }}"), Some(" A "));
}

#[test]
fn echo_transforms_compose_with_directive_expansion_and_protected_markers() {
    let env = Environment::builder(MemoryLoader::new())
        .directive("salute", "{{ GREETING }}")
        .unwrap()
        .precompiler_with_registration(Registration::new("example.prepare", "1"), |source| {
            source.replace("NAME", "GREETING")
        })
        .echo_source(ECHO, greeting)
        .build();
    let template = "@verbatim{{ NAME }}@endverbatim|{{ NAME }}|@salute";
    assert_eq!(
        env.render_str(template, Default::default()).unwrap(),
        "{{ NAME }}|HELLO|HELLO"
    );
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("page", template), &mut sources)
        .unwrap();
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let registry = Default::default();
    let report = Checker::new(&registry, &sources, &()).check(&parsed.template, &Scope::new());
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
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
fn bound_selections_and_descriptors_require_the_same_echo_registration() {
    let identity = RegionIdentity::new();
    let saved = Arc::new(std::sync::Mutex::new(None::<RegionSelection>));
    let build = |registration| {
        let saved = Arc::clone(&saved);
        let builder =
            Environment::builder(MemoryLoader::new().view("page", "@part(){{ GREETING }}@endpart"))
                .region_identity(identity)
                .region_view("page")
                .region_fn(
                    "part",
                    "endpart",
                    Registration::new("example.part", "1"),
                    move |region| {
                        if let Some(selection) = region.bound_selection() {
                            *saved.lock().unwrap() = Some(selection.clone());
                        }
                        let body = region.render_body_plain(Default::default())?;
                        region.out().write_body(body)
                    },
                )
                .unwrap();
        match registration {
            Some(registration) => builder.echo_source(registration, greeting).build(),
            None => builder.build(),
        }
    };
    let env = build(Some(ECHO));
    assert_eq!(env.render("page", Default::default()).unwrap(), "HELLO");
    let selection = saved.lock().unwrap().take().unwrap();
    let descriptor =
        SelectionDescriptor::from_trusted_bytes(&selection.descriptor().unwrap().to_bytes())
            .unwrap();
    let entry = || RegionEntry::charge(RenderBudget::new(Default::default())).unwrap();

    let same = build(Some(ECHO));
    entry().check_selection(&same, &selection).unwrap();
    let rebound = entry().remint(&same, &descriptor).unwrap();
    assert_eq!(
        same.render_region(
            &rebound,
            &RegionState::default(),
            &RequestContext::default()
        )
        .unwrap(),
        "HELLO"
    );

    for changed in [
        None,
        Some(Registration::new("example.echo", "2")),
        Some(Registration::new("example.other", "1")),
    ] {
        let other = build(changed);
        for error in [
            entry().check_selection(&other, &selection).unwrap_err(),
            entry().remint(&other, &descriptor).unwrap_err(),
        ] {
            assert_eq!(error.kind, ErrorKind::Load);
            assert_eq!(error.message, "missing or stale region selection");
        }
    }
}

#[test]
fn cold_remint_and_preflight_charge_intermediate_echo_replacements() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    for expand in [false, true] {
        let identity = RegionIdentity::new();
        let saved = Arc::new(std::sync::Mutex::new(None::<RegionSelection>));
        let next_transform_calls = Arc::new(AtomicUsize::new(0));
        let build = || {
            let saved = Arc::clone(&saved);
            let next_transform_calls = Arc::clone(&next_transform_calls);
            let source = if expand {
                "@part()@greet\n@endpart"
            } else {
                "@part(){{ GREETING }}@endpart"
            };
            let builder = Environment::builder(MemoryLoader::new().view("page", source))
                .region_identity(identity)
                .region_view("page")
                .region_fn(
                    "part",
                    "endpart",
                    Registration::new("example.part", "1"),
                    move |region| {
                        if let Some(selection) = region.bound_selection() {
                            *saved.lock().unwrap() = Some(selection.clone());
                        }
                        let body = region.render_body_plain(Default::default())?;
                        region.out().write_body(body)
                    },
                )
                .unwrap()
                .echo_source(ECHO, |_| Ok(Some(" ".repeat(4096))))
                .echo_source(Registration::new("example.second", "1"), move |_| {
                    next_transform_calls.fetch_add(1, Ordering::Relaxed);
                    Ok(Some("'HELLO'".into()))
                });
            let builder = if expand {
                builder.directive("greet", "{{ GREETING }}").unwrap()
            } else {
                builder
            };
            builder.build()
        };

        assert_eq!(build().render("page", Default::default()).unwrap(), "HELLO");
        assert_eq!(next_transform_calls.load(Ordering::Relaxed), 1);
        let selection = saved.lock().unwrap().take().unwrap();
        let descriptor = selection.descriptor().unwrap();
        let cold = build();
        let entry = |work| {
            RegionEntry::charge(RenderBudget::new(Default::default()).with_work_limit(work))
                .unwrap()
        };
        for error in [
            entry(1024).remint(&cold, &descriptor).unwrap_err(),
            entry(1024).check_selection(&cold, &selection).unwrap_err(),
        ] {
            assert_eq!(error.limit_kind(), Some(LimitKind::Work));
            assert_eq!(error.span.unwrap().end - error.span.unwrap().start, 10);
        }
        assert_eq!(next_transform_calls.load(Ordering::Relaxed), 1);
        entry(8192).remint(&cold, &descriptor).unwrap();
        entry(8192).check_selection(&cold, &selection).unwrap();
        assert_eq!(next_transform_calls.load(Ordering::Relaxed), 3);
    }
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
    let error = env
        .render_str("{{ GREETING }}", Default::default())
        .unwrap_err();
    assert!(error.message.contains("no_such_helper"), "{error:?}");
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
