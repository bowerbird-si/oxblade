#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    check::{Checker, Scope},
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::{TypeDesc, TypeRegistry},
    span::SourceMap,
    value::{Value, ValueMap},
};

#[test]
fn list_or_map_receivers_keep_their_keys_through_a_callback_chain() {
    let source = "{{ payload.map(|value| value.upper()).filter(|value| value != '').keys().join(',') }}:{{ payload.first() }}";
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("probe", source), &mut sources)
        .unwrap();
    assert!(parsed.errors.is_empty());
    let scope = Scope::from([(
        "payload".into(),
        TypeDesc::Union(vec![
            TypeDesc::List {
                element: Box::new(TypeDesc::String),
                length: None,
            },
            TypeDesc::Map {
                key: Box::new(TypeDesc::String),
                value: Box::new(TypeDesc::String),
            },
        ]),
    )]);
    Checker::new(&TypeRegistry::default(), &sources, &())
        .check(&parsed.template, &scope)
        .assert_clean(&sources);

    for (payload, expected) in [
        (Value::List(vec![Value::string("apple")]), "0:apple"),
        (
            Value::Map(ValueMap::from([("tag".into(), Value::string("apple"))])),
            "tag:apple",
        ),
    ] {
        let data = ValueMap::from([("payload".into(), payload)]);
        assert_eq!(env.render_str(source, data).unwrap(), expected);
    }
}
