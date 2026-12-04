#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_main};
use minijinja::{AutoEscape, Environment as JinjaEnv, Value as JinjaValue};
use oxblade::{
    engine::Environment as BladeEnv,
    error::Result,
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};
use serde::Serialize;

const ROWS: usize = 1_000;
const BLADE_ROWS: &str = "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach";
const JINJA_ROWS: &str = "{% for row in rows %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}";

struct Scenario {
    name: &'static str,
    blade: &'static str,
    jinja: &'static str,
    blade_deps: &'static [(&'static str, &'static str)],
    jinja_deps: &'static [(&'static str, &'static str)],
    input: Input,
}

#[derive(Clone, Copy)]
enum Input {
    Empty,
    Heading,
    Rows,
    Model,
}

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "plain",
        blade: "<!doctype html><main><h1>Cities</h1><p>Browse the directory.</p></main>",
        jinja: "<!doctype html><main><h1>Cities</h1><p>Browse the directory.</p></main>",
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Empty,
    },
    Scenario {
        name: "interpolation",
        blade: "<h1>{{ title }}</h1><p>{{ subtitle }}</p>",
        jinja: "<h1>{{ title }}</h1><p>{{ subtitle }}</p>",
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Heading,
    },
    Scenario {
        name: "conditionals",
        blade: "<header>@if(active)<h1>{{ title }}</h1>@else<h1>Inactive</h1>@endif</header><aside>@if(archived)<p>Archived</p>@else<p>{{ subtitle }}</p>@endif</aside>",
        jinja: "<header>{% if active %}<h1>{{ title }}</h1>{% else %}<h1>Inactive</h1>{% endif %}</header><aside>{% if archived %}<p>Archived</p>{% else %}<p>{{ subtitle }}</p>{% endif %}</aside>",
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Heading,
    },
    Scenario {
        name: "loop",
        blade: BLADE_ROWS,
        jinja: JINJA_ROWS,
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Rows,
    },
    Scenario {
        name: "includes",
        blade: "@foreach(row in rows)@include('row')@endforeach",
        jinja: "{% for row in rows %}{% include 'row' %}{% endfor %}",
        blade_deps: &[("row", "<li>{{ row.name }}:{{ row.rank }}</li>")],
        jinja_deps: &[("row", "<li>{{ row.name }}:{{ row.rank }}</li>")],
        input: Input::Rows,
    },
    Scenario {
        name: "layout",
        blade: "@extends('frame')@section('title'){{ title }}@endsection\n@section('content')<p>{{ subtitle }}</p>@endsection",
        jinja: "{% extends 'frame' %}{% block title %}{{ title }}{% endblock %}{% block content %}<p>{{ subtitle }}</p>{% endblock %}",
        blade_deps: &[(
            "frame",
            "<title>@yield('title')</title><main>@yield('content')</main>",
        )],
        jinja_deps: &[(
            "frame",
            "<title>{% block title %}{% endblock %}</title><main>{% block content %}{% endblock %}</main>",
        )],
        input: Input::Heading,
    },
    Scenario {
        name: "components",
        blade: r#"@foreach(row in rows)<x-row :name="row.name" :rank="row.rank" />@endforeach"#,
        jinja: "{% from 'row' import item %}{% for row in rows %}{{ item(row.name, row.rank) }}{% endfor %}",
        blade_deps: &[(
            "components.row",
            "@props(name: String, rank: i64)<li>{{ name }}:{{ rank }}</li>",
        )],
        jinja_deps: &[(
            "row",
            "{% macro item(name, rank) %}<li>{{ name }}:{{ rank }}</li>{% endmacro %}",
        )],
        input: Input::Rows,
    },
    Scenario {
        name: "named_slots",
        blade: r#"@foreach(row in rows)<x-panel :rank="row.rank"><x-slot:heading><h2>{{ row.name }}</h2></x-slot:heading><p>{{ row.group }}</p></x-panel>@endforeach"#,
        jinja: "{% from 'panel' import panel %}{% for row in rows %}{% set heading %}<h2>{{ row.name }}</h2>{% endset %}{% call panel(row.rank, heading) %}<p>{{ row.group }}</p>{% endcall %}{% endfor %}",
        blade_deps: &[(
            "components.panel",
            r#"@props(rank: i64)<article data-rank="{{ rank }}">{{ heading }}{{ slot }}</article>"#,
        )],
        jinja_deps: &[(
            "panel",
            r#"{% macro panel(rank, heading) %}<article data-rank="{{ rank }}">{{ heading }}{{ caller() }}</article>{% endmacro %}"#,
        )],
        input: Input::Rows,
    },
    Scenario {
        name: "collections",
        blade: "@foreach((group, items) in rows.filter(|r| r.active).sort_by('rank').group_by('group'))<section><h2>{{ group }}</h2>@foreach(row in items)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach</section>@endforeach",
        jinja: "{% for group, items in rows|selectattr('active')|sort(attribute='rank')|groupby('group', case_sensitive=true) %}<section><h2>{{ group }}</h2>{% for row in items %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}</section>{% endfor %}",
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Rows,
    },
    Scenario {
        name: "struct_to_html",
        blade: BLADE_ROWS,
        jinja: JINJA_ROWS,
        blade_deps: &[],
        jinja_deps: &[],
        input: Input::Model,
    },
];

#[derive(Serialize)]
struct Page {
    rows: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
    name: String,
    rank: usize,
    group: String,
    active: bool,
}

impl Page {
    fn new() -> Self {
        Self {
            rows: (0..ROWS)
                .rev()
                .map(|rank| Row {
                    name: format!("City <{rank}> & region"),
                    rank,
                    group: format!("Zone {}", rank / 100),
                    active: rank % 4 != 0,
                })
                .collect(),
        }
    }
}

struct InMemory(Vec<(&'static str, Source)>);

impl Loader for InMemory {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, source)| source.clone())
            .ok_or_else(|| missing_view(name))
    }
}

impl Scenario {
    fn blade(&self) -> BladeEnv<InMemory> {
        let sources = std::iter::once(("main", self.blade))
            .chain(self.blade_deps.iter().copied())
            .map(|(name, body)| (name, Source::new(name, body)))
            .collect();
        BladeEnv::builder(InMemory(sources)).build()
    }

    fn jinja(&self) -> JinjaEnv<'static> {
        let mut env = JinjaEnv::new();
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        let sources = std::iter::once(("main", self.jinja))
            .chain(self.jinja_deps.iter().copied())
            .collect::<std::collections::HashMap<_, _>>();
        env.set_loader(move |name| Ok(sources.get(name).map(|body| (*body).to_owned())));
        env
    }

    fn json(&self, page: &Page) -> serde_json::Value {
        match self.input {
            Input::Empty => serde_json::json!({}),
            Input::Heading => serde_json::json!({
                "title": "Cities & regions", "subtitle": "Browse <all> cities",
                "active": true, "archived": false,
            }),
            Input::Rows | Input::Model => serde_json::to_value(page).unwrap(),
        }
    }

    fn blade_html(&self, env: &BladeEnv<InMemory>, data: &ValueMap<'_>, page: &Page) -> String {
        if matches!(self.input, Input::Model) {
            let json = self.json(black_box(page));
            env.render("main", blade_data(&json)).unwrap()
        } else {
            env.render("main", black_box(data).clone()).unwrap()
        }
    }

    fn jinja_html(&self, env: &JinjaEnv<'_>, data: &JinjaValue, page: &Page) -> String {
        let context = if matches!(self.input, Input::Model) {
            let json = self.json(black_box(page));
            JinjaValue::from_serialize(json)
        } else {
            black_box(data).clone()
        };
        env.get_template("main").unwrap().render(context).unwrap()
    }
}

fn blade_data(json: &serde_json::Value) -> ValueMap<'_> {
    json.as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect()
}

fn benchmark(c: &mut Criterion) {
    let page = Page::new();
    for scenario in SCENARIOS {
        let json = scenario.json(&page);
        let blade_data = blade_data(&json);
        let jinja_data = JinjaValue::from_serialize(&json);
        let blade = scenario.blade();
        let jinja = scenario.jinja();

        let blade_html = scenario.blade_html(&blade, &blade_data, &page);
        let jinja_html = scenario.jinja_html(&jinja, &jinja_data, &page);
        let mismatch = blade_html
            .bytes()
            .zip(jinja_html.bytes())
            .position(|(blade, jinja)| blade != jinja);
        assert!(
            mismatch.is_none() && blade_html.len() == jinja_html.len(),
            "{} differs at byte {} ({} oxblade bytes, {} MiniJinja bytes)",
            scenario.name,
            mismatch.unwrap_or(blade_html.len().min(jinja_html.len())),
            blade_html.len(),
            jinja_html.len(),
        );
        let expected_rows = match scenario.name {
            "loop" | "includes" | "components" | "struct_to_html" => Some(("<li>", ROWS)),
            "named_slots" => Some(("<article ", ROWS)),
            "collections" => Some(("<li>", ROWS * 3 / 4)),
            _ => None,
        };
        if let Some((tag, count)) = expected_rows {
            assert_eq!(blade_html.matches(tag).count(), count, "{}", scenario.name);
        } else {
            assert!(!blade_html.is_empty(), "{} rendered nothing", scenario.name);
        }

        let mut group = c.benchmark_group(scenario.name);
        group.bench_function("warm/oxblade", |b| {
            b.iter(|| drop(black_box(scenario.blade_html(&blade, &blade_data, &page))));
        });
        group.bench_function("warm/minijinja", |b| {
            b.iter(|| drop(black_box(scenario.jinja_html(&jinja, &jinja_data, &page))));
        });
        group.bench_function("cold/oxblade", |b| {
            b.iter_batched_ref(
                || scenario.blade(),
                |env| drop(black_box(scenario.blade_html(env, &blade_data, &page))),
                BatchSize::SmallInput,
            );
        });
        group.bench_function("cold/minijinja", |b| {
            b.iter_batched_ref(
                || scenario.jinja(),
                |env| drop(black_box(scenario.jinja_html(env, &jinja_data, &page))),
                BatchSize::SmallInput,
            );
        });
        group.finish();
    }
}

#[cfg(feature = "profile")]
#[derive(Default)]
struct Flamegraph(Option<pprof::ProfilerGuard<'static>>);

#[cfg(feature = "profile")]
impl criterion::profiler::Profiler for Flamegraph {
    fn start_profiling(&mut self, _: &str, _: &std::path::Path) {
        self.0 = Some(
            pprof::ProfilerGuardBuilder::default()
                .frequency(999)
                .blocklist(&["libc", "libgcc_s", "libpthread", "linux-vdso"])
                .build()
                .unwrap(),
        );
    }

    fn stop_profiling(&mut self, _: &str, directory: &std::path::Path) {
        std::fs::create_dir_all(directory).unwrap();
        let guard = self.0.take().unwrap();
        let report = guard.report().build().unwrap();
        report
            .flamegraph(std::fs::File::create(directory.join("flamegraph.svg")).unwrap())
            .unwrap();
        std::fs::write(directory.join("stacks.txt"), format!("{report:?}")).unwrap();
    }
}

fn comparison() {
    let criterion = Criterion::default();
    #[cfg(feature = "profile")]
    let criterion = criterion.with_profiler(Flamegraph::default());
    benchmark(&mut criterion.configure_from_args());
}

criterion_main!(comparison);
