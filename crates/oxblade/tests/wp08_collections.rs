#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    collections::{function, method},
    error::{Error, ErrorKind, Result},
    value::{Arg, Callable, Object, Value},
};
use serde::Deserialize;
use serde_json::{Value as Json, json};

#[derive(Deserialize)]
struct Fixture {
    surface: String,
    method: String,
    input: Json,
    args: Vec<Json>,
    expected: Option<Json>,
    error: Option<String>,
}

fn encode(value: &Value<'_>) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Int(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::Str(v) | Value::Html(v) => json!(v),
        Value::Json(v) => (*v).clone(),
        Value::List(v) => Json::Array(v.iter().map(encode).collect()),
        Value::Map(v) => Json::Object(v.iter().map(|(k, v)| (k.clone(), encode(v))).collect()),
        Value::Object(v) => panic!("unexpected object {}", v.type_name()),
    }
}

fn number(value: &Value<'_>) -> i64 {
    match value.scalar() {
        Value::Int(n) => n,
        value => panic!("test callback expected integer, got {value:?}"),
    }
}

#[derive(Debug)]
struct Recipe<'r>(&'r str);

impl<'a> Callable<'a> for Recipe<'_> {
    fn call(&mut self, args: &[Value<'a>]) -> Result<Value<'a>> {
        let v = |i: usize| args[i].scalar();
        Ok(match self.0 {
            "positive" => Value::Bool(number(&v(0)) > 0),
            "even" => Value::Bool(number(&v(0)) % 2 == 0),
            "key_b" => Value::Bool(v(1).as_str() == Some("b")),
            "twice" => Value::Int(number(&v(0)) * 2),
            "plus_index" | "add" => Value::Int(number(&v(0)) + number(&v(1))),
            "pairs" => Value::Map([(v(1).display()?, Value::Int(number(&v(0)) * 2))].into()),
            "parity_groups" => {
                let key = if number(&v(0)) % 2 == 0 {
                    "even"
                } else {
                    "odd"
                };
                Value::Map([(key.to_owned(), v(0))].into())
            }
            "around" => Value::List(vec![v(0), Value::Int(-number(&v(0)))]),
            "fold" => Value::string(format!(
                "{}{}{}",
                v(0).display()?,
                v(2).display()?,
                v(1).display()?
            )),
            "spread_fold" => Value::List(vec![
                Value::Int(number(&v(0)) + number(&v(2))),
                Value::Int(number(&v(1)) + 1),
            ]),
            "same_bucket" => {
                let group = v(2);
                let last = method("last", &group, vec![]).unwrap()?;
                Value::Bool(number(&v(0)) == number(&last))
            }
            "size" => method("len", &v(0), vec![]).unwrap()?,
            "fallback" => Value::string("fallback"),
            "case_insensitive" => Value::Int(
                v(0).display()?
                    .to_ascii_lowercase()
                    .cmp(&v(1).display()?.to_ascii_lowercase()) as i64,
            ),
            "descending" => Value::Int(v(1).display()?.cmp(&v(0).display()?) as i64),
            "error" => return Err(Error::new(ErrorKind::Render, "callback error", None)),
            _ => panic!("unknown fixture callback {}", self.0),
        })
    }
}

impl<'a> Object<'a> for Recipe<'a> {
    fn type_name(&self) -> &'static str {
        "fixture_closure"
    }

    fn call(&self, args: &[Value<'a>]) -> Option<Result<Value<'a>>> {
        Some(Callable::call(&mut Recipe(self.0), args))
    }
}

fn fixture_value(json: &Json) -> Value<'_> {
    if let Some(name) = json["$callback"].as_str() {
        Value::object(Recipe(name))
    } else if let Some(values) = json.as_array() {
        Value::List(values.iter().map(fixture_value).collect())
    } else {
        Value::Json(json)
    }
}

fn call_fixture(fixture: &Fixture) -> Result<Json> {
    let mut recipes = fixture
        .args
        .iter()
        .map(|v| v["$callback"].as_str().map(Recipe))
        .collect::<Vec<_>>();
    let mut args = fixture
        .args
        .iter()
        .zip(&mut recipes)
        .map(|(value, recipe)| match recipe {
            Some(recipe) => Arg::Closure(recipe),
            None => Arg::Value(fixture_value(value)),
        })
        .collect::<Vec<_>>();
    let input = Value::Json(&fixture.input);
    let result = match fixture.surface.as_str() {
        "method" => method(&fixture.method, &input, args),
        "arr" => {
            args.insert(0, Arg::Value(input));
            function(&format!("arr::{}", fixture.method), args)
        }
        "collection" => function(&format!("collection::{}", fixture.method), args),
        surface => panic!("unknown fixture surface {surface}"),
    };
    result
        .unwrap_or_else(|| {
            panic!(
                "missing dispatch for {}::{}",
                fixture.surface, fixture.method
            )
        })
        .map(|v| encode(&v))
}

#[test]
fn matches_laravel_collection_and_arr_fixtures() {
    let mut differences = Vec::new();
    for line in include_str!("../../../conformance/collections/laravel13.jsonl").lines() {
        let fixture: Fixture = serde_json::from_str(line).unwrap();
        let result = call_fixture(&fixture);
        let matches = match (&result, &fixture.error) {
            (Err(error), Some(_)) => error.kind == ErrorKind::Render,
            (Ok(actual), None) => {
                let actual = serde_json::to_vec(&actual).unwrap();
                let expected = serde_json::to_vec(&fixture.expected.unwrap_or(Json::Null)).unwrap();
                actual == expected
            }
            _ => false,
        };
        if !matches {
            differences.push(format!("{line}\nActual: {result:?}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn invoke<'a>(name: &str, input: &'a Json, args: Vec<Arg<'a, '_>>) -> Result<Json> {
    method(name, &Value::Json(input), args)
        .expect("known collection method")
        .map(|v| encode(&v))
}

fn data(value: &Json) -> Arg<'_, '_> {
    Arg::Value(Value::Json(value))
}

#[test]
fn strict_equality_and_booleans() {
    let items = json!([{"x":"1"}, {"x":1}, {"x":1.0}, {"x":true}]);
    assert_eq!(
        invoke("where", &items, vec![data(&json!("x")), data(&json!(1))]).unwrap(),
        json!([{"x":1}])
    );
    assert_eq!(
        invoke(
            "where_in",
            &items,
            vec![data(&json!("x")), data(&json!([1.0])), data(&json!(false))]
        )
        .unwrap(),
        json!([{"x":1.0}])
    );
    assert_eq!(
        invoke("unique", &json!([1, "1", 1.0, true, 1]), vec![]).unwrap(),
        json!([1, "1", 1.0, true])
    );
    assert_eq!(
        invoke("search", &json!([1]), vec![data(&json!("1"))]).unwrap(),
        Json::Null
    );
    assert_eq!(
        invoke("filter", &json!([0, null, false, ""]), vec![]).unwrap(),
        json!([0, false, ""])
    );
    let mut twice = Recipe("twice");
    assert!(invoke("filter", &json!([1]), vec![Arg::Closure(&mut twice)]).is_err());
    assert!(invoke("sort", &json!([1, "2"]), vec![]).is_err());
    assert!(invoke("map", &json!([]), vec![data(&json!(1))]).is_err());
    assert!(invoke("filter", &json!([]), vec![data(&json!(1))]).is_err());
    assert_eq!(invoke("avg", &json!([1, 3]), vec![]).unwrap(), json!(2.0));
    assert_eq!(
        invoke("slice", &json!({"a": 1}), vec![data(&json!(1))]).unwrap(),
        json!({})
    );
    assert!(invoke("sum", &json!([1, 2.0]), vec![]).is_err());
    assert!(invoke("sum", &json!([i64::MAX, 1]), vec![]).is_err());
}

#[test]
fn lists_compact_and_map_order_survives() {
    let input = json!([1, 2, 4, 3]);
    let mut even = Recipe("even");
    assert_eq!(
        invoke("filter", &input, vec![Arg::Closure(&mut even)]).unwrap(),
        json!([2, 4])
    );
    assert_eq!(
        invoke("chunk", &input, vec![data(&json!(2))]).unwrap(),
        json!([[1, 2], [4, 3]])
    );
    assert_eq!(
        invoke("skip", &input, vec![data(&json!(2))]).unwrap(),
        json!([4, 3])
    );
    assert_eq!(invoke("rev", &input, vec![]).unwrap(), json!([3, 4, 2, 1]));
    assert_eq!(
        invoke("duplicates", &json!([3, 5, 5, 3]), vec![]).unwrap(),
        json!([5, 3])
    );

    let input = json!([{"name":"a","score":2,"country":"z"}, {"name":"b","score":1,"country":"a"}, {"name":"c","score":2,"country":"z"}]);
    let sorted = invoke("sort_by_desc", &input, vec![data(&json!("score"))]).unwrap();
    assert_eq!(sorted[0]["name"], "a");
    assert_eq!(sorted[1]["name"], "c");
    assert_eq!(sorted[2]["name"], "b");
    let grouped = invoke("group_by", &input, vec![data(&json!("country"))]).unwrap();
    assert_eq!(
        grouped.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["z", "a"]
    );
}

#[test]
fn dot_paths_include_indices_wildcards_and_literal_segments() {
    let input = json!([
        {"team":[{"name":"Ada"}, {"name":null}, {}]},
        {"team":[]},
        {"team":[{"name":"Lin"}]},
    ]);
    assert_eq!(
        invoke("pluck", &input, vec![data(&json!("team.0.name"))]).unwrap(),
        json!(["Ada", null, "Lin"])
    );
    assert_eq!(
        invoke("pluck", &input, vec![data(&json!("team.*.name"))]).unwrap(),
        json!([["Ada", null, null], [], ["Lin"]])
    );
    assert_eq!(
        invoke("pluck", &input, vec![data(&json!("team.{last}.name"))]).unwrap(),
        json!([null, null, "Lin"])
    );
    assert_eq!(
        invoke("pluck", &json!([{"*":2}]), vec![data(&json!("\\*"))]).unwrap(),
        json!([2])
    );
}

#[test]
fn functional_mutation_and_limits() {
    let items = json!(["a", "b", "c", "d", "e"]);
    assert_eq!(
        invoke("forget", &items, vec![data(&json!([1, 3]))]).unwrap(),
        json!(["a", "c", "e"])
    );
    assert_eq!(
        invoke(
            "pull",
            &items,
            vec![data(&json!(1)), data(&json!("fallback"))]
        )
        .unwrap(),
        json!(["a", "c", "d", "e"])
    );
    assert_eq!(
        invoke("pop", &items, vec![data(&json!(2))]).unwrap(),
        json!(["a", "b", "c"])
    );
    assert_eq!(
        invoke("shift", &items, vec![]).unwrap(),
        json!(["b", "c", "d", "e"])
    );
    assert_eq!(
        invoke(
            "splice",
            &items,
            vec![data(&json!(-3)), data(&json!(2)), data(&json!(["f"]))]
        )
        .unwrap(),
        json!(["a", "b", "f", "e"])
    );
    assert_eq!(
        invoke(
            "get_or_put",
            &items,
            vec![data(&json!(5)), data(&json!("f"))]
        )
        .unwrap(),
        json!(["a", "b", "c", "d", "e", "f"])
    );
    let mut fail = Recipe("error");
    assert_eq!(
        invoke(
            "get_or_put",
            &items,
            vec![data(&json!(0)), Arg::Closure(&mut fail)]
        )
        .unwrap(),
        items
    );
    assert_eq!(
        invoke("put", &items, vec![data(&json!(0)), data(&json!("z"))]).unwrap(),
        json!(["z", "b", "c", "d", "e"])
    );
    assert_eq!(items, json!(["a", "b", "c", "d", "e"]));
    assert_eq!(
        invoke(
            "pad",
            &items,
            vec![data(&json!(i64::MIN)), data(&Json::Null)]
        )
        .unwrap_err()
        .kind,
        ErrorKind::Limit
    );
}

#[test]
fn callback_errors_and_missing_dispatch() {
    let mut fail = Recipe("error");
    assert_eq!(
        invoke("sort", &json!([1, 2]), vec![Arg::Closure(&mut fail)])
            .unwrap_err()
            .message,
        "callback error"
    );
    assert!(invoke("take", &json!([1]), vec![]).is_err());
    for name in ["count", "reverse", "implode", "lazy", "macro", "nonsense"] {
        assert!(method(name, &Value::List(vec![]), vec![]).is_none());
    }
    assert!(method("len", &Value::string("a"), vec![]).is_none());
    assert!(function("arr::nonsense", vec![]).is_none());
}

#[test]
fn evaluates_collection_calls_through_the_template_expression_library() {
    use oxblade::{
        eval::Evaluator,
        span::{FileId, Span},
        syntax::parse_expression,
    };

    let source = "arr::wrap('city').concat([1, 2, 3]).skip(1).map(|v, k| v + k).pipe_through([|xs| xs.sum(), |total| total + 1])";
    let span = Span::new(FileId(0), 0, source.len() as u32);
    let expr = parse_expression(source, span).unwrap();
    let mut evaluator = Evaluator::new([]);
    assert_eq!(encode(&evaluator.eval(&expr).unwrap()), json!(10));
}

#[test]
fn sort_keys_edge_cases() {
    use oxblade::value::ValueMap;

    // 1. NaN for len == 1 succeeds (no pairwise comparison required), while len >= 2 errors.
    let single_nan = Value::List(vec![Value::Float(f64::NAN)]);
    for op in ["sort", "sort_desc"] {
        let out = method(op, &single_nan, vec![]).unwrap().unwrap();
        let Value::List(items) = out else {
            panic!("expected list for {op}");
        };
        assert_eq!(items.len(), 1);
        assert!(matches!(items[0], Value::Float(f) if f.is_nan()));
    }
    let single_nan_row = Value::List(vec![Value::Map(ValueMap::from([
        ("id".into(), Value::string("only")),
        ("v".into(), Value::Float(f64::NAN)),
    ]))]);
    for op in ["sort_by", "sort_by_desc"] {
        let out = method(op, &single_nan_row, vec![Arg::Value(Value::string("v"))])
            .unwrap()
            .unwrap();
        let Value::List(items) = out else {
            panic!("expected list for {op}");
        };
        assert_eq!(items.len(), 1);
    }

    let two_with_nan = Value::List(vec![Value::Float(1.0), Value::Float(f64::NAN)]);
    for op in ["sort", "sort_desc"] {
        let err = method(op, &two_with_nan, vec![]).unwrap().unwrap_err();
        assert_eq!(err.message, "cannot order NaN", "{op}");
    }
    let two_rows_with_nan = Value::List(vec![
        Value::Map(ValueMap::from([("v".into(), Value::Float(1.0))])),
        Value::Map(ValueMap::from([("v".into(), Value::Float(f64::NAN))])),
    ]);
    for op in ["sort_by", "sort_by_desc"] {
        let err = method(op, &two_rows_with_nan, vec![Arg::Value(Value::string("v"))])
            .unwrap()
            .unwrap_err();
        assert_eq!(err.message, "cannot order NaN", "{op}");
    }

    // 2. -0.0 vs +0.0 stability in both ascending and descending sort_by.
    let row = |id: &'static str, v: f64| {
        Value::Map(ValueMap::from([
            ("id".into(), Value::string(id)),
            ("v".into(), Value::Float(v)),
        ]))
    };
    let signed_zeros = Value::List(vec![
        row("pos_one", 1.0),
        row("neg_zero_a", -0.0),
        row("pos_zero", 0.0),
        row("neg_zero_b", -0.0),
        row("neg_one", -1.0),
    ]);
    let ids = |value: Value<'_>| -> Vec<String> {
        let Value::List(items) = value else {
            panic!("expected list");
        };
        items
            .into_iter()
            .map(|item| item.field("id").unwrap().display().unwrap())
            .collect()
    };
    let asc = method(
        "sort_by",
        &signed_zeros,
        vec![Arg::Value(Value::string("v"))],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        ids(asc),
        vec!["neg_one", "neg_zero_a", "pos_zero", "neg_zero_b", "pos_one"]
    );
    let desc = method(
        "sort_by_desc",
        &signed_zeros,
        vec![Arg::Value(Value::string("v"))],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        ids(desc),
        vec!["pos_one", "neg_zero_a", "pos_zero", "neg_zero_b", "neg_one"]
    );

    // 3. Mixed Int/Float errors regardless of whether Int or Float appears first.
    for mixed in [
        Value::List(vec![Value::Int(1), Value::Float(2.5)]),
        Value::List(vec![Value::Float(2.5), Value::Int(1)]),
    ] {
        for op in ["sort", "sort_desc"] {
            let err = method(op, &mixed, vec![]).unwrap().unwrap_err();
            assert_eq!(
                err.message, "collection ordering requires values of the same ordered type",
                "{op}"
            );
        }
    }
    for mixed_rows in [
        Value::List(vec![
            Value::Map(ValueMap::from([("v".into(), Value::Int(1))])),
            Value::Map(ValueMap::from([("v".into(), Value::Float(2.5))])),
        ]),
        Value::List(vec![
            Value::Map(ValueMap::from([("v".into(), Value::Float(2.5))])),
            Value::Map(ValueMap::from([("v".into(), Value::Int(1))])),
        ]),
    ] {
        for op in ["sort_by", "sort_by_desc"] {
            let err = method(op, &mixed_rows, vec![Arg::Value(Value::string("v"))])
                .unwrap()
                .unwrap_err();
            assert_eq!(
                err.message, "collection ordering requires values of the same ordered type",
                "{op}"
            );
        }
    }
}

#[derive(serde::Serialize, oxblade::Shape)]
struct TaggedRow {
    name: String,
    group: String,
    rank: i64,
    #[shape(display = "tags")]
    tags: Vec<String>,
}

#[derive(serde::Serialize, oxblade::Shape, oxblade::View)]
#[view("display_collections")]
struct DisplayCollectionsModel {
    items: Vec<TaggedRow>,
    #[shape(display = "selectors")]
    sort_selectors: Vec<Vec<String>>,
    #[shape(display = "selectors")]
    group_selectors: Vec<String>,
}

#[test]
fn display_value_wrapped_selectors_and_group_labels() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let template = "\
sorted={{ items.sort_by(sort_selectors).pluck('name').join(',') }}|\
grouped={{ json(items.group_by(group_selectors).map(|g| g.keys())) }}|\
tags={{ json(items.group_by('tags').map(|g| g.pluck('name'))) }}|\
closure_tags={{ json(items.group_by(|r| r.tags).map(|g| g.pluck('name'))) }}";

    let env = Environment::builder(MemoryLoader::new().view("display_collections", template))
        .stringable("selectors", |_| "selectors".into())
        .stringable("tags", |_| "tags".into())
        .build();

    let model = DisplayCollectionsModel {
        items: vec![
            TaggedRow {
                name: "b".into(),
                group: "g1".into(),
                rank: 1,
                tags: vec!["red".into(), "warm".into()],
            },
            TaggedRow {
                name: "a".into(),
                group: "g1".into(),
                rank: 2,
                tags: vec!["blue".into()],
            },
            TaggedRow {
                name: "c".into(),
                group: "g2".into(),
                rank: 3,
                tags: vec!["red".into()],
            },
        ],
        sort_selectors: vec![
            vec!["group".into(), "asc".into()],
            vec!["rank".into(), "desc".into()],
        ],
        group_selectors: vec!["group".into(), "name".into()],
    };

    let rendered = env.render_model(&model).unwrap();
    assert_eq!(
        rendered,
        "sorted=a,b,c|\
grouped={\"g1\":[\"b\",\"a\"],\"g2\":[\"c\"]}|\
tags={\"red\":[\"b\",\"c\"],\"warm\":[\"b\"],\"blue\":[\"a\"]}|\
closure_tags={\"red\":[\"b\",\"c\"],\"warm\":[\"b\"],\"blue\":[\"a\"]}"
    );
}

#[derive(Debug)]
struct RecordObject {
    kind: &'static str,
    score: i64,
}

impl<'a> Object<'a> for RecordObject {
    fn type_name(&self) -> &'static str {
        "RecordObject"
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        match name {
            "kind" => Some(Value::string(self.kind)),
            "score" => Some(Value::Int(self.score)),
            _ => None,
        }
    }
}

#[test]
fn simple_field_fast_path_on_lists_and_objects() {
    // SimpleField on JSON list of lists (index '0' / '1').
    let json_rows = json!([["b", 2], ["a", 3], ["b", 1]]);
    assert_eq!(
        invoke("sort_by", &json_rows, vec![data(&json!("1"))]).unwrap(),
        json!([["b", 1], ["b", 2], ["a", 3]])
    );
    assert_eq!(
        invoke("group_by", &json_rows, vec![data(&json!("0"))]).unwrap(),
        json!({"b": [["b", 2], ["b", 1]], "a": [["a", 3]]})
    );
    assert_eq!(
        invoke(
            "where",
            &json_rows,
            vec![data(&json!("0")), data(&json!("b"))]
        )
        .unwrap(),
        json!([["b", 2], ["b", 1]])
    );
    assert_eq!(
        invoke("pluck", &json_rows, vec![data(&json!("1"))]).unwrap(),
        json!([2, 3, 1])
    );

    // SimpleField on owned Value::List of Value::List.
    let owned_rows = Value::List(vec![
        Value::List(vec![Value::string("b"), Value::Int(2)]),
        Value::List(vec![Value::string("a"), Value::Int(3)]),
        Value::List(vec![Value::string("b"), Value::Int(1)]),
    ]);
    assert_eq!(
        encode(
            &method("sort_by", &owned_rows, vec![Arg::Value(Value::string("1"))])
                .unwrap()
                .unwrap()
        ),
        json!([["b", 1], ["b", 2], ["a", 3]])
    );
    assert_eq!(
        encode(
            &method(
                "group_by",
                &owned_rows,
                vec![Arg::Value(Value::string("0"))]
            )
            .unwrap()
            .unwrap()
        ),
        json!({"b": [["b", 2], ["b", 1]], "a": [["a", 3]]})
    );

    // SimpleField on Value::List of custom Value::Object implementing Object::field.
    let objects = Value::List(vec![
        Value::object(RecordObject {
            kind: "beta",
            score: 20,
        }),
        Value::object(RecordObject {
            kind: "alpha",
            score: 30,
        }),
        Value::object(RecordObject {
            kind: "beta",
            score: 10,
        }),
    ]);
    let sorted = method(
        "sort_by",
        &objects,
        vec![Arg::Value(Value::string("score"))],
    )
    .unwrap()
    .unwrap();
    let sorted_scores = method("pluck", &sorted, vec![Arg::Value(Value::string("score"))])
        .unwrap()
        .unwrap();
    assert_eq!(encode(&sorted_scores), json!([10, 20, 30]));

    let grouped = method(
        "group_by",
        &objects,
        vec![Arg::Value(Value::string("kind"))],
    )
    .unwrap()
    .unwrap();
    let Value::Map(groups) = grouped else {
        panic!("expected map from group_by");
    };
    assert_eq!(groups.keys().collect::<Vec<_>>(), vec!["beta", "alpha"]);
    assert_eq!(
        encode(
            &method(
                "pluck",
                &groups["beta"],
                vec![Arg::Value(Value::string("score"))]
            )
            .unwrap()
            .unwrap()
        ),
        json!([20, 10])
    );

    let filtered = method(
        "where",
        &objects,
        vec![
            Arg::Value(Value::string("kind")),
            Arg::Value(Value::string("beta")),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        encode(
            &method("pluck", &filtered, vec![Arg::Value(Value::string("score"))])
                .unwrap()
                .unwrap()
        ),
        json!([20, 10])
    );
}
