#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    error::ErrorKind,
    eval::Evaluator,
    span::{FileId, Span},
    syntax::{parse_code, parse_expression},
    value::{Value, ValueMap},
};

fn span(source: &str) -> Span {
    Span::new(FileId(7), 0, u32::try_from(source.len()).unwrap())
}

fn display(eval: &mut Evaluator<'_>, source: &str) -> String {
    eval.eval(&parse_expression(source, span(source)).unwrap())
        .unwrap()
        .display()
        .unwrap()
}

#[test]
fn rust_operators_casts_and_short_circuiting_are_strict() {
    let mut eval = Evaluator::new([]);
    for (source, expected) in [
        ("7 / 2", "3"),
        ("7 as f64 / 2.0", "3.5"),
        ("-7 % 2", "-1"),
        ("false && unknown", "false"),
        ("true || unknown", "true"),
        ("'2'.parse::<i64>()? + 3", "5"),
        ("missing?.city?.name ?? 'fallback'", "fallback"),
        ("format('{{{}}}', None)", "{}"),
        ("match 4 { x if x > 2 => x, _ => 0 }", "4"),
    ] {
        assert_eq!(display(&mut eval, source), expected, "{source}");
    }
    for source in [
        "7 / 0",
        "9223372036854775807 + 1",
        "1 == 1.0",
        "'1' + 1",
        "if 1 { true }",
        "'x'.parse::<i64>()?",
        "(3 + 'x') ?? 7",
    ] {
        let error = eval
            .eval(&parse_expression(source, span(source)).unwrap())
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render, "{source}");
        assert_eq!(error.span.unwrap().file, FileId(7), "{source}");
    }
}

#[test]
fn mutable_bindings_copy_view_values_and_closures_capture_by_value() {
    let json = serde_json::json!([2, 3]);
    let data = ValueMap::from([("data".to_owned(), Value::Json(&json))]);
    let mut eval = Evaluator::new([data]);
    let source = "
        let mut items = data;
        items.push(4);
        items[0] += 5;
        let mut scale = 2;
        let apply = |n| n * scale;
        scale = 3;
        let mut total = 0;
        for n in (1..=5).rev().step_by(2) {
            if n == 3 { continue; }
            total += apply(n);
        }
    ";
    let (statements, errors) = parse_code(source, span(source));
    assert!(errors.is_empty(), "{errors:?}");
    eval.execute(&statements).unwrap();
    assert_eq!(display(&mut eval, "items[0]"), "7");
    assert_eq!(display(&mut eval, "items.len()"), "3");
    assert_eq!(display(&mut eval, "data.len()"), "2");
    assert_eq!(display(&mut eval, "total"), "12");
    let source = "data.push(0)";
    assert!(
        eval.eval(&parse_expression(source, span(source)).unwrap())
            .is_err()
    );
}

#[test]
fn collection_mutators_replace_only_mutable_bindings() {
    let mut eval = Evaluator::new([]);
    let source = "
        let mut map = { a: 1, b: 2, c: 3 };
        map.put('d', 4);
        map.forget('a');
        map.pull('b');
        map.transform(|value| value * 10);
        let mut list = [1, 2];
        list.unshift(0);
        list.shift();
        list.splice(1, 1, [5, 6]);
    ";
    let (statements, errors) = parse_code(source, span(source));
    assert!(errors.is_empty(), "{errors:?}");
    eval.execute(&statements).unwrap();
    assert_eq!(display(&mut eval, "map.len()"), "2");
    assert_eq!(display(&mut eval, "map.d"), "40");
    assert_eq!(display(&mut eval, "list.len()"), "3");
    assert_eq!(display(&mut eval, "list[2]"), "6");
}
