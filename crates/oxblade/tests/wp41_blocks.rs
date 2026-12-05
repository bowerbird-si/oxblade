#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::RefCell,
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
    loader::{Loader, MemoryLoader, Source},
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
        .block_directive_fn("script", "endscript", |args, body, out, _| {
            assert!(args.values().is_empty());
            out.raw("<script>")?;
            out.raw(body.as_str())?;
            out.raw("</script>")
        })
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
            .block_directive_fn("discard", "enddiscard", |_, _, _, _| Ok(()))
            .block_directive_fn("twice", "endtwice", |_, body, out, _| {
                out.raw(body.as_str())?;
                out.raw(body.as_str())
            })
            .block_directive_fn("copy", "endcopy", |_, body, out, _| {
                let copy = oxblade::Html::new(body.as_str());
                out.raw(copy.as_str())
            })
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
        .build();
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "<b>1</b><b>2</b>!"
    );
}

#[test]
fn reports_missing_mismatched_and_argument_bearing_closers() {
    let env = Environment::builder(MemoryLoader::new())
        .block_directive_fn("persist", "endpersist", |_, _, _, _| Ok(()))
        .block_directive_fn("script", "endscript", |_, _, _, _| Ok(()))
        .build();
    for (source, message, at) in [
        ("@persist<body/>", "expected @endpersist", ""),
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
        let error = env.render_str(source, Default::default()).unwrap_err();
        assert!(matches!(error.kind, ErrorKind::Parse | ErrorKind::Compile));
        assert!(error.message.contains(message), "{error}");
        assert_eq!(error.span.unwrap().slice(source), Some(at));
    }
}

#[test]
fn block_replacement_updates_signatures_and_releases_old_closing_names() {
    let signature = Signature::new(vec![TypeDesc::String], TypeDesc::Null);
    let builder = Environment::builder(MemoryLoader::new())
        .directive("persist", "<old/>")
        .block_directive_fn("persist", "old_end", |_, _, _, _| Ok(()))
        .block_directive_fn_with_signature(
            "persist",
            "endpersist",
            |_, body, out, _| out.raw(body.as_str()),
            signature.clone(),
        )
        .block_directive_fn("other", "old_end", |_, _, _, _| Ok(()))
        .directive_fn("other", |_, _, _| Ok(()));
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

#[derive(Clone, Default)]
struct SourceCache(Rc<RefCell<Option<Arc<Program>>>>);

impl Loader for SourceCache {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(Source::new(name, "@persist<p/>@endpersist"))
    }

    fn compile(
        &self,
        _: &Source,
        _: FileId,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        if let Some(program) = self.0.borrow().as_ref() {
            return Ok(Arc::clone(program));
        }
        let program = Arc::new(compile()?);
        self.0.replace(Some(Arc::clone(&program)));
        Ok(program)
    }
}

#[test]
fn isolates_block_syntax_from_a_shared_loader_program_cache() {
    let loader = SourceCache::default();
    let plain = Environment::builder(loader.clone()).build();
    let blocks = Environment::builder(loader.clone())
        .block_directive_fn("persist", "endpersist", |_, body, out, _| {
            out.raw(body.as_str())
        })
        .build();
    assert_eq!(
        plain.render("page", Default::default()).unwrap(),
        "@persist<p/>@endpersist"
    );
    assert_eq!(blocks.render("page", Default::default()).unwrap(), "<p/>");
    assert!(blocks.compile_views(["page"]).is_empty());
    let different = Environment::builder(loader)
        .block_directive_fn("persist", "end_other", |_, _, _, _| Ok(()))
        .build();
    assert!(different.render("page", Default::default()).is_err());
    assert_eq!(different.compile_views(["page"]).len(), 1);
}
