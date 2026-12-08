#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    any::Any,
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use oxblade::{
    Shape,
    check::{Checker, DiagnosticKind, Signature},
    engine::Environment,
    error::Result,
    loader::MemoryLoader,
    parser,
    render::components::{
        MethodInvoke, borrowed_methods, borrowed_receiver, owned_methods, owned_receiver,
    },
    shape::{Html, TypeDesc, TypeRegistry},
    span::SourceMap,
    value::{Object, Value, ValueMap},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Shape)]
struct LinkedDestination {
    slug: String,
}

#[oxblade::methods]
impl LinkedDestination {
    pub fn label(&self) -> String {
        format!("dest:{}", self.slug)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct UnshapedPayload(i64);

#[derive(Debug, Clone, Serialize, Deserialize, Shape)]
struct CheckedCity {
    name: String,
    score: i64,
}

#[oxblade::methods]
impl CheckedCity {
    pub fn score_for(&self, metric: &str) -> i64 {
        if metric == "safety" { self.score } else { 0 }
    }

    pub fn checked_label(&self, prefix: &str) -> Result<String> {
        Ok(format!("{prefix}:{}", self.name))
    }

    pub fn destination(&self) -> LinkedDestination {
        LinkedDestination {
            slug: self.name.to_lowercase(),
        }
    }

    pub fn badge_html(&self) -> Html {
        Html::new(format!("<b>{}</b>", self.name))
    }

    pub fn unshaped(&self, payload: UnshapedPayload) -> UnshapedPayload {
        UnshapedPayload(payload.0 + self.score)
    }

    pub fn duplicate(&self) -> Self {
        self.clone()
    }
}

#[allow(dead_code)]
#[derive(Shape)]
struct CityPage {
    city: CheckedCity,
}

fn parse_template(sources: &mut SourceMap, name: &str, text: &str) -> oxblade::ast::Template {
    let file = sources.add(name, text).unwrap();
    let parsed = parser::parse(file, text, &oxblade::lexer::DirectiveTable::new());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    parsed.template
}

fn error_codes(report: &oxblade::check::Report) -> Vec<&'static str> {
    report
        .diagnostics
        .iter()
        .filter(|diag| diag.kind == DiagnosticKind::Error)
        .map(|diag| diag.code)
        .collect()
}

#[test]
fn checker_sees_oxblade_methods_signatures_return_shapes_and_unshaped_fallback() {
    let env = Environment::builder(MemoryLoader::new())
        .methods([
            CheckedCity::OXBLADE_METHODS,
            LinkedDestination::OXBLADE_METHODS,
        ])
        .build();

    let mut registry = TypeRegistry::default();
    let page_shape = CityPage::serialize_shape(&mut registry);
    env.register_method_types(&mut registry);

    let mut sources = SourceMap::new();
    let ok_view = parse_template(
        &mut sources,
        "ok",
        "{{ city.score_for('safety') }}|{{ city.checked_label('eu') }}|{{ city.destination().label() }}|{{ city.destination().slug }}|{!! city.badge_html() !!}|{{ city.unshaped(1) }}|{{ city.duplicate().name }}",
    );
    let bad_view = parse_template(
        &mut sources,
        "bad",
        "{{ city.score_for(42) }}|{{ city.score_for() }}|{{ city.missing() }}|{{ city.destination().missing() }}",
    );

    let mut checker = Checker::new(&registry, &sources, &());
    env.configure_checker(&mut checker);
    let scope = checker.scope(page_shape);

    let ok_report = checker.check(&ok_view, &scope);
    assert_eq!(error_codes(&ok_report), Vec::<&str>::new(), "{ok_report:?}");

    let bad_report = checker.check(&bad_view, &scope);
    assert_eq!(
        error_codes(&bad_report),
        vec![
            "argument-type",
            "argument-count",
            "unknown-method",
            "unknown-method"
        ],
        "{bad_report:?}"
    );
}

#[test]
fn manual_checker_method_override_beats_configure_checker() {
    let env = Environment::builder(MemoryLoader::new())
        .methods([CheckedCity::OXBLADE_METHODS])
        .build();

    let mut registry = TypeRegistry::default();
    let page_shape = CityPage::serialize_shape(&mut registry);
    let mut sources = SourceMap::new();
    let view = parse_template(&mut sources, "override", "{{ city.score_for(42) }}");

    let mut checker = Checker::new(&registry, &sources, &());
    checker.methods.insert(
        (
            std::any::type_name::<CheckedCity>().into(),
            "score_for".into(),
        ),
        Signature::new(vec![TypeDesc::Int], TypeDesc::Int),
    );
    env.configure_checker(&mut checker);

    let scope = checker.scope(page_shape);
    let report = checker.check(&view, &scope);
    assert_eq!(error_codes(&report), Vec::<&str>::new(), "{report:?}");
}

#[derive(Debug)]
struct NativeCounter {
    base: i64,
    calls: Rc<Cell<usize>>,
}

#[oxblade::methods(native)]
impl NativeCounter {
    pub fn total(&self, bonus: i64) -> i64 {
        self.calls.set(self.calls.get() + 1);
        self.base + bonus
    }
}

#[test]
fn native_methods_work_without_serde_derives_borrowed_and_owned() {
    let env = Environment::builder(MemoryLoader::new())
        .methods([NativeCounter::OXBLADE_METHODS])
        .build();

    let calls = Rc::new(Cell::new(0));
    let counter = NativeCounter {
        base: 10,
        calls: Rc::clone(&calls),
    };
    let borrowed = ValueMap::from([("counter".into(), borrowed_methods(&counter))]);
    assert_eq!(
        env.render_str("{{ counter.total(5) }}", borrowed).unwrap(),
        "15"
    );
    assert_eq!(calls.get(), 1);

    let owned = ValueMap::from([(
        "counter".into(),
        owned_methods(NativeCounter {
            base: 20,
            calls: Rc::clone(&calls),
        }),
    )]);
    assert_eq!(
        env.render_str("{{ counter.total(7) }}", owned).unwrap(),
        "27"
    );
    assert_eq!(calls.get(), 2);

    // Calling a native-only method directly on a JSON map reports a clear error.
    let raw = ValueMap::from([("counter".into(), Value::Map(ValueMap::new()))]);
    let error = env
        .render_str("{{ counter.total(1) }}", raw)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("native or borrowed receiver"),
        "unexpected error: {error}"
    );
}

#[derive(Debug, Shape)]
struct BorrowedPost<'a> {
    title: &'a str,
    body: &'a str,
    #[serde(skip)]
    serializations: &'a AtomicUsize,
}

impl Serialize for BorrowedPost<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        self.serializations.fetch_add(1, Ordering::SeqCst);
        let mut state = serializer.serialize_struct("BorrowedPost", 2)?;
        state.serialize_field("title", self.title)?;
        state.serialize_field("body", self.body)?;
        state.end()
    }
}

#[oxblade::methods]
impl<'a> BorrowedPost<'a> {
    pub fn excerpt(&self, chars: usize) -> String {
        self.body.chars().take(chars).collect()
    }

    pub fn heading(&self) -> &'a str {
        self.title
    }
}

#[allow(dead_code)]
#[derive(Shape)]
struct PostPage<'a> {
    post: BorrowedPost<'a>,
}

#[test]
fn lifetime_borrowed_receiver_dispatches_zero_copy_and_checks_statically() {
    let env = Environment::builder(MemoryLoader::new())
        .methods([BorrowedPost::OXBLADE_METHODS])
        .build();

    let serializations = AtomicUsize::new(0);
    let title = String::from("Rust Blade");
    let body = String::from("Zero-copy borrowed receiver");
    let post = BorrowedPost {
        title: &title,
        body: &body,
        serializations: &serializations,
    };

    // Method-only template never serializes the borrowed receiver at all.
    let method_only = ValueMap::from([("post".into(), borrowed_receiver(&post))]);
    assert_eq!(
        env.render_str("{{ post.heading() }}:{{ post.excerpt(4) }}", method_only)
            .unwrap(),
        "Rust Blade:Zero"
    );
    assert_eq!(serializations.load(Ordering::SeqCst), 0);

    // Accessing a field lazily projects once; methods still run directly on &BorrowedPost.
    let mixed = ValueMap::from([("post".into(), borrowed_receiver(&post))]);
    assert_eq!(
        env.render_str(
            "{{ post.title }}|{{ post.body }}|{{ post.excerpt(9) }}",
            mixed
        )
        .unwrap(),
        "Rust Blade|Zero-copy borrowed receiver|Zero-copy"
    );
    assert_eq!(serializations.load(Ordering::SeqCst), 1);

    // Owned receiver also dispatches directly and projects lazily.
    let owned_serializations = AtomicUsize::new(0);
    let owned = ValueMap::from([(
        "post".into(),
        owned_receiver(BorrowedPost {
            title: &title,
            body: &body,
            serializations: &owned_serializations,
        }),
    )]);
    assert_eq!(
        env.render_str("{{ post.excerpt(4) }}|{{ post.title }}", owned)
            .unwrap(),
        "Zero|Rust Blade"
    );
    assert_eq!(owned_serializations.load(Ordering::SeqCst), 1);

    // Static checker validates lifetime-parameterized native receivers.
    let mut registry = TypeRegistry::default();
    let shape = PostPage::serialize_shape(&mut registry);
    env.register_method_types(&mut registry);
    let mut sources = SourceMap::new();
    let ok_view = parse_template(
        &mut sources,
        "ok",
        "{{ post.heading() }}|{{ post.excerpt(4) }}|{{ post.title }}",
    );
    let bad_view = parse_template(&mut sources, "bad", "{{ post.excerpt('nope') }}");
    let mut checker = Checker::new(&registry, &sources, &());
    env.configure_checker(&mut checker);
    let scope = checker.scope(shape);
    assert_eq!(
        error_codes(&checker.check(&ok_view, &scope)),
        Vec::<&str>::new()
    );
    assert_eq!(
        error_codes(&checker.check(&bad_view, &scope)),
        vec!["argument-type"]
    );
}

#[derive(Debug)]
struct CustomAnyObject {
    inner: NativeCounter,
}

impl Object<'static> for CustomAnyObject {
    fn type_name(&self) -> &'static str {
        "custom-any-wrapper"
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(&self.inner)
    }
}

#[test]
fn call_native_method_downcasts_custom_object_via_as_any() {
    let env = Environment::builder(MemoryLoader::new())
        .methods([NativeCounter::OXBLADE_METHODS])
        .build();
    let calls = Rc::new(Cell::new(0));
    let data = ValueMap::from([(
        "obj".into(),
        Value::object(CustomAnyObject {
            inner: NativeCounter {
                base: 30,
                calls: Rc::clone(&calls),
            },
        }),
    )]);
    assert_eq!(env.render_str("{{ obj.total(12) }}", data).unwrap(), "42");
    assert_eq!(calls.get(), 1);
    assert_eq!(NativeCounter::METHODS, &["total"]);
}
