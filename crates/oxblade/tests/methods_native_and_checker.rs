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

#[derive(Serialize, Deserialize, Shape)]
struct CityFilter {
    #[serde(alias = "cat")]
    category: String,
}

#[derive(Serialize, Deserialize, Shape)]
struct OtherWithSameLabel {
    id: i64,
}

#[oxblade::methods]
impl OtherWithSameLabel {
    pub fn label(&self) -> String {
        format!("other:{}", self.id)
    }

    pub fn total(&self, bonus: i64) -> i64 {
        self.id + bonus
    }
}

#[derive(Serialize, Deserialize, Shape)]
struct RichCity {
    name: String,
}

#[oxblade::methods]
impl RichCity {
    pub fn filter(&self, filter: CityFilter) -> String {
        format!("{}:{}", self.name, filter.category)
    }

    pub fn opt(&self, limit: Option<i64>) -> i64 {
        limit.unwrap_or(0)
    }

    pub fn destination(&self) -> LinkedDestination {
        LinkedDestination {
            slug: self.name.to_lowercase(),
        }
    }

    pub fn native_counter(&self) -> NativeCounter {
        NativeCounter {
            base: 100,
            calls: Rc::new(Cell::new(0)),
        }
    }

    pub fn accept_dest(&self, dest: LinkedDestination) -> String {
        dest.slug
    }
}

#[allow(dead_code)]
#[derive(Shape)]
struct RichCityPage {
    city: RichCity,
}

#[derive(Debug)]
struct MatchingTypeNameObject {
    inner: NativeCounter,
}

impl Object<'static> for MatchingTypeNameObject {
    fn type_name(&self) -> &'static str {
        std::any::type_name::<NativeCounter>()
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(&self.inner)
    }
}

#[derive(Serialize)]
struct EmptyStruct {}

#[oxblade::methods(native)]
impl EmptyStruct {
    pub fn tag(&self) -> &'static str {
        "empty"
    }
}

#[derive(Serialize)]
struct HtmlPost<'a> {
    title: &'a str,
    markup: Html,
}

#[oxblade::methods]
impl HtmlPost<'_> {
    pub fn len(&self) -> usize {
        self.title.len()
    }
}

struct FailingSerialize;

impl Serialize for FailingSerialize {
    fn serialize<S: serde::Serializer>(
        &self,
        _serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("intentional projection failure"))
    }
}

#[oxblade::methods(native)]
impl FailingSerialize {
    pub fn ok(&self) -> &'static str {
        "direct-ok"
    }
}

trait HasAssoc {
    type Id;
}

struct AssocReceiver;

impl HasAssoc for AssocReceiver {
    type Id = i64;
}

#[oxblade::methods(native)]
impl AssocReceiver {
    pub fn id(&self, x: <Self as HasAssoc>::Id) -> i64 {
        x
    }

    pub fn self_assoc_fallback(&self) -> Option<<Self as HasAssoc>::Id> {
        Some(7)
    }
}

impl AssocReceiver {
    #[allow(dead_code)]
    const _CHECK_PUBLIC_REEXPORTS: fn(&Self) -> Value<'_> = oxblade::extend::borrowed_methods;
}

#[test]
fn review_regressions_chaining_projection_direction_arity_and_as_any() {
    use oxblade::extend::{
        borrowed_receiver as ext_borrowed_receiver, owned_receiver as ext_owned_receiver,
    };

    // 1. Named struct parameter uses Direction::Deserialize (including #[serde(alias)]),
    //    and trailing Option<T> requires exact arity in blade:check.
    let env = Environment::builder(MemoryLoader::new())
        .methods([
            RichCity::OXBLADE_METHODS,
            LinkedDestination::OXBLADE_METHODS,
            OtherWithSameLabel::OXBLADE_METHODS,
            NativeCounter::OXBLADE_METHODS,
        ])
        .build();

    let mut registry = TypeRegistry::default();
    let page_shape = RichCityPage::serialize_shape(&mut registry);
    env.register_method_types(&mut registry);
    let mut sources = SourceMap::new();
    let ok_view = parse_template(
        &mut sources,
        "ok",
        "{{ city.filter({ category: 'food' }) }}|{{ city.filter({ cat: 'arts' }) }}|{{ city.opt(None) }}|{{ city.opt(5) }}",
    );
    let bad_view = parse_template(
        &mut sources,
        "bad",
        "{{ city.filter({ category: 123 }) }}|{{ city.opt() }}",
    );
    let mut checker = Checker::new(&registry, &sources, &());
    env.configure_checker(&mut checker);
    let scope = checker.scope(page_shape);
    assert_eq!(
        error_codes(&checker.check(&ok_view, &scope)),
        Vec::<&str>::new()
    );
    assert_eq!(
        error_codes(&checker.check(&bad_view, &scope)),
        vec!["argument-type", "argument-count"]
    );

    // 2. Runtime method chaining works unambiguously even when another type defines `label`,
    //    and works when returning a native-only receiver without Serialize.
    let city = RichCity {
        name: "Ghent".into(),
    };
    let dest = LinkedDestination {
        slug: "bruges".into(),
    };
    let data = ValueMap::from([
        ("city".into(), ext_borrowed_receiver(&city)),
        ("dest".into(), ext_borrowed_receiver(&dest)),
    ]);
    assert_eq!(
        env.render_str(
            "{{ city.destination().label() }}|{{ city.native_counter().total(5) }}|{{ city.accept_dest(dest) }}",
            data
        )
        .unwrap(),
        "dest:ghent|105|bruges"
    );

    // 3. Empty struct encodes as `{}` (JsonKind::Object, not `[]`) and Html field keeps provenance.
    let empty = EmptyStruct {};
    let html_post = HtmlPost {
        title: "hi",
        markup: Html::new("<em>safe</em>"),
    };
    let proj_data = ValueMap::from([
        ("empty".into(), ext_borrowed_receiver(&empty)),
        ("post".into(), ext_owned_receiver(html_post)),
    ]);
    assert_eq!(
        env.render_str(
            "@json(empty)|{{ empty.tag() }}|{!! post.markup !!}|{{ post.len() }}",
            proj_data
        )
        .unwrap(),
        "{}|empty|<em>safe</em>|2"
    );

    // 4. Projection errors are NOT swallowed in field(), isset(), @json(), or @js().
    let failing = FailingSerialize;
    assert_eq!(
        env.render_str(
            "{{ f.ok() }}",
            ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))])
        )
        .unwrap(),
        "direct-ok"
    );
    // Non-throwing @json produces PHP's empty error output rather than `"null"`.
    assert_eq!(
        env.render_str(
            "@json(f)",
            ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))])
        )
        .unwrap(),
        ""
    );
    for tpl in [
        "{{ f.title }}",
        "@isset(f.title)yes@endisset",
        "@json(f, ['throw_on_error'])",
        "@js(f)",
    ] {
        let err = env
            .render_str(
                tpl,
                ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))]),
            )
            .unwrap_err();
        assert!(
            !err.to_string().contains("has no field")
                && !err.to_string().contains("cannot iterate"),
            "template `{tpl}` produced unexpected error: {err}"
        );
    }

    // 5. Custom Object whose type_name() matches NativeCounter dispatches unambiguously
    //    even when OtherWithSameLabel also defines `total`.
    let calls = Rc::new(Cell::new(0));
    let obj_data = ValueMap::from([(
        "obj".into(),
        Value::object(MatchingTypeNameObject {
            inner: NativeCounter {
                base: 50,
                calls: Rc::clone(&calls),
            },
        }),
    )]);
    assert_eq!(
        env.render_str("{{ obj.total(7) }}", obj_data).unwrap(),
        "57"
    );
    assert_eq!(calls.get(), 1);

    // 6. finalize_method_result enforces depth/bag checks even when limits.work is None.
    struct DeepReturn;
    impl MethodInvoke for DeepReturn {
        const METHODS: &'static [&'static str] = &["deep"];
        fn invoke<'a>(&self, _name: &str, _args: &[Value<'a>]) -> Result<Value<'a>> {
            let mut val = Value::Int(1);
            for _ in 0..140 {
                val = Value::List(vec![val]);
            }
            Ok(val)
        }
    }
    let deep = oxblade::extend::owned_methods(DeepReturn);
    let err = oxblade::library::method("deep", &deep, Vec::new())
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, oxblade::error::ErrorKind::Limit);

    // 7. Failing receivers inside PhpCollection handles and nested objects propagate errors
    //    (instead of silently encoding as `[null]` or misreporting as `Depth`), while a
    //    non-empty PhpCollection child inside a custom Object does not spuriously trip
    //    `ExpansionLimit` during owned JSON snapshotting.
    assert_eq!(
        env.render_str(
            "@json(php::collect([f]))",
            ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))])
        )
        .unwrap(),
        ""
    );
    for tpl in [
        "@json(php::collect([f]), ['throw_on_error'])",
        "@js(php::collect([f]))",
    ] {
        let err = env
            .render_str(
                tpl,
                ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))]),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("JSON"),
            "template `{tpl}` did not surface JSON error: {err}"
        );
    }
    // At max depth (1), a scalar Serialize failure on a child reports Serialize, not Depth.
    let err = env
        .render_str(
            "@json([f], ['throw_on_error'], 1)",
            ValueMap::from([("f".into(), ext_borrowed_receiver(&failing))]),
        )
        .unwrap_err();
    assert_ne!(
        err.kind,
        oxblade::error::ErrorKind::Limit,
        "scalar Serialize failure at max_depth was misreported as Depth: {err}"
    );
    assert!(
        err.to_string().contains("JSON"),
        "expected JSON serialize error, got: {err}"
    );

    #[derive(Debug)]
    struct ObjectWithCollectionChild {
        child: Value<'static>,
    }
    impl Object<'static> for ObjectWithCollectionChild {
        fn type_name(&self) -> &'static str {
            "object-with-collection-child"
        }
        fn json_kind(&self) -> oxblade::encode::JsonKind<'_> {
            use oxblade::encode::{ArrayKey, JsonKind, JsonValue};
            JsonKind::Object(Box::new(std::iter::once((
                ArrayKey::from("items"),
                &self.child as &dyn JsonValue,
            ))))
        }
    }
    let collection = oxblade::library::function(
        "php::collect",
        vec![oxblade::library::Arg::Value(Value::List(vec![
            Value::Int(1),
            Value::Int(2),
        ]))],
    )
    .unwrap()
    .unwrap();
    let wrapper = Value::object(ObjectWithCollectionChild { child: collection });
    assert_eq!(
        env.render_str(
            "@json(php::collect([w]), ['throw_on_error'])",
            ValueMap::from([("w".into(), wrapper)])
        )
        .unwrap(),
        r#"[{"items":[1,2]}]"#
    );

    // 8. Depth-limit projection errors preserve ErrorKind::Limit through decode::from_value.
    struct DeepSerialize(usize);
    impl Serialize for DeepSerialize {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> std::result::Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq as _;
            if self.0 == 0 {
                serializer.serialize_i64(1)
            } else {
                let mut seq = serializer.serialize_seq(Some(1))?;
                seq.serialize_element(&Self(self.0 - 1))?;
                seq.end()
            }
        }
    }
    #[oxblade::methods(native)]
    impl DeepSerialize {
        pub fn depth(&self) -> usize {
            self.0
        }
    }
    struct JsonConsumer;
    #[oxblade::methods(native)]
    impl JsonConsumer {
        pub fn take(&self, value: serde_json::Value) -> String {
            value.to_string()
        }
    }
    let decode_env = Environment::builder(MemoryLoader::new())
        .methods([JsonConsumer::OXBLADE_METHODS])
        .build();
    let deep_receiver = DeepSerialize(140);
    let consumer = JsonConsumer;
    let err = decode_env
        .render_str(
            "{{ c.take(d) }}",
            ValueMap::from([
                ("c".into(), oxblade::extend::borrowed_methods(&consumer)),
                ("d".into(), ext_borrowed_receiver(&deep_receiver)),
            ]),
        )
        .unwrap_err();
    assert_eq!(
        err.kind,
        oxblade::error::ErrorKind::Limit,
        "expected ErrorKind::Limit for deep projected receiver, got: {err}"
    );
}
