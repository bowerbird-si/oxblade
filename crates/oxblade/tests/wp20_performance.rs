//! Regression tests for cached compilation, borrowed frames and stack limits.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use oxblade::{
    compile::Program,
    engine::Environment,
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    span::FileId,
    value::{Value, ValueMap},
};

#[derive(Default)]
struct State {
    sources: Mutex<HashMap<String, Arc<str>>>,
    compilations: AtomicUsize,
}

#[derive(Clone, Default)]
struct Views(Arc<State>);

impl Views {
    fn new(views: &[(&str, &str)]) -> Self {
        let loader = Self::default();
        for &(name, text) in views {
            loader.set(name, text);
        }
        loader
    }

    fn set(&self, name: &str, text: &str) {
        self.0
            .sources
            .lock()
            .unwrap()
            .insert(name.into(), text.into());
    }
}

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .sources
            .lock()
            .unwrap()
            .get(name)
            .map(|text| Source::new(name, Arc::clone(text)))
            .ok_or_else(|| missing_view(name))
    }

    fn compile(
        &self,
        _source: &Source,
        _file: FileId,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        self.0.compilations.fetch_add(1, Ordering::Relaxed);
        compile().map(Arc::new)
    }
}

#[test]
fn caches_programs_and_reloads_same_length_edits_to_dependencies() {
    let views = Views::new(&[
        ("main", "@include('child')<x-leaf/>"),
        ("child", "a"),
        ("components.leaf", "b"),
    ]);
    let env = Environment::builder(views.clone()).build();
    assert_eq!(env.render("main", ValueMap::new()).unwrap(), "ab");
    assert_eq!(env.render("main", ValueMap::new()).unwrap(), "ab");
    assert_eq!(views.0.compilations.load(Ordering::Relaxed), 3);
    views.set("child", "c");
    views.set("components.leaf", "d");
    assert_eq!(env.render("main", ValueMap::new()).unwrap(), "cd");
    assert_eq!(views.0.compilations.load(Ordering::Relaxed), 5);
}

#[test]
fn cached_diagnostics_still_identify_the_source_when_view_order_changes() {
    let env = Environment::builder(Views::new(&[
        ("main", "@includeIf(prefix)@include('child')"),
        ("prefix", "prefix"),
        ("child", "child\n{{ value }}"),
    ]))
    .build();
    for prefix in ["none", "prefix", "none", "none"] {
        let error = env
            .render("main", [("prefix".into(), Value::string(prefix))].into())
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render);
        assert!(error.message.contains("at child:2:"), "{error}");
        assert_eq!(
            error
                .chain
                .iter()
                .map(|frame| frame.name.as_str())
                .collect::<Vec<_>>(),
            ["main", "child"]
        );
    }
}

#[test]
fn runtime_source_transforms_keep_running_across_renders() {
    let revision = Arc::new(AtomicUsize::new(0));
    let state = revision.clone();
    let env = Environment::builder(Views::new(&[("main", "revision")]))
        .prepare_source(move |source| format!("{source} {}", state.fetch_add(1, Ordering::Relaxed)))
        .build();
    assert_eq!(env.render("main", ValueMap::new()).unwrap(), "revision 0");
    assert_eq!(env.render("main", ValueMap::new()).unwrap(), "revision 1");
}

#[test]
fn child_writes_to_borrowed_frames_are_rolled_back_at_each_boundary() {
    let env = Environment::builder(Views::new(&[
        (
            "main",
            "@let(mut x = 1)@include('child')|{{ x }}|@includeIsolated('isolated')",
        ),
        ("child", "@code(x = 2;)@include('nested')/{{ x }}"),
        ("nested", "@code(x = 3;){{ x }}"),
        ("isolated", "{{ x ?? 'isolated' }}"),
    ]))
    .build();
    assert_eq!(
        env.render("main", ValueMap::new()).unwrap(),
        "3/2|1|isolated"
    );
}

#[test]
fn loop_counters_are_available_from_includes_and_nested_loops() {
    let env = Environment::builder(Views::new(&[
        ("main", "@foreach(i in [10, 20])@include('child')@endforeach"),
        ("child", "{{ loop.iteration }}:{{ loop.remaining }}:{{ loop.len() }}:@foreach(j in [1]){{ loop.depth }}:{{ loop.parent.index }}:@json(loop.first);@endforeach"),
    ])).build();
    assert_eq!(
        env.render("main", ValueMap::new()).unwrap(),
        "1:1:10:2:0:true;2:0:10:2:1:true;"
    );
}

#[derive(serde::Deserialize)]
struct Receiver {
    value: serde_json::Value,
}

#[oxblade::methods]
impl Receiver {
    pub fn has_data(&self) -> bool {
        !self.value.is_null()
    }
}

#[test]
fn native_method_input_has_a_depth_limit_on_a_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut value = serde_json::Value::Null;
            for _ in 0..3_000 {
                value = serde_json::Value::Array(vec![value]);
            }
            let receiver =
                serde_json::Value::Object([("value".into(), value)].into_iter().collect());
            let env = Environment::builder(Views::new(&[("main", "{{ receiver.has_data() }}")]))
                .methods([Receiver::OXBLADE_METHODS])
                .build();
            let data = [("receiver".into(), Value::Json(&receiver))].into();
            let result = env.render("main", data);
            // Keep serde_json's drop of the test fixture off the worker's small stack.
            (result, receiver)
        })
        .unwrap()
        .join()
        .map(|(result, _)| {
            assert_eq!(result.unwrap_err().kind, ErrorKind::Limit);
        })
        .unwrap();
}

#[test]
fn read_only_views_preserve_request_facts_layers_and_error_spans() {
    let source = " \n@if(active){{ title }}{{ user.name }}@else{{ missing }}@endif";
    let loader = Views::new(&[("main", source)]);
    let direct = Environment::builder(loader.clone()).build();
    let generic = Environment::builder(loader)
        .prepare_source(str::to_owned)
        .build();
    let user = serde_json::json!({"name": "& user"});
    let request = oxblade::engine::RequestContext {
        user: Some(Value::Json(&user)),
        ..Default::default()
    };
    let base: ValueMap<'_> = [("title".into(), Value::string("old"))].into();
    let data = |active| {
        [
            ("active".into(), Value::Bool(active)),
            ("title".into(), Value::string("<new>")),
        ]
        .into()
    };
    let render = |engine: &Environment<Views>, layers| {
        engine.render_layers("main", layers, &request, Some("absent"))
    };
    assert_eq!(
        render(&direct, [base.clone(), data(true)]).unwrap(),
        "&lt;new&gt;&amp; user",
    );
    let direct = render(&direct, [base.clone(), data(false)]).unwrap_err();
    let generic = render(&generic, [base, data(false)]).unwrap_err();
    assert_eq!(direct.span, generic.span);
    assert_eq!(direct.message, generic.message);
    assert_eq!(direct.chain[0].name, generic.chain[0].name);
}

#[test]
fn repeated_pure_includes_preserve_the_child_span_after_the_first_render() {
    let engine = Environment::builder(Views::new(&[
        ("main", "@foreach(row in rows)@include('child')@endforeach"),
        ("child", "   {{ row.name }}"),
    ]))
    .build();
    let rows = serde_json::json!([{"name":"first"}, {}]);
    let error = engine
        .render("main", [("rows".into(), Value::Json(&rows))].into())
        .unwrap_err();
    assert!(error.message.contains("at child:1:"), "{error}");
    assert_eq!(
        error
            .chain
            .iter()
            .map(|frame| frame.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "child"]
    );
}

#[test]
fn projected_components_preserve_props_and_cumulative_output_charges() {
    let views = Views::new(&[
        (
            "main",
            "@foreach(row in rows)<x-leaf :text=\"row.text\" :rank=\"row.rank\" />@endforeach",
        ),
        (
            "components.leaf",
            "@props(rank: i64, text: String)  {{ text }}:{{ rank }};",
        ),
    ]);
    let rows = serde_json::json!([{"text": "&", "rank": 3}, {"text": "<", "rank": 4}]);
    let data = || [("rows".into(), Value::Json(&rows))].into();
    let direct = Environment::builder(views.clone()).build();
    assert_eq!(direct.render("main", data()).unwrap(), "&amp;:3;&lt;:4;");

    let options = oxblade::engine::Options {
        limits: oxblade::engine::Limits {
            output: 26,
            ..Default::default()
        },
        ..Default::default()
    };
    let direct = Environment::builder(views.clone()).options(options).build();
    let generic = Environment::builder(views)
        .options(options)
        .prepare_source(str::to_owned)
        .build();
    let direct = direct.render("main", data()).unwrap_err();
    let generic = generic.render("main", data()).unwrap_err();
    assert_eq!(direct.kind, ErrorKind::Limit);
    assert_eq!(direct.span, generic.span);
    assert_eq!(direct.message, generic.message);
}

#[test]
fn read_only_layout_preserves_sections_for_a_general_parent_view() {
    let views = Views::new(&[
        (
            "main",
            "@extends('frame')@section('title'){{ title }}@endsection",
        ),
        ("frame", "<main>@include('heading')@yield('title')</main>"),
        ("heading", "{{ title }}:"),
    ]);
    let direct = Environment::builder(views.clone()).build();
    let generic = Environment::builder(views)
        .prepare_source(str::to_owned)
        .build();
    let data = || [("title".into(), Value::string("<Title>"))].into();
    let expected = generic.render("main", data()).unwrap();
    assert_eq!(direct.render("main", data()).unwrap(), expected);
}

#[test]
fn rust_owned_collections_hit_a_depth_limit_on_a_two_mib_stack() {
    fn deep_data(levels: usize) -> ValueMap<'static> {
        let mut data = Value::Int(1);
        for depth in 0..levels {
            data = if depth % 2 == 0 {
                Value::List(vec![data])
            } else {
                Value::Map([("next".into(), data)].into())
            };
        }
        [("data".into(), data)].into()
    }

    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for source in [
                "{{ data.flatten() }}",
                "{{ data.to_json() }}",
                "{{ data == data }}",
                "{{ data.contains(data) }}",
                "{{ data }}",
            ] {
                let env = Environment::builder(Views::new(&[("main", source)])).build();
                for error in [
                    env.render("main", deep_data(100_000)).unwrap_err(),
                    env.render_str(source, deep_data(100_000)).unwrap_err(),
                ] {
                    assert_eq!(error.kind, ErrorKind::Limit, "{source}: {error}");
                    let span = error.span.unwrap();
                    assert_eq!(span.slice(source), Some("data"), "{source}: {error}");
                }
            }

            let env = Environment::builder(Views::new(&[("json", "@json(data)")])).build();
            let expected = ["{\"next\":[", "1", "]}"];
            let expected = format!(
                "{}{}{}",
                expected[0].repeat(50),
                expected[1],
                expected[2].repeat(50)
            );
            assert_eq!(env.render("json", deep_data(100)).unwrap(), expected);
        })
        .unwrap()
        .join()
        .unwrap();
}
