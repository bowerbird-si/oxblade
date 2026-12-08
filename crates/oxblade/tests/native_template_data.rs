#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    marker::PhantomData,
    rc::Rc,
    sync::Arc,
};

use indexmap::IndexMap;
use oxblade::{
    Html, TemplateData, Text,
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
    value::{Value, ValueMap},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, TemplateData)]
struct Row {
    name: String,
    rank: usize,
}

#[derive(Serialize, TemplateData)]
struct Page {
    title: String,
    rows: Vec<Row>,
}

#[test]
fn render_data_matches_render_json_on_1000_row_loop_and_direct_indexing() {
    let page = Page {
        title: "Cities & <regions>".into(),
        rows: (0..1_000)
            .rev()
            .map(|rank| Row {
                name: format!("City <{rank}> & region"),
                rank,
            })
            .collect(),
    };
    let template = "\
<h1>{{ title }}</h1>
<ul>
@for(row in rows)
  <li>{{ row.name }}:{{ row.rank }}</li>
@endfor
</ul>
<p>{{ rows[0].name }}|{{ rows[999]['rank'] }}|{{ rows.len() }}|{{ rows.first().rank }}|{{ rows.last().rank }}</p>";

    let env = Environment::builder(MemoryLoader::new().view("main", template)).build();
    let json = serde_json::to_value(&page).unwrap();

    let via_json = env.render_json("main", &json).unwrap();
    let via_native = env.render_data("main", &page).unwrap();
    assert_eq!(via_native, via_json);
    assert!(via_native.contains("<li>City &lt;0&gt; &amp; region:0</li>"));
    assert!(via_native.contains("<p>City &lt;999&gt; &amp; region|0|1000|999|0</p>"));
}

#[derive(TemplateData)]
struct BorrowedPost<'a> {
    title: &'a str,
    markup: Html,
    subtitle: Text,
    summary: Option<&'a str>,
    tags: &'a [&'a str],
    meta: BTreeMap<&'a str, i64>,
    ordered: IndexMap<&'a str, &'a str>,
    queue: VecDeque<i32>,
    pair: (&'a str, u64),
    note: Cow<'a, str>,
    boxed: Box<str>,
    shared: Arc<str>,
    local: Rc<str>,
}

#[oxblade::methods(native)]
impl<'a> BorrowedPost<'a> {
    pub fn excerpt(&self, chars: usize) -> String {
        self.title.chars().take(chars).collect()
    }
}

#[test]
fn borrowed_lifetimes_html_provenance_containers_and_native_methods() {
    let tags = ["rust", "blade"];
    let mut meta = BTreeMap::new();
    meta.insert("views", 42);
    meta.insert("likes", 7);
    let mut ordered = IndexMap::new();
    ordered.insert("first", "one");
    ordered.insert("second", "two");
    let queue = VecDeque::from([10, 20, 30]);

    let post = BorrowedPost {
        title: "Zero-Copy <Blade>",
        markup: Html::new("<em>trusted</em>"),
        subtitle: Text::Int(2026),
        summary: None,
        tags: &tags,
        meta,
        ordered,
        queue,
        pair: ("k", 99),
        note: Cow::Borrowed("cow-text"),
        boxed: Box::from("box-text"),
        shared: Arc::from("arc-text"),
        local: Rc::from("rc-text"),
    };

    let tpl = "\
{{ title }}|{!! markup !!}|{{ subtitle }}|@isset(summary)[yes]@else[no]@endisset|\
{{ tags.join(',') }}|{{ meta.views }}|{{ ordered.first }}|{{ queue[1] }}|\
{{ pair[0] }}={{ pair[1] }}|{{ note }}|{{ boxed }}|{{ shared }}|{{ local }}|\
{{ self_post.excerpt(9) }}";

    let env = Environment::builder(MemoryLoader::new().view("post", tpl)).build();
    let mut map = Value::borrowed_map(&post).unwrap();
    map.insert("self_post".into(), Value::borrowed(&post));
    let rendered = env.render("post", map).unwrap();
    assert_eq!(
        rendered,
        "Zero-Copy &lt;Blade&gt;|<em>trusted</em>|2026|[no]|rust,blade|42|one|20|k=99|cow-text|box-text|arc-text|rc-text|Zero-Copy"
    );
}

#[derive(Serialize, Deserialize, TemplateData)]
struct FlattenedMeta {
    author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge: Option<String>,
}

#[allow(dead_code)]
#[derive(Serialize, TemplateData)]
#[serde(rename_all = "camelCase")]
struct SerdeAttrModel<T> {
    first_name: String,
    #[serde(rename = "display_role")]
    role: String,
    #[serde(skip)]
    secret: String,
    #[serde(skip_serializing)]
    write_only: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    nickname: Option<String>,
    #[serde(flatten)]
    meta: FlattenedMeta,
    #[serde(flatten)]
    extra: Option<FlattenedMeta>,
    payload: T,
    #[serde(skip)]
    _marker: PhantomData<T>,
}

#[derive(Serialize, TemplateData)]
#[serde(transparent)]
struct TransparentRow(Row);

#[derive(Serialize, TemplateData)]
struct EmptyStruct {}

#[test]
fn serde_attributes_transparent_empty_json_and_equality() {
    let model = SerdeAttrModel {
        first_name: "Ada".into(),
        role: "admin".into(),
        secret: "hidden".into(),
        write_only: 9,
        nickname: None,
        meta: FlattenedMeta {
            author: "Lovelace".into(),
            badge: Some("gold".into()),
        },
        extra: None,
        payload: TransparentRow(Row {
            name: "Ghent".into(),
            rank: 1,
        }),
        _marker: PhantomData,
    };

    let tpl = "\
{{ firstName }}|{{ display_role }}|@isset(nickname)[yes]@else[no]@endisset|\
{{ author }}|{{ badge }}|{{ payload.name }}|{{ payload.rank }}|\
@json(payload, ['throw_on_error'])|@json(empty, ['throw_on_error'])|\
@if(payload == { name: 'Ghent', rank: 1 })[eq]@endif|\
@empty(empty)[empty]@endempty";

    let env = Environment::builder(MemoryLoader::new().view("attrs", tpl)).build();
    let mut map = Value::borrowed_map(&model).unwrap();
    let empty = EmptyStruct {};
    map.insert("empty".into(), Value::borrowed(&empty));
    let out = env.render("attrs", map).unwrap();
    assert_eq!(
        out,
        r#"Ada|admin|[no]|Lovelace|gold|Ghent|1|{"name":"Ghent","rank":1}|{}|[eq]|[empty]"#
    );

    // Skipped fields are not exposed and missing-field errors list visible fields.
    let err_env = Environment::builder(MemoryLoader::new().view("bad", "{{ m.secret }}")).build();
    let err = err_env
        .render(
            "bad",
            ValueMap::from([("m".into(), Value::borrowed(&model))]),
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("has no field `secret`"), "unexpected: {msg}");
    assert!(msg.contains("firstName"), "missing field list: {msg}");
    assert!(!msg.contains("secret;"), "leaked skipped field: {msg}");

    // Flattened Option::Some exposes its fields at root and nested access.
    let with_extra = SerdeAttrModel {
        first_name: "Grace".into(),
        role: "admiral".into(),
        secret: "hidden".into(),
        write_only: 1,
        nickname: Some("Hopper".into()),
        meta: FlattenedMeta {
            author: "COBOL".into(),
            badge: None,
        },
        extra: Some(FlattenedMeta {
            author: "Compiler".into(),
            badge: Some("platinum".into()),
        }),
        payload: TransparentRow(Row {
            name: "Antwerp".into(),
            rank: 2,
        }),
        _marker: PhantomData,
    };
    let extra_env = Environment::builder(
        MemoryLoader::new().view("extra", "{{ firstName }}|{{ nickname }}|{{ badge }}"),
    )
    .build();
    assert_eq!(
        extra_env.render_data("extra", &with_extra).unwrap(),
        "Grace|Hopper|platinum"
    );

    // Non-struct root returns a clear error.
    let scalar_err = env.render_data("attrs", &42_i64).unwrap_err();
    assert!(scalar_err.to_string().contains("struct or map"));
    let none_err = env
        .render_data("attrs", &Option::<EmptyStruct>::None)
        .unwrap_err();
    assert!(none_err.to_string().contains("struct or map"));
}

#[test]
fn collections_includes_data_get_json_and_component_decode_work_on_native_data() {
    #[derive(Serialize, Deserialize, TemplateData)]
    struct Item {
        name: String,
        score: i64,
        active: bool,
    }
    #[derive(Serialize, TemplateData)]
    struct Report {
        items: Vec<Item>,
        empty_items: Vec<Item>,
    }

    let report = Report {
        items: vec![
            Item {
                name: "Beta".into(),
                score: 20,
                active: true,
            },
            Item {
                name: "Alpha".into(),
                score: 30,
                active: false,
            },
            Item {
                name: "Gamma".into(),
                score: 10,
                active: true,
            },
        ],
        empty_items: Vec::new(),
    };

    let tpl = "\
{{ items.where('active', true).sort_by('score').pluck('name').join(',') }}|\
{{ php::data_get(self_report, 'items.*.name').join('/') }}|\
{{ php::data_get(self_report, 'items.{first}.name') }}|\
@empty(empty_items)[yes]@endempty|\
@include('row', items[0])|\
@json(items, ['throw_on_error'])";

    let env = Environment::builder(
        MemoryLoader::new()
            .view("report", tpl)
            .view("row", "{{ name }}#{{ score }}"),
    )
    .build();
    let mut map = Value::borrowed_map(&report).unwrap();
    map.insert("self_report".into(), Value::borrowed(&report));
    let out = env.render("report", map).unwrap();
    assert_eq!(
        out,
        r#"Gamma,Beta|Beta/Alpha/Gamma|Beta|[yes]|Beta#20|[{"name":"Beta","score":20,"active":true},{"name":"Alpha","score":30,"active":false},{"name":"Gamma","score":10,"active":true}]"#
    );

    // Passing a TemplateData struct to a registered method taking Deserialize works via decode.
    struct Consumer;
    #[oxblade::methods(native)]
    impl Consumer {
        pub fn read_item(&self, item: Item) -> String {
            format!("{}:{}", item.name, item.score)
        }
    }
    let consumer = Consumer;
    let m_env = Environment::builder(MemoryLoader::new().view("m", "{{ c.read_item(item) }}"))
        .methods([Consumer::OXBLADE_METHODS])
        .build();
    let item = &report.items[1];
    let rendered = m_env
        .render(
            "m",
            ValueMap::from([
                ("c".into(), oxblade::extend::borrowed_methods(&consumer)),
                ("item".into(), Value::borrowed(item)),
            ]),
        )
        .unwrap();
    assert_eq!(rendered, "Alpha:30");
}

#[test]
fn native_slice_enforces_expansion_and_iteration_limits() {
    let page = Page {
        title: "Limit".into(),
        rows: (0..20)
            .map(|rank| Row {
                name: format!("R{rank}"),
                rank,
            })
            .collect(),
    };
    let tpl = "@for(row in rows){{ row.name }}@endfor";

    let exp_env = Environment::builder(MemoryLoader::new().view("main", tpl))
        .options(Options::default().with_limits(Limits::default().with_expansion(10)))
        .build();
    assert_eq!(
        exp_env.render_data("main", &page).unwrap_err().kind,
        ErrorKind::Limit
    );

    let iter_env = Environment::builder(MemoryLoader::new().view("main", tpl))
        .options(Options::default().with_limits(Limits::default().with_iterations(5)))
        .build();
    assert_eq!(
        iter_env.render_data("main", &page).unwrap_err().kind,
        ErrorKind::Limit
    );

    // Recursive native structs respect @json depth limits cleanly.
    #[derive(TemplateData)]
    struct DeepNode {
        child: Option<Box<DeepNode>>,
    }
    let mut node = DeepNode { child: None };
    for _ in 0..40 {
        node = DeepNode {
            child: Some(Box::new(node)),
        };
    }
    let json_env = Environment::builder(
        MemoryLoader::new().view("deep", "@json(root, ['throw_on_error'], 8)"),
    )
    .build();
    let err = json_env
        .render(
            "deep",
            ValueMap::from([("root".into(), Value::borrowed(&node))]),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("depth"),
        "expected JSON depth error, got: {err}"
    );
}
