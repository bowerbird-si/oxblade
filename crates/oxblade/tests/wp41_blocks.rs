#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};

use oxblade::{
    check::Signature,
    compile::Program,
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    error::{ErrorKind, Result},
    loader::{CompileConfig, Loader, MemoryLoader, Source},
    shape::TypeDesc,
    span::{FileId, SourceMap},
    value::Value,
};

#[test]
fn renders_nested_blocks_with_evaluated_args_and_trusted_bodies() {
    let calls = Arc::new(AtomicI64::new(0));
    let count = Arc::clone(&calls);
    let env = Environment::builder(MemoryLoader::new())
        .helper(
            "next",
            Arc::new(move |_| Ok(Value::Int(count.fetch_add(1, Ordering::SeqCst)))),
        )
        .block_directive_fn("persist", "endpersist", |args, body, out, cx| {
            out.raw("<div data-persist=\"")?;
            out.escaped(args.string(0)?)?;
            out.raw("\">")?;
            if let Some(value) = args.values().get(1) {
                out.escaped(&value.display()?)?;
            }
            out.escaped(&cx.call("next", vec![])?.display()?)?;
            out.raw(body.as_str())?;
            out.raw("</div>")
        })
        .unwrap()
        .block_directive_fn("script", "endscript", |args, body, out, _| {
            assert!(args.values().is_empty());
            out.raw("<script>")?;
            out.raw(body.as_str())?;
            out.raw("</script>")
        })
        .unwrap()
        .build();
    let source = concat!(
        "@if(enabled)\n@foreach(name in names)\n",
        "@persist(name + '!', next())\n<b>{{ next() }}:{{ name }}</b>",
        "@persist('nested')@script()hello @endscript\n@endpersist\n",
        "@endpersist\n@endforeach\n@endif\n"
    );
    let data = [
        ("enabled".to_owned(), Value::Bool(true)),
        ("names".to_owned(), Value::List(vec![Value::string("<x>")])),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        env.render_str(source, data).unwrap(),
        "<div data-persist=\"&lt;x&gt;!\">03<b>1:&lt;x&gt;</b><div data-persist=\"nested\">2<script>hello </script></div></div>"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn charges_captured_bytes_once_and_charges_new_or_repeated_output() {
    let render = |limit, template| {
        let limits = Limits {
            output: limit,
            ..Limits::default()
        };
        let request = RequestContext {
            budget: Some(RenderBudget::new(limits)),
            ..RequestContext::default()
        };
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .options(Options {
                limits,
                ..Options::default()
            })
            .block_directive_fn("forward", "endforward", |_, body, out, _| {
                out.raw("[")?;
                out.raw(body.as_str())?;
                out.raw("]")
            })
            .unwrap()
            .block_directive_fn("discard", "enddiscard", |_, _, _, _| Ok(()))
            .unwrap()
            .block_directive_fn("twice", "endtwice", |_, body, out, _| {
                out.raw(body.as_str())?;
                out.raw(body.as_str())
            })
            .unwrap()
            .block_directive_fn("copy", "endcopy", |_, body, out, _| {
                let copy = oxblade::Html::new(body.as_str());
                out.raw(copy.as_str())
            })
            .unwrap()
            .build();
        env.render_layers("page", [Default::default()], &request, None)
    };
    for (limit, template, expected) in [
        (
            8,
            "@forward()@forward<p/>@endforward\n@endforward",
            "[[<p/>]]",
        ),
        (4, "@discard<p/>@enddiscard", ""),
        (8, "@twice<p/>@endtwice", "<p/><p/>"),
        (8, "@copy<p/>@endcopy", "<p/>"),
    ] {
        assert_eq!(render(limit, template).unwrap(), expected);
        let error = render(limit - 1, template).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.span.is_some());
    }
}

#[test]
fn forwards_partial_capture_before_continuing_the_enclosing_loop() {
    let source = concat!(
        "@foreach(n in [1, 2])",
        "@forward()<b>{{ n }}</b>@continue\n@endforward\n",
        "unreachable @endforeach!"
    );
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn("forward", "endforward", |_, body, out, _| {
            out.raw(body.as_str())
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "<b>1</b><b>2</b>!"
    );
}

#[test]
fn reports_missing_mismatched_and_argument_bearing_closers() {
    let eager = Environment::builder(MemoryLoader::new())
        .block_directive_fn("persist", "endpersist", |_, _, _, _| Ok(()))
        .unwrap()
        .block_directive_fn("script", "endscript", |_, _, _, _| Ok(()))
        .unwrap()
        .build();
    let lazy = Environment::builder(MemoryLoader::new())
        .block_directive_fn_lazy("persist", "endpersist", |_, _, _, _| Ok(()))
        .unwrap()
        .block_directive_fn_lazy("script", "endscript", |_, _, _, _| Ok(()))
        .unwrap()
        .build();
    for (source, message, at) in [
        ("@persist<body/>", "expected @endpersist", ""),
        (
            "@endpersist",
            "unexpected directive @endpersist",
            "@endpersist",
        ),
        (
            "@persist<body/>@endscript",
            "unexpected directive @endscript",
            "@endscript",
        ),
        (
            "@if(true)@persist<body/>@endif",
            "expected @endpersist",
            "@endif",
        ),
        (
            "@persist @script<body/>@endpersist",
            "expected @endscript",
            "@endpersist",
        ),
        (
            "@persist<body/>@endpersist(1)",
            "block closing directive does not accept arguments",
            "1",
        ),
    ] {
        for env in [&eager, &lazy] {
            let error = env.render_str(source, Default::default()).unwrap_err();
            assert!(matches!(error.kind, ErrorKind::Parse | ErrorKind::Compile));
            assert!(error.message.contains(message), "{error}");
            assert_eq!(error.span.unwrap().slice(source), Some(at));
        }
    }
}

#[test]
fn block_replacement_updates_signatures_and_releases_old_closing_names() {
    let signature = Signature::new(vec![TypeDesc::String], TypeDesc::Null);
    let builder = Environment::builder(MemoryLoader::new())
        .directive("persist", "<old/>")
        .unwrap()
        .block_directive_fn("persist", "old_end", |_, _, _, _| Ok(()))
        .unwrap()
        .block_directive_fn_with_signature(
            "persist",
            "endpersist",
            |_, body, out, _| out.raw(body.as_str()),
            signature.clone(),
        )
        .unwrap()
        .block_directive_fn("other", "old_end", |_, _, _, _| Ok(()))
        .unwrap()
        .directive_fn("other", |_, _, _| Ok(()))
        .unwrap();
    let env = builder.build();
    assert_eq!(
        env.function_directive_signature("persist")
            .map(|s| &s.parameters),
        Some(&signature.parameters)
    );
    assert!(env.function_directive_signature("other").is_none());
    assert_eq!(
        env.render_str("@persist('x')@old_end @endpersist", Default::default())
            .unwrap(),
        "@old_end "
    );
    let parsed = env
        .parse_source(
            &Source::new("page", "@persist('x')@endpersist"),
            &mut SourceMap::new(),
        )
        .unwrap();
    assert!(parsed.errors.is_empty());
    assert_eq!(parsed.template.nodes.len(), 1);
}

#[test]
fn rejects_inline_and_closer_collisions_in_both_registration_orders() {
    let builder = || Environment::builder(MemoryLoader::new());
    let signature = || Signature::new(vec![], TypeDesc::Null);
    let inline_first = builder().directive("endcapture", "inline").unwrap();
    let error = inline_first
        .block_directive_fn("capture", "endcapture", |_, _, _, _| Ok(()))
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Compile);
    assert!(
        error
            .message
            .contains("closing name `@endcapture` is already a directive")
    );

    let block_first = || {
        builder()
            .block_directive_fn_with_signature(
                "capture",
                "endcapture",
                |_, _, _, _| Ok(()),
                signature(),
            )
            .unwrap()
    };
    for result in [
        block_first().directive("endcapture", "inline"),
        block_first().directive_fn("endcapture", |_, _, _| Ok(())),
        block_first().directive_fn_with_signature("endcapture", |_, _, _| Ok(()), signature()),
        block_first().directive_helper("endcapture", false),
        block_first().alias_include("partial", "endcapture"),
    ] {
        let error = result.err().unwrap();
        assert_eq!(error.kind, ErrorKind::Compile);
        assert!(
            error
                .message
                .contains("`@endcapture`: this name closes a block directive")
        );
    }
}

#[derive(Clone)]
struct SourceCache(
    Rc<RefCell<HashMap<CompileConfig, Arc<Program>>>>,
    &'static str,
);

impl Default for SourceCache {
    fn default() -> Self {
        Self(Default::default(), "@persist<p/>@endpersist @end_other")
    }
}

impl Loader for SourceCache {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(Source::new(name, self.1))
    }

    fn compile_with_config(
        &self,
        source: &Source,
        file: FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        // This loader supplies exactly one source and span ID, so only config varies.
        assert_eq!(source.name, "page");
        assert_eq!(file, FileId::default());
        let mut programs = self.0.borrow_mut();
        let entry = match programs.entry(config.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(Arc::new(compile()?)),
        };
        Ok(Arc::clone(entry))
    }
}

#[test]
fn shared_loader_caches_by_block_names_and_closers_across_environments() {
    let loader = SourceCache::default();
    let plain = Environment::builder(loader.clone()).build();
    assert_eq!(
        plain.render("page", Default::default()).unwrap(),
        "@persist<p/>@endpersist @end_other"
    );
    assert!(loader.0.borrow().contains_key(&CompileConfig::default()));

    let blocks = |name, end| {
        Environment::builder(loader.clone())
            .block_directive_fn(name, end, |_, body, out, _| out.raw(body.as_str()))
            .unwrap()
            .build()
    };
    for _ in 0..2 {
        assert_eq!(
            blocks("persist", "endpersist")
                .render("page", Default::default())
                .unwrap(),
            "<p/> @end_other"
        );
        assert_eq!(loader.0.borrow().len(), 2);
    }
    assert_eq!(
        blocks("persist", "end_other")
            .render("page", Default::default())
            .unwrap(),
        "<p/>@endpersist "
    );
    assert_eq!(loader.0.borrow().len(), 3);
    assert!(
        blocks("other", "endpersist")
            .render("page", Default::default())
            .is_err()
    );
    assert_eq!(loader.0.borrow().len(), 3);
}

#[test]
fn replacing_a_block_with_an_inline_opener_leaves_only_the_inline_settings() {
    let loader = SourceCache::default();
    let env = Environment::builder(loader.clone())
        .block_directive_fn("persist", "endpersist", |_, _, _, _| Ok(()))
        .unwrap()
        .directive_fn("persist", |_, out, _| out.raw("<inline>"))
        .unwrap()
        .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "<inline><p/>@endpersist @end_other"
    );
    assert!(!loader.0.borrow().contains_key(&CompileConfig::default()));
    let inline_only = Environment::builder(loader.clone())
        .directive_fn("persist", |_, out, _| out.raw("<inline>"))
        .unwrap()
        .build();
    assert_eq!(
        inline_only.render("page", Default::default()).unwrap(),
        "<inline><p/>@endpersist @end_other"
    );
    assert_eq!(loader.0.borrow().len(), 1);
}

#[test]
fn shared_loader_caches_inline_names_and_newline_policy() {
    fn render(loader: SourceCache, registration: Option<bool>) -> String {
        let builder = Environment::builder(loader);
        let builder = match registration {
            None => builder,
            Some(true) => builder
                .directive_fn("stamp", |_, out, _| out.raw("OK"))
                .unwrap(),
            Some(false) => builder
                .helper(
                    "stamp",
                    std::sync::Arc::new(|_| Ok(oxblade::value::Value::string("OK"))),
                )
                .directive_helper("stamp", false)
                .unwrap(),
        };
        builder.build().render("page", Default::default()).unwrap()
    }

    let fresh = || SourceCache(Default::default(), "@stamp\ntail");
    let warm = fresh();
    assert_eq!(render(warm.clone(), None), "@stamp\ntail");
    assert!(warm.0.borrow().contains_key(&CompileConfig::default()));
    for (registration, expected) in [(Some(true), "OKtail"), (Some(false), "OK\ntail")] {
        assert_eq!(render(fresh(), registration), expected);
        assert_eq!(render(warm.clone(), registration), expected);
    }
    assert_eq!(warm.0.borrow().len(), 3);
}

#[test]
fn shared_loader_caches_conditions_and_their_derived_names() {
    let source = "@unlessflag no @elseflag yes @endflag";
    let warm = SourceCache(Default::default(), source);
    let plain = Environment::builder(warm.clone()).build();
    assert_eq!(plain.render("page", Default::default()).unwrap(), source);
    let condition = |loader| {
        Environment::builder(loader)
            .condition("flag", || true)
            .unwrap()
            .build()
    };
    for loader in [SourceCache(Default::default(), source), warm.clone()] {
        assert_eq!(
            condition(loader)
                .render("page", Default::default())
                .unwrap(),
            "yes "
        );
    }
    assert_eq!(warm.0.borrow().len(), 2);
}

#[test]
fn rejects_condition_and_closer_collisions_in_both_registration_orders() {
    let builder = || Environment::builder(MemoryLoader::new());
    for name in ["flag", "endflag", "elseflag", "unlessflag"] {
        let block = || {
            builder()
                .block_directive_fn("wrap", name, |_, _, _, _| Ok(()))
                .unwrap()
        };
        for result in [
            block().condition("flag", || true),
            block().condition_helper("flag"),
        ] {
            let error = result.err().unwrap();
            assert_eq!(error.kind, ErrorKind::Compile);
            assert_eq!(
                error.message,
                format!("cannot register condition `@flag`: `@{name}` closes a block directive")
            );
        }
        for condition in [
            builder().condition("flag", || true).unwrap(),
            builder().condition_helper("flag").unwrap(),
        ] {
            let error = condition
                .block_directive_fn("wrap", name, |_, _, _, _| Ok(()))
                .err()
                .unwrap();
            assert_eq!(error.kind, ErrorKind::Compile);
            assert!(
                error
                    .message
                    .contains(&format!("closing name `@{name}` is already a directive"))
            );
        }
    }

    let env = builder()
        .block_directive_fn("wrap", "endflag", |_, body, out, _| out.raw(body.as_str()))
        .unwrap()
        .condition("other", || true)
        .unwrap()
        .build();
    assert_eq!(
        env.render_str("@wrap ok @endflag", Default::default())
            .unwrap(),
        "ok "
    );
}

#[test]
fn shared_loader_separates_lazy_blocks_from_plain_and_eager_environments() {
    let source = "@cache()<p/>@endcache";
    let loader = SourceCache(Default::default(), source);
    let plain = Environment::builder(loader.clone()).build();
    let eager = Environment::builder(loader.clone())
        .block_directive_fn("cache", "endcache", |_, body, out, _| {
            out.raw(body.as_str())
        })
        .unwrap()
        .build();
    assert_eq!(plain.render("page", Default::default()).unwrap(), source);
    assert_eq!(eager.render("page", Default::default()).unwrap(), "<p/>");
    for hit in ["hit", "different callback"] {
        let lazy = Environment::builder(loader.clone())
            .block_directive_fn_lazy("cache", "endcache", move |_, _, out, _| out.raw(hit))
            .unwrap()
            .build();
        assert_eq!(lazy.render("page", Default::default()).unwrap(), hit);
        assert_eq!(loader.0.borrow().len(), 3);
    }

    let eager_replacement = Environment::builder(loader.clone())
        .block_directive_fn_lazy("cache", "endcache", |_, _, _, _| Ok(()))
        .unwrap()
        .block_directive_fn("cache", "endcache", |_, body, out, _| {
            out.raw(body.as_str())
        })
        .unwrap()
        .build();
    assert_eq!(
        eager_replacement
            .render("page", Default::default())
            .unwrap(),
        "<p/>"
    );

    let inline = |builder: oxblade::engine::EnvironmentBuilder<SourceCache>| {
        builder
            .directive_fn("cache", |_, out, _| out.raw("inline"))
            .unwrap()
            .build()
    };
    let inline_replacement = inline(
        Environment::builder(loader.clone())
            .block_directive_fn_lazy("cache", "endcache", |_, _, _, _| Ok(()))
            .unwrap(),
    );
    let inline_only = inline(Environment::builder(loader.clone()));
    for env in [inline_replacement, inline_only] {
        assert_eq!(
            env.render("page", Default::default()).unwrap(),
            "inline<p/>@endcache"
        );
        assert_eq!(loader.0.borrow().len(), 4);
    }
}

#[test]
fn lazy_block_closers_obey_the_same_collision_rules_in_both_orders() {
    let builder = || Environment::builder(MemoryLoader::new());
    // Each opener or inline registration can precede a lazy block or follow it.
    for register in [
        (|b: oxblade::engine::EnvironmentBuilder<MemoryLoader>| b.directive("stop_here", "inline"))
            as fn(_) -> _,
        |b| b.directive_fn("stop_here", |_, _, _| Ok(())),
        |b| b.alias_include("partial", "stop_here"),
        |b| b.block_directive_fn("stop_here", "end_other", |_, _, _, _| Ok(())),
        |b| b.block_directive_fn_lazy("stop_here", "end_other", |_, _, _, _| Ok(())),
    ] {
        for result in [
            register(builder()).unwrap().block_directive_fn_lazy(
                "lazy",
                "stop_here",
                |_, _, _, _| Ok(()),
            ),
            register(
                builder()
                    .block_directive_fn_lazy("lazy", "stop_here", |_, _, _, _| Ok(()))
                    .unwrap(),
            ),
        ] {
            let error = result.err().unwrap();
            assert_eq!(error.kind, ErrorKind::Compile);
            assert!(error.message.contains("stop_here"), "{error}");
        }
    }

    for name in ["flag", "endflag", "elseflag", "unlessflag"] {
        let block = || {
            builder()
                .block_directive_fn_lazy("lazy", name, |_, _, _, _| Ok(()))
                .unwrap()
        };
        for result in [
            block().condition("flag", || true),
            block().condition_helper("flag"),
            builder()
                .condition("flag", || true)
                .unwrap()
                .block_directive_fn_lazy("lazy", name, |_, _, _, _| Ok(())),
            builder()
                .condition_helper("flag")
                .unwrap()
                .block_directive_fn_lazy("lazy", name, |_, _, _, _| Ok(())),
        ] {
            let error = result.err().unwrap();
            assert_eq!(error.kind, ErrorKind::Compile);
            assert!(error.message.contains(&format!("@{name}")), "{error}");
        }
    }

    let error = builder()
        .block_directive_fn_lazy("lazy", "lazy", |_, _, _, _| Ok(()))
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Compile);
    assert!(error.message.contains("cannot close with its own name"));
}
