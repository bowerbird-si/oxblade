#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
    value::{Object, Value, ValueMap},
};
use serde::Serialize;
use serde_json::{Value as Json, json};
use std::cell::Cell;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("depth")]
struct Model {
    value: Json,
}

fn json_at_depth(depth: usize, maps: bool) -> Json {
    (0..depth).fold(json!(true), |child, _| {
        if maps {
            Json::Object(serde_json::Map::from_iter([("child".into(), child)]))
        } else {
            Json::Array(vec![child])
        }
    })
}

fn value_at_depth(depth: usize, maps: bool) -> Value<'static> {
    (0..depth).fold(Value::Bool(true), |child, _| {
        if maps {
            Value::Map(ValueMap::from([("child".into(), child)]))
        } else {
            Value::List(vec![child])
        }
    })
}

#[test]
fn public_owned_props_and_view_data_reject_excessive_depth_before_early_returns() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let env = Environment::builder(
                MemoryLoader::new()
                    .view("components.depth", "ok")
                    .view("child", "ok"),
            )
            .build();
            for maps in [false, true] {
                for key in ["value", "invalid name"] {
                    let props = ValueMap::from([(key.into(), value_at_depth(100_000, maps))]);
                    assert_eq!(
                        env.render_component("depth", props).unwrap_err().kind,
                        ErrorKind::Limit
                    );
                }
                let data = || ValueMap::from([("value".into(), value_at_depth(100_000, maps))]);
                assert_eq!(env.first(&[], data()).unwrap_err().kind, ErrorKind::Limit);
                assert_eq!(
                    env.render_when(false, "depth", data()).unwrap_err().kind,
                    ErrorKind::Limit
                );
                let mut parent = data();
                env.nest(&mut parent, "value", "child", ValueMap::new())
                    .unwrap();
                assert!(matches!(&parent["value"], Value::Html(text) if text == "ok"));
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn owned_depth_validation_leaves_shared_objects_opaque() {
    #[derive(Debug)]
    struct Shared<'a> {
        inner: Value<'a>,
        reads: &'a Cell<usize>,
    }

    impl<'a> Object<'a> for Shared<'a> {
        fn type_name(&self) -> &'static str {
            "shared test value"
        }

        fn underlying(&self) -> Option<&Value<'a>> {
            self.reads.set(self.reads.get() + 1);
            Some(&self.inner)
        }
    }

    let json = json_at_depth(12, true);
    let reads = Cell::new(0);
    let shared = (0..12).fold(Value::Null, |child, _| {
        Value::object(Shared {
            inner: Value::List(vec![child.clone(), child]),
            reads: &reads,
        })
    });
    let data = ValueMap::from([
        (
            "list".into(),
            Value::List(vec![shared.clone(), Value::Json(&json)]),
        ),
        (
            "map".into(),
            Value::Map(ValueMap::from([("child".into(), shared)])),
        ),
        ("borrowed".into(), Value::Json(&json)),
    ]);

    let env = Environment::builder(MemoryLoader::new()).build();
    assert_eq!(env.render_when(false, "unused", data).unwrap(), "");
    assert_eq!(reads.get(), 0);
}

#[test]
fn typed_model_depth_is_checked_before_rendering() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let env =
                Environment::builder(MemoryLoader::new().view("depth", "@json(value)")).build();
            for maps in [false, true] {
                let model = Model {
                    value: json_at_depth(100_000, maps),
                };
                let shaped = env.shape_data(&model);
                let rendered = env.render_model(&model);
                discard_test_json(model.value);
                assert_eq!(shaped.unwrap_err().kind, ErrorKind::Limit);
                assert_eq!(rendered.unwrap_err().kind, ErrorKind::Limit);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

fn discard_test_json(mut value: Json) {
    loop {
        value = match value {
            Json::Array(mut values) => values.pop().unwrap(),
            Json::Object(mut fields) => fields.remove("child").unwrap(),
            _ => break,
        };
    }
}

#[test]
fn hundred_container_props_and_model_fields_render_unchanged() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let env = Environment::builder(
                MemoryLoader::new()
                    .view("depth", "@json(value)")
                    .view("components.depth", "@props(value)@json(value)"),
            )
            .options(Options {
                limits: Limits {
                    depth: 128,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
            for maps in [false, true] {
                let value = json_at_depth(100, maps);
                let expected = value.to_string();
                let model = Model { value };
                assert_eq!(env.render_model(&model).unwrap(), expected);
                let props = ValueMap::from([("value".into(), value_at_depth(100, maps))]);
                assert_eq!(env.render_component("depth", props).unwrap(), expected);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
