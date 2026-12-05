use super::*;

const DYNAMIC_OFFSETS: &str =
    include_str!("../../../../conformance/cases/wp53/dynamic-offsets/template.blade.php");
const COMMON_COLLECTION_METHODS: &str =
    include_str!("../../../../conformance/cases/wp53/common-collection-methods/template.blade.php");

#[test]
fn wp53_read_offsets_match_laravel() {
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../conformance/cases/wp53/dynamic-offsets/data.json"
    ))
    .unwrap();
    let data = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, val)| (key.clone(), oxblade::value::Value::Json(val)))
        .collect();
    assert_eq!(
        render_migrated(DYNAMIC_OFFSETS, &Config::default(), data),
        include_str!("../../../../conformance/cases/wp53/dynamic-offsets/expected.html")
    );
}

#[test]
fn wp53_common_collection_methods_match_laravel() {
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../conformance/cases/wp53/common-collection-methods/data.json"
    ))
    .unwrap();
    let data = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, val)| (key.clone(), oxblade::value::Value::Json(val)))
        .collect();
    assert_eq!(
        render_migrated(COMMON_COLLECTION_METHODS, &Config::default(), data),
        include_str!("../../../../conformance/cases/wp53/common-collection-methods/expected.html")
    );
}

#[test]
fn wp53_offset_forms_respect_array_access_and_short_circuit() {
    use oxblade::value::{Arg, Object, Value};

    #[derive(Debug)]
    struct Access;

    impl<'a> Object<'a> for Access {
        fn type_name(&self) -> &'static str {
            "test array access"
        }

        fn method(
            &self,
            name: &str,
            args: Vec<Arg<'a, '_>>,
        ) -> Option<oxblade::error::Result<Value<'a>>> {
            let [Arg::Value(key)] = args.as_slice() else {
                return None;
            };
            let key = key.as_str()?;
            Some(Ok(match name {
                "offset_exists" => Value::Bool(matches!(key, "show" | "nullable")),
                "offset_get" if key == "nullable" => Value::Null,
                "offset_get" => Value::string("<value>"),
                _ => return None,
            }))
        }
    }

    let config = toml::from_str::<Config>("[helpers]\nfail = 'not_registered'").unwrap();
    let data = [("a".into(), Value::object(Access))].into();
    assert_eq!(
        render_migrated(
            "{{ $a['hidden'] }}|{{ $a['hidden'] ?? 'fallback' }}|{{ $a['show'] ?? fail() }}|{{ isset($a['nullable']) ? 'set' : 'absent' }}|{{ $a['nullable'] ?? 'fallback' }}|{{ isset($a['hidden'], $a[fail()]) ? 'bad' : 'short-circuit' }}",
            &config,
            data,
        ),
        "&lt;value&gt;|fallback|&lt;value&gt;|set|fallback|short-circuit"
    );
}

#[test]
fn wp53_untyped_take_and_chunk_preserve_sparse_keys() {
    use oxblade::value::{Value, ValueMap};

    let items = Value::Map(
        [
            ("3".to_owned(), Value::string("a")),
            ("9".to_owned(), Value::string("b")),
        ]
        .into(),
    );
    let data: ValueMap<'_> = [("items".to_owned(), items)].into();
    assert_eq!(
        render_migrated(
            "{{ $items->take(1) }}|{{ $items->chunk(1) }}",
            &Config::default(),
            data,
        ),
        "{&quot;3&quot;:&quot;a&quot;}|[{&quot;3&quot;:&quot;a&quot;},{&quot;9&quot;:&quot;b&quot;}]"
    );
}
