#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    Shape, View,
    engine::{Environment, Limits, Options, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};
use serde::Serialize;

struct Views(&'static [(&'static str, &'static str)]);

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|(_, text)| Source::new(format!("views/{name}.blade.html"), *text))
            .ok_or_else(|| missing_view(name))
    }
}

#[test]
fn expands_template_directives_with_rust_operands_and_preserves_w2() {
    let env = Environment::builder(Views(&[]))
        .directive("two", "{{ {1} }}:{{ {0} }}")
        .unwrap()
        .directive("nested", "@two({args})")
        .unwrap()
        .directive("remove", "")
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(
            "A:@nested((1 + 2) * 3, 'a,b'){{-- comment --}}\r\n\r\nB:@remove\nC @@two(1, 2)",
            ValueMap::new(),
        )
        .unwrap(),
        "A:a,b:9\r\nB:C @two(1, 2)"
    );
    let error = env.render_str("A:@two(1)", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Compile);
    assert!(error.message.contains("{1}"));

    let recursive = Environment::builder(Views(&[]))
        .directive("again", "@again")
        .unwrap()
        .build();
    assert_eq!(
        recursive
            .render_str("@again", ValueMap::new())
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
}

#[test]
fn prepares_before_masking_and_restores_raw_regions_from_precompilers() {
    let env = Environment::builder(Views(&[]))
        .prepare_source(|source| source.replace("ORIGINAL", "PREPARED"))
        .precompiler(|source| {
            assert!(!source.contains("{{--"));
            assert!(!source.contains("@code"));
            assert!(!source.contains("@verbatim"));
            source.replace("PREPARED", "COMPILED")
        })
        .build();
    assert_eq!(
        env.render_str(
            "ORIGINAL:@verbatim ORIGINAL @endverbatim{{-- ORIGINAL --}}@code let s = 'ORIGINAL'; @endcode{{ s }}",
            ValueMap::new(),
        ).unwrap(),
        "COMPILED: PREPARED PREPARED"
    );

    let mask_php = Environment::builder(Views(&[]))
        .precompiler(|source| {
            assert!(!source.contains("echo"));
            source.to_owned()
        })
        .build();
    assert!(
        mask_php
            .render_str("@php echo 'hello'; @endphp", ValueMap::new())
            .is_err()
    );
}

#[test]
fn function_directives_receive_typed_values_request_and_output_budget() {
    let builder = || {
        Environment::builder(Views(&[("test", "@decorate(title)\n!")]))
            .helper("prefix", std::sync::Arc::new(|_| Ok(Value::string("<"))))
            .directive_fn("decorate", |args, out, cx| {
                out.escaped(&cx.call("prefix", Vec::new())?.display()?)?;
                out.escaped(args.string(0)?)?;
                out.escaped(&cx.request().environment)?;
                out.raw("<i></i>")
            })
            .unwrap()
    };
    let request = RequestContext {
        environment: "<dev>".into(),
        ..RequestContext::default()
    };
    let data = ValueMap::from([("title".into(), Value::string("&"))]);
    assert_eq!(
        builder()
            .build()
            .render_layers("test", [data.clone()], &request, None)
            .unwrap(),
        "&lt;&amp;&lt;dev&gt;<i></i>!"
    );
    assert_eq!(
        builder()
            .options(Options {
                limits: Limits {
                    output: 5,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build()
            .render_layers("test", [data], &request, None)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
}

#[test]
fn typed_conditions_support_all_block_forms_and_explicit_checks() {
    let env = Environment::builder(Views(&[]))
        .condition("valid", |key: &str, count: i64| key == "x" && count > 0)
        .unwrap()
        .condition("enabled", || true)
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(
            "@valid('x', 0)<b>bad</b>@elsevalid('x', 2)<b>yes</b>@endvalid @unlessvalid('y', 2)<b>no</b>@endvalid @enabled<b>on</b>@endenabled {{ Blade::check('valid', 'x', 1) }}",
            ValueMap::new(),
        ).unwrap(),
        "<b>yes</b> <b>no</b> <b>on</b> true"
    );
    assert!(env.check_condition("VALID", &[]).is_err());
    assert!(
        env.check_condition("valid", &[Value::Int(1), Value::Int(2)])
            .is_err()
    );
    assert!(env.check_condition("valid", &[]).is_err());
    assert!(
        env.check_condition("valid", &[Value::string("x"), Value::Int(1)])
            .unwrap()
    );
}

#[derive(Serialize, Shape)]
struct Label {
    label: String,
}

#[derive(Serialize, Shape)]
struct Annotated {
    #[shape(display = "price")]
    cents: i64,
}

#[derive(Serialize, Shape, View)]
#[view("show")]
struct Product {
    prices: Vec<Annotated>,
}

#[test]
fn named_display_preserves_values_for_expressions_and_follows_nested_shapes() {
    let env = Environment::builder(Views(&[(
        "show",
        "{{ prices[0].cents }}|{{ prices[0].cents + 1 }}|{{ json(prices) }}",
    )]))
    .stringable("price", |price| format!("<{}>", price.display().unwrap()))
    .build();
    let data = Product {
        prices: vec![Annotated { cents: 100 }],
    };
    assert_eq!(
        env.render_model(&data).unwrap(),
        "&lt;100&gt;|101|[{\"cents\":100}]"
    );
}

#[test]
fn creators_precede_composers_and_exact_callbacks_precede_wildcards() {
    let env = Environment::builder(Views(&[
        ("main", "@includeFirst(['missing', 'layouts.cards.row'])"),
        ("layouts.cards.row", "{{ label }}"),
    ]))
    .composer(["layouts.*.row"], |view| Label {
        label: format!(
            "{}:{}",
            view.name(),
            view.get("label").unwrap().display().unwrap()
        ),
    })
    .creator(["layouts/*"], |_| Label {
        label: String::from("created"),
    })
    .composer(["layouts.cards.row"], |view| Label {
        label: format!(
            "{} and composed",
            view.get("label").unwrap().display().unwrap()
        ),
    })
    .build();
    assert_eq!(
        env.render("main", ValueMap::new()).unwrap(),
        "layouts.cards.row:created and composed"
    );
}

#[test]
fn view_helpers_share_the_environment_and_compile_all_reports_each_error() {
    let env = Environment::builder(Views(&[
        ("root", "<main>{{ child }}</main>"),
        ("row", "<b>{{ key }}={{ item }}</b>"),
        (
            "sections",
            "@section('first')<b>a</b>@endsection\n@section('second')<b>b</b>@endsection",
        ),
        ("child", "<i>{{ label }}</i>"),
        (
            "components.card",
            "@props(label)\n<strong>{{ label }}</strong>",
        ),
        ("broken", "@if (true)"),
    ]))
    .alias_include("child", "fixture")
    .unwrap()
    .directive("word", "<em>{{ {0} }}</em>")
    .unwrap()
    .build();
    let child = || ValueMap::from([("label".into(), Value::string("hello"))]);
    assert!(!env.exists("missing").unwrap());
    assert!(env.exists("root").unwrap());
    assert_eq!(
        env.first(&["missing", "child"], child()).unwrap(),
        "<i>hello</i>"
    );
    assert_eq!(
        env.render_when(false, "unknown", ValueMap::new()).unwrap(),
        ""
    );
    assert_eq!(
        env.render_unless(false, "child", child()).unwrap(),
        "<i>hello</i>"
    );
    let mut parent = ValueMap::new();
    env.nest(&mut parent, "child", "child", child()).unwrap();
    assert_eq!(
        env.render("root", parent).unwrap(),
        "<main><i>hello</i></main>"
    );
    assert_eq!(
        env.render_each(
            "row",
            Value::List(vec![Value::string("a"), Value::string("b")]),
            "item",
            None
        )
        .unwrap(),
        "<b>0=a</b><b>1=b</b>"
    );
    assert_eq!(
        env.render_each(
            "row",
            Value::List(Vec::new()),
            "item",
            Some("raw|<i>empty</i>")
        )
        .unwrap(),
        "<i>empty</i>"
    );
    let sections = env.render_sections("sections", ValueMap::new()).unwrap();
    assert_eq!(
        sections.keys().map(String::as_str).collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_eq!(&sections["second"], "<b>b</b>");
    assert_eq!(
        env.render_str("@fixture({ label: 'x' })\n@word('bye')", ValueMap::new())
            .unwrap(),
        "<i>x</i><em>bye</em>"
    );
    assert_eq!(
        env.render_component("card", child()).unwrap(),
        "<strong>hello</strong>"
    );
    let errors = env.compile_views(["broken", "child", "missing"]);
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].chain[0].name, "broken");
    assert_eq!(errors[1].chain[0].name, "missing");
}

#[test]
fn checks_generated_directive_body_conditions_and_composer_shapes() {
    use oxblade::{check::Checker, shape::TypeRegistry, span::SourceMap};

    let env = Environment::builder(Views(&[]))
        .directive("increment", "{{ {0} + 1 }}")
        .unwrap()
        .condition("valid", |count: i64| count > 0)
        .unwrap()
        .composer(["view"], |_| Label {
            label: "abc".into(),
        })
        .build();
    let mut types = TypeRegistry::default();
    let shapes = env.view_shapes("view", &mut types);
    let mut sources = SourceMap::new();
    let template = env
        .compile_source(
            &Source::new("view", "@increment(label) @valid(label)<b>bad</b>@endvalid"),
            &mut sources,
        )
        .unwrap();
    let mut checker = Checker::new(&types, &sources, &());
    env.configure_checker(&mut checker);
    let report = checker.check(template.template(), &checker.scope(shapes[0].clone()));
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|item| item.kind == oxblade::check::DiagnosticKind::Error)
            .count(),
        2
    );
}

#[test]
fn view_api_matches_laravel_oracle() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/cases/extensions/view-api/views");
    let env = Environment::builder(oxblade::loader::FilesystemLoader::new(root)).build();
    let row = |key, item| {
        ValueMap::from([
            ("key".into(), Value::Int(key)),
            ("item".into(), Value::string(item)),
        ])
    };
    let mut html = if env.exists("row").unwrap() {
        String::from("<ok>")
    } else {
        String::from("<missing>")
    };
    html.push_str(&env.first(&["missing", "row"], row(0, "first")).unwrap());
    html.push_str(&env.render_when(true, "row", row(1, "when")).unwrap());
    html.push_str(&env.render_unless(false, "row", row(2, "unless")).unwrap());
    html.push_str(
        &env.render_each(
            "row",
            Value::List(vec![Value::string("each")]),
            "item",
            None,
        )
        .unwrap(),
    );
    let mut container = ValueMap::new();
    env.nest(&mut container, "child", "row", row(3, "nested"))
        .unwrap();
    html.push_str(&env.render("container", container).unwrap());
    html.push_str(&env.render_sections("sections", ValueMap::new()).unwrap()["body"]);
    html.push_str(
        &env.render_str(
            "<u>{{ value }}</u>",
            ValueMap::from([("value".into(), Value::string("inline"))]),
        )
        .unwrap(),
    );
    html.push_str(
        &env.render_component(
            "pill",
            ValueMap::from([("label".into(), Value::string("component"))]),
        )
        .unwrap(),
    );
    assert_eq!(
        html,
        include_str!("../../../conformance/cases/extensions/view-api/expected.html")
    );
}
