//! Regression tests for cached compilation, borrowed frames and stack limits.

#![cfg(feature = "dev-wp09")]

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
