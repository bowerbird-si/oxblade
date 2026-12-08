#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use askama::Template as AskamaTemplate;
use criterion::{Criterion, criterion_group, criterion_main};
use minijinja::{
    AutoEscape, Environment as JinjaEnv, Value as JinjaValue, value::Serde as JinjaSerde,
};
use oxblade::{
    TemplateData,
    aot::CompiledTemplate as OxbladeCompiledTemplate,
    engine::Environment as BladeEnv,
    error::Result as BladeResult,
    loader::{Loader as BladeLoader, Source as BladeSource, missing_view},
    value::{Value as BladeValue, ValueMap as BladeMap},
};

oxblade::include_compiled_templates!();
use rustblade::{
    Map as RbMap, MemoryLoader as RbLoader, RenderRequest as RbRequest, RustBlade,
    Value as RbValue, to_value as rb_to_value,
};
use sailfish::TemplateSimple as SailfishTemplate;
use serde::Serialize;

const ROWS: usize = 1_000;
const TITLE: &str = "Cities & regions";
const SUBTITLE: &str = "Browse <all> cities";

#[derive(Serialize, TemplateData)]
struct Page {
    rows: Vec<Row>,
}

#[derive(Serialize, TemplateData)]
struct Row {
    name: String,
    rank: usize,
}

impl Page {
    fn new() -> Self {
        Self {
            rows: (0..ROWS)
                .rev()
                .map(|rank| Row {
                    name: format!("City <{rank}> & region"),
                    rank,
                })
                .collect(),
        }
    }
}

struct InMemory(Vec<(&'static str, BladeSource)>);

impl BladeLoader for InMemory {
    fn load(&self, name: &str) -> BladeResult<BladeSource> {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, source)| source.clone())
            .ok_or_else(|| missing_view(name))
    }
}

fn blade_env(templates: &[(&'static str, &'static str)]) -> BladeEnv<InMemory> {
    let sources = templates
        .iter()
        .map(|&(name, body)| (name, BladeSource::new(name, body)))
        .collect();
    BladeEnv::builder(InMemory(sources)).build()
}

fn jinja_env(templates: &[(&'static str, &'static str)]) -> JinjaEnv<'static> {
    let mut env = JinjaEnv::new();
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    let map: std::collections::HashMap<_, _> = templates.iter().copied().collect();
    env.set_loader(move |name| Ok(map.get(name).map(|body| (*body).to_owned())));
    env
}

fn rb_env(templates: &[(&'static str, &'static str)]) -> RustBlade {
    let mut loader = RbLoader::new();
    for &(name, body) in templates {
        loader = loader.with(name, body);
    }
    RustBlade::builder().loader(loader).build()
}

fn blade_data(json: &serde_json::Value) -> BladeMap<'_> {
    json.as_object()
        .map(|fields| {
            fields
                .iter()
                .map(|(k, v)| (k.clone(), BladeValue::Json(v)))
                .collect()
        })
        .unwrap_or_default()
}

fn rb_map<T: Serialize>(value: &T) -> RbMap {
    match rb_to_value(value).unwrap() {
        RbValue::Map(map) => (*map).clone(),
        other => panic!("expected rustblade map, got {other:?}"),
    }
}

fn normalize_askama_entities(html: &str) -> String {
    html.replace("&#38;", "&amp;")
        .replace("&#60;", "&lt;")
        .replace("&#62;", "&gt;")
}

// --- oxblade compiled (AOT) templates ---

struct OxbladePlain;
bind_template!(OxbladePlain => "plain");

struct OxbladeInterpolation<'a> {
    title: &'a str,
    subtitle: &'a str,
}
bind_template!(impl<'a> OxbladeInterpolation<'a> => "interpolation");

struct OxbladeConditionals<'a> {
    active: bool,
    archived: bool,
    title: &'a str,
    subtitle: &'a str,
}
bind_template!(impl<'a> OxbladeConditionals<'a> => "conditionals");

struct OxbladeLoop<'a> {
    rows: &'a [Row],
}
bind_template!(impl<'a> OxbladeLoop<'a> => "loop");

struct OxbladeIncludes<'a> {
    rows: &'a [Row],
}
bind_template!(impl<'a> OxbladeIncludes<'a> => "includes");

struct OxbladeLayout<'a> {
    title: &'a str,
    subtitle: &'a str,
}
bind_template!(impl<'a> OxbladeLayout<'a> => "layout");

struct OxbladeComponents<'a> {
    rows: &'a [Row],
}
bind_template!(impl<'a> OxbladeComponents<'a> => "components");

// --- Askama templates ---

#[derive(AskamaTemplate)]
#[template(path = "askama/plain.html")]
struct AskamaPlain;

#[derive(AskamaTemplate)]
#[template(path = "askama/interpolation.html")]
struct AskamaInterpolation<'a> {
    title: &'a str,
    subtitle: &'a str,
}

#[derive(AskamaTemplate)]
#[template(path = "askama/conditionals.html")]
struct AskamaConditionals<'a> {
    active: bool,
    archived: bool,
    title: &'a str,
    subtitle: &'a str,
}

#[derive(AskamaTemplate)]
#[template(path = "askama/loop.html")]
struct AskamaLoop<'a> {
    rows: &'a [Row],
}

#[derive(AskamaTemplate)]
#[template(path = "askama/includes.html")]
struct AskamaIncludes<'a> {
    rows: &'a [Row],
}

#[derive(AskamaTemplate)]
#[template(path = "askama/layout.html")]
struct AskamaLayout<'a> {
    title: &'a str,
    subtitle: &'a str,
}

#[derive(AskamaTemplate)]
#[template(path = "askama/components.html")]
struct AskamaComponents<'a> {
    rows: &'a [Row],
}

// --- Sailfish templates ---

#[derive(SailfishTemplate)]
#[template(path = "sailfish/plain.stpl")]
struct SailfishPlain;

#[derive(SailfishTemplate)]
#[template(path = "sailfish/interpolation.stpl")]
struct SailfishInterpolation<'a> {
    title: &'a str,
    subtitle: &'a str,
}

#[derive(SailfishTemplate)]
#[template(path = "sailfish/conditionals.stpl")]
struct SailfishConditionals<'a> {
    active: bool,
    archived: bool,
    title: &'a str,
    subtitle: &'a str,
}

#[derive(SailfishTemplate)]
#[template(path = "sailfish/loop.stpl")]
struct SailfishLoop<'a> {
    rows: &'a [Row],
}

#[derive(SailfishTemplate)]
#[template(path = "sailfish/includes.stpl")]
struct SailfishIncludes<'a> {
    rows: &'a [Row],
}

fn bench_plain(c: &mut Criterion) {
    let html = "<!doctype html><main><h1>Cities</h1><p>Browse the directory.</p></main>";
    let blade = blade_env(&[("main", html)]);
    let jinja = jinja_env(&[("main", html)]);
    let rb = rb_env(&[("main", html)]);

    let empty_json = serde_json::json!({});
    let empty_blade = blade_data(&empty_json);
    let empty_jinja = JinjaValue::from(JinjaSerde(&empty_json));
    let empty_rb = RbMap::new();

    let expected = blade.render("main", empty_blade.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(empty_jinja.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(empty_rb.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(rustblade::view!("plain"), expected);
    assert_eq!(OxbladePlain.render().unwrap(), expected);
    assert_eq!(AskamaPlain.render().unwrap(), expected);
    assert_eq!(SailfishPlain.render_once().unwrap(), expected);

    let mut group = c.benchmark_group("plain");
    group.bench_function("oxblade", |b| {
        b.iter(|| {
            black_box(
                blade
                    .render("main", black_box(&empty_blade).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| black_box(OxbladePlain.render().unwrap()))
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&empty_jinja).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&empty_rb).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| black_box(rustblade::view!("plain")))
    });
    group.bench_function("askama", |b| {
        b.iter(|| black_box(AskamaPlain.render().unwrap()))
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| black_box(SailfishPlain.render_once().unwrap()))
    });
    group.finish();
}

fn bench_interpolation(c: &mut Criterion) {
    let tpl = "<h1>{{ title }}</h1><p>{{ subtitle }}</p>";
    let blade = blade_env(&[("main", tpl)]);
    let jinja = jinja_env(&[("main", tpl)]);
    let rb = rb_env(&[("main", tpl)]);

    let json = serde_json::json!({ "title": TITLE, "subtitle": SUBTITLE });
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&json);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(
        rustblade::view!("interpolation", title = TITLE, subtitle = SUBTITLE),
        expected
    );
    assert_eq!(
        normalize_askama_entities(
            &AskamaInterpolation {
                title: TITLE,
                subtitle: SUBTITLE
            }
            .render()
            .unwrap()
        ),
        expected
    );
    assert_eq!(
        OxbladeInterpolation {
            title: TITLE,
            subtitle: SUBTITLE
        }
        .render()
        .unwrap(),
        expected
    );
    assert_eq!(
        SailfishInterpolation {
            title: TITLE,
            subtitle: SUBTITLE
        }
        .render_once()
        .unwrap(),
        expected
    );

    let mut group = c.benchmark_group("interpolation");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeInterpolation {
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| {
            black_box(rustblade::view!(
                "interpolation",
                title = black_box(TITLE),
                subtitle = black_box(SUBTITLE)
            ))
        })
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaInterpolation {
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| {
            black_box(
                SailfishInterpolation {
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render_once()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_conditionals(c: &mut Criterion) {
    let blade_tpl = "<header>@if(active)<h1>{{ title }}</h1>@else<h1>Inactive</h1>@endif</header><aside>@if(archived)<p>Archived</p>@else<p>{{ subtitle }}</p>@endif</aside>";
    let jinja_tpl = "<header>{% if active %}<h1>{{ title }}</h1>{% else %}<h1>Inactive</h1>{% endif %}</header><aside>{% if archived %}<p>Archived</p>{% else %}<p>{{ subtitle }}</p>{% endif %}</aside>";
    let blade = blade_env(&[("main", blade_tpl)]);
    let jinja = jinja_env(&[("main", jinja_tpl)]);
    let rb = rb_env(&[("main", blade_tpl)]);

    let json = serde_json::json!({
        "title": TITLE,
        "subtitle": SUBTITLE,
        "active": true,
        "archived": false,
    });
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&json);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(
        rustblade::view!(
            "conditionals",
            active = true,
            archived = false,
            title = TITLE,
            subtitle = SUBTITLE
        ),
        expected
    );
    assert_eq!(
        normalize_askama_entities(
            &AskamaConditionals {
                active: true,
                archived: false,
                title: TITLE,
                subtitle: SUBTITLE,
            }
            .render()
            .unwrap()
        ),
        expected
    );
    assert_eq!(
        OxbladeConditionals {
            active: true,
            archived: false,
            title: TITLE,
            subtitle: SUBTITLE,
        }
        .render()
        .unwrap(),
        expected
    );
    assert_eq!(
        SailfishConditionals {
            active: true,
            archived: false,
            title: TITLE,
            subtitle: SUBTITLE,
        }
        .render_once()
        .unwrap(),
        expected
    );

    let mut group = c.benchmark_group("conditionals");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeConditionals {
                    active: black_box(true),
                    archived: black_box(false),
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| {
            black_box(rustblade::view!(
                "conditionals",
                active = black_box(true),
                archived = black_box(false),
                title = black_box(TITLE),
                subtitle = black_box(SUBTITLE)
            ))
        })
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaConditionals {
                    active: black_box(true),
                    archived: black_box(false),
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| {
            black_box(
                SailfishConditionals {
                    active: black_box(true),
                    archived: black_box(false),
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render_once()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_loop_1000(c: &mut Criterion) {
    let page = Page::new();
    let json = serde_json::to_value(&page).unwrap();
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&page);

    let blade = blade_env(&[(
        "main",
        "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach",
    )]);
    let jinja = jinja_env(&[(
        "main",
        "{% for row in rows %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}",
    )]);
    let rb = rb_env(&[(
        "main",
        "@foreach(rows as row)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach",
    )]);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(rustblade::view!("loop", rows = &page.rows), expected);
    assert_eq!(
        normalize_askama_entities(&AskamaLoop { rows: &page.rows }.render().unwrap()),
        expected
    );
    assert_eq!(OxbladeLoop { rows: &page.rows }.render().unwrap(), expected);
    assert_eq!(
        SailfishLoop { rows: &page.rows }.render_once().unwrap(),
        expected
    );

    let mut group = c.benchmark_group("loop_1000");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeLoop {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| black_box(rustblade::view!("loop", rows = black_box(&page.rows))))
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaLoop {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| {
            black_box(
                SailfishLoop {
                    rows: black_box(&page.rows),
                }
                .render_once()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_includes_1000(c: &mut Criterion) {
    let page = Page::new();
    let json = serde_json::to_value(&page).unwrap();
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&page);

    let blade = blade_env(&[
        ("main", "@foreach(row in rows)@include('row')@endforeach"),
        ("row", "<li>{{ row.name }}:{{ row.rank }}</li>"),
    ]);
    let jinja = jinja_env(&[
        (
            "main",
            "{% for row in rows %}{% include 'row' %}{% endfor %}",
        ),
        ("row", "<li>{{ row.name }}:{{ row.rank }}</li>"),
    ]);
    let rb = rb_env(&[
        ("main", "@foreach(rows as row)@include('row')@endforeach"),
        ("row", "<li>{{ row.name }}:{{ row.rank }}</li>"),
    ]);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(rustblade::view!("includes", rows = &page.rows), expected);
    assert_eq!(
        normalize_askama_entities(&AskamaIncludes { rows: &page.rows }.render().unwrap()),
        expected
    );
    assert_eq!(
        OxbladeIncludes { rows: &page.rows }.render().unwrap(),
        expected
    );
    assert_eq!(
        SailfishIncludes { rows: &page.rows }.render_once().unwrap(),
        expected
    );

    let mut group = c.benchmark_group("includes_1000");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeIncludes {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| black_box(rustblade::view!("includes", rows = black_box(&page.rows))))
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaIncludes {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| {
            black_box(
                SailfishIncludes {
                    rows: black_box(&page.rows),
                }
                .render_once()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_layout(c: &mut Criterion) {
    let blade = blade_env(&[
        (
            "main",
            "@extends('frame')@section('title'){{ title }}@endsection\n@section('content')<p>{{ subtitle }}</p>@endsection",
        ),
        (
            "frame",
            "<title>@yield('title')</title><main>@yield('content')</main>",
        ),
    ]);
    let jinja = jinja_env(&[
        (
            "main",
            "{% extends 'frame' %}{% block title %}{{ title }}{% endblock %}{% block content %}<p>{{ subtitle }}</p>{% endblock %}",
        ),
        (
            "frame",
            "<title>{% block title %}{% endblock %}</title><main>{% block content %}{% endblock %}</main>",
        ),
    ]);
    let rb = rb_env(&[
        (
            "main",
            "@extends('frame')@section('title'){{ title }}@endsection\n@section('content')<p>{{ subtitle }}</p>@endsection",
        ),
        (
            "frame",
            "<title>@yield('title')</title><main>@yield('content')</main>",
        ),
    ]);

    let json = serde_json::json!({ "title": TITLE, "subtitle": SUBTITLE });
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&json);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(
        rustblade::view!("layout", title = TITLE, subtitle = SUBTITLE),
        expected
    );
    assert_eq!(
        OxbladeLayout {
            title: TITLE,
            subtitle: SUBTITLE
        }
        .render()
        .unwrap(),
        expected
    );
    assert_eq!(
        normalize_askama_entities(
            &AskamaLayout {
                title: TITLE,
                subtitle: SUBTITLE
            }
            .render()
            .unwrap()
        ),
        expected
    );

    let mut group = c.benchmark_group("layout");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeLayout {
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| {
            black_box(rustblade::view!(
                "layout",
                title = black_box(TITLE),
                subtitle = black_box(SUBTITLE)
            ))
        })
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaLayout {
                    title: black_box(TITLE),
                    subtitle: black_box(SUBTITLE),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_components_1000(c: &mut Criterion) {
    let page = Page::new();
    let json = serde_json::to_value(&page).unwrap();
    let bdata = blade_data(&json);
    let jval = JinjaValue::from(JinjaSerde(&json));
    let rval = rb_map(&page);

    let blade = blade_env(&[
        (
            "main",
            r#"@foreach(row in rows)<x-row :name="row.name" :rank="row.rank" />@endforeach"#,
        ),
        (
            "components.row",
            "@props(name: String, rank: i64)<li>{{ name }}:{{ rank }}</li>",
        ),
    ]);
    let jinja = jinja_env(&[
        (
            "main",
            "{% from 'row' import item %}{% for row in rows %}{{ item(row.name, row.rank) }}{% endfor %}",
        ),
        (
            "row",
            "{% macro item(name, rank) %}<li>{{ name }}:{{ rank }}</li>{% endmacro %}",
        ),
    ]);
    let rb = rb_env(&[
        (
            "main",
            r#"@foreach(rows as row)<x-row :name="row.name" :rank="row.rank" />@endforeach"#,
        ),
        (
            "components.row",
            "@props(['name', 'rank'])<li>{{ name }}:{{ rank }}</li>",
        ),
    ]);

    let expected = blade.render("main", bdata.clone()).unwrap();
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(jval.clone())
            .unwrap(),
        expected
    );
    assert_eq!(
        rb.render_with(RbRequest::view("main").data(rval.clone()))
            .unwrap(),
        expected
    );
    assert_eq!(rustblade::view!("components", rows = &page.rows), expected);
    assert_eq!(
        OxbladeComponents { rows: &page.rows }.render().unwrap(),
        expected
    );
    assert_eq!(
        normalize_askama_entities(&AskamaComponents { rows: &page.rows }.render().unwrap()),
        expected
    );

    let mut group = c.benchmark_group("components_1000");
    group.bench_function("oxblade", |b| {
        b.iter(|| black_box(blade.render("main", black_box(&bdata).clone()).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeComponents {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            black_box(
                jinja
                    .get_template("main")
                    .unwrap()
                    .render(black_box(&jval).clone())
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| {
            black_box(
                rb.render_with(RbRequest::view("main").data(black_box(&rval).clone()))
                    .unwrap(),
            )
        })
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| black_box(rustblade::view!("components", rows = black_box(&page.rows))))
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaComponents {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.finish();
}

fn bench_struct_to_html_1000(c: &mut Criterion) {
    let page = Page::new();
    let blade = blade_env(&[(
        "main",
        "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach",
    )]);
    let jinja = jinja_env(&[(
        "main",
        "{% for row in rows %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}",
    )]);
    let rb = rb_env(&[(
        "main",
        "@foreach(rows as row)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach",
    )]);

    let expected = {
        let json = serde_json::to_value(&page).unwrap();
        blade.render("main", blade_data(&json)).unwrap()
    };
    assert_eq!(blade.render_data("main", &page).unwrap(), expected);
    assert_eq!(
        jinja
            .get_template("main")
            .unwrap()
            .render(JinjaValue::from(JinjaSerde(&page)))
            .unwrap(),
        expected
    );
    assert_eq!(rb.render("main", &page).unwrap(), expected);
    assert_eq!(rustblade::view!("loop", rows = &page.rows), expected);
    assert_eq!(
        normalize_askama_entities(&AskamaLoop { rows: &page.rows }.render().unwrap()),
        expected
    );
    assert_eq!(OxbladeLoop { rows: &page.rows }.render().unwrap(), expected);
    assert_eq!(
        SailfishLoop { rows: &page.rows }.render_once().unwrap(),
        expected
    );

    let mut group = c.benchmark_group("struct_to_html_1000");
    group.bench_function("oxblade", |b| {
        b.iter(|| {
            let json = serde_json::to_value(black_box(&page)).unwrap();
            black_box(blade.render("main", blade_data(&json)).unwrap())
        })
    });
    group.bench_function("oxblade_native", |b| {
        b.iter(|| black_box(blade.render_data("main", black_box(&page)).unwrap()))
    });
    group.bench_function("oxblade_compiled", |b| {
        b.iter(|| {
            black_box(
                OxbladeLoop {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("minijinja", |b| {
        b.iter(|| {
            let data = JinjaValue::from(JinjaSerde(black_box(&page)));
            black_box(jinja.get_template("main").unwrap().render(data).unwrap())
        })
    });
    group.bench_function("rustblade_runtime", |b| {
        b.iter(|| black_box(rb.render("main", black_box(&page)).unwrap()))
    });
    group.bench_function("rustblade_compiled", |b| {
        b.iter(|| black_box(rustblade::view!("loop", rows = black_box(&page.rows))))
    });
    group.bench_function("askama", |b| {
        b.iter(|| {
            black_box(
                AskamaLoop {
                    rows: black_box(&page.rows),
                }
                .render()
                .unwrap(),
            )
        })
    });
    group.bench_function("sailfish", |b| {
        b.iter(|| {
            black_box(
                SailfishLoop {
                    rows: black_box(&page.rows),
                }
                .render_once()
                .unwrap(),
            )
        })
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_plain,
    bench_interpolation,
    bench_conditionals,
    bench_loop_1000,
    bench_includes_1000,
    bench_layout,
    bench_components_1000,
    bench_struct_to_html_1000,
);
criterion_main!(benches);
