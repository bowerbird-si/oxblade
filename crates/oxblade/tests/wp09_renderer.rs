#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    engine::{Environment, Limits, Options, RequestContext},
    error::{ErrorKind, Result},
    loader::{FilesystemLoader, Loader, Source, missing_view},
    value::{Value, ValueMap},
};

struct Views(&'static [(&'static str, &'static str)]);

impl Loader for Views {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|(_, text)| Source::new(name, *text))
            .ok_or_else(|| missing_view(name))
    }
}

#[test]
fn extends_after_the_body_and_groups_stack_pushes_by_depth() {
    let views = Views(&[
        (
            "main",
            "@extends(layout)\n@let(layout = 'layout')\n@push('s')A @endpush @include('row') @push('s')C @endpush\n@section('content')Child @parent @stop",
        ),
        ("row", "@push('s')B @endpush"),
        (
            "layout",
            "@section('content')Parent @stop<header>@stack('s')</header><main>@yield('content')</main>",
        ),
    ]);
    let engine = Environment::builder(views).build();
    assert_eq!(
        engine.render("main", ValueMap::new()).unwrap(),
        "<header>A C B </header><main>Child Parent  </main>"
    );
}

#[test]
fn render_scopes_fragments_and_php_trimming_work_through_nested_views() {
    let views = Views(&[
        (
            "main",
            "\n@let(mut n = 1)\n@fragment('body')\n<x-card> \t\u{a0}{{ n }}\u{a0} \n</x-card>\n@endfragment\n@while(n < 3) @code(n += 1;) @endwhile {{ n }}",
        ),
        ("components.card.index", "\r\n<div>{{ slot }}</div>\n"),
    ]);
    let engine = Environment::builder(views).build();
    let request = RequestContext::default();
    let render = |fragment| {
        engine
            .render_layers("main", [], &request, fragment)
            .unwrap()
    };
    assert_eq!(render(Some("body")), "<div>\u{a0}1\u{a0}</div>\n");
    assert_eq!(render(Some("missing")), render(None));
    assert!(render(None).ends_with('3'));
}

#[test]
fn raw_echoes_require_trust_and_nested_errors_include_the_call_chain() {
    let views = Views(&[
        ("main", "@include('partial')"),
        ("partial", "\n{!! title !!}"),
    ]);
    let engine = Environment::builder(views).build();
    let error = engine
        .render(
            "main",
            ValueMap::from([("title".into(), Value::string("<b>X</b>"))]),
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert_eq!(
        error
            .chain
            .iter()
            .map(|frame| frame.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "partial"]
    );
    assert!(error.message.contains("partial:2:"));
    assert_eq!(
        engine
            .render(
                "main",
                ValueMap::from([("title".into(), Value::html("<b>X</b>"))])
            )
            .unwrap(),
        "<b>X</b>"
    );
}

#[test]
fn invalid_formats_are_compile_errors_even_in_an_inactive_branch() {
    let views = Views(&[("main", "@if (false){{ format('{:x}', 4) }}@endif")]);
    let error = Environment::builder(views)
        .build()
        .render("main", ValueMap::new())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Compile);
    assert!(error.span.is_some());
}

#[test]
fn render_limits_apply_to_depth_output_iterations_and_expansion() {
    let engine = Environment::builder(Views(&[
        ("depth", "@include('depth')"),
        ("output", "123456789"),
        ("replace", "{{ 'xxx'.replace('x', '12345678') }}"),
        ("iterations", "@while(true) @endwhile"),
        (
            "expansion",
            "@foreach(i in 0..1000000000){{ i }}@endforeach",
        ),
    ]))
    .options(
        Options::default().with_limits(
            Limits::default()
                .with_depth(2)
                .with_iterations(3)
                .with_output(8)
                .with_expansion(4),
        ),
    )
    .build();
    for (name, reason) in [
        ("depth", "view render depth"),
        ("output", "render output"),
        ("replace", "render output"),
        ("iterations", "loop iteration"),
        ("expansion", "collection expansion"),
    ] {
        let error = engine.render(name, ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.contains(reason), "{error}");
    }
}

#[test]
fn filesystem_loader_resolves_package_views_and_rejects_traversal() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/cases/directives/component-namespace");
    let loader =
        FilesystemLoader::new(base.join("views")).namespace("fixture", base.join("views/packages"));
    assert!(
        loader
            .load("fixture::chip")
            .unwrap()
            .name
            .ends_with("/packages/chip.blade.html")
    );
    assert!(loader.load("../template").is_err());
    assert!(loader.load("/etc/passwd").is_err());
    assert!(loader.load("fixture::..package").is_err());
    assert!(loader.find("fixture::missing").unwrap().is_none());
}

#[test]
fn recursive_includes_stop_at_the_default_depth_without_panicking() {
    check_recursive_include_depth_limit();
}

// This stack budget is calibrated for the hosted CI target. The portable
// test above still checks the default thread stack.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn recursive_includes_fit_the_stock_stack_budget() {
    // Main needed 1,632 KiB for 64 nested views in an unoptimized build.
    // Leave 128 KiB for toolchain and platform variance.
    std::thread::Builder::new()
        .name("recursive-includes-small-stack".to_owned())
        .stack_size(1_760 * 1_024)
        .spawn(check_recursive_include_depth_limit)
        .unwrap()
        .join()
        .unwrap();
}

fn check_recursive_include_depth_limit() {
    let engine = Environment::builder(Views(&[(
        "recursive",
        "@if (true)@include('recursive')@endif",
    )]))
    .build();
    let error = engine.render("recursive", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("view render depth")
            || error.message.contains("render block nesting")
    );
}

#[test]
fn anonymous_components_pass_props_and_escape_bound_attributes() {
    let engine = Environment::builder(Views(&[
        ("main", r#"<x-pill :title="label" :data-label="label"> <x-slot:heading class="head">{{ label }}</x-slot:heading> Body </x-pill>"#),
        ("components.pill", r#"@props(title: String)<span {{ attributes({ class: 'pill' }) }} title="{{ title }}"><b {{ heading.attributes }}>{{ heading }}</b>{{ slot }}</span>"#),
    ])).build();
    let inputs = ValueMap::from([("label".into(), Value::string("<test>\""))]);
    assert_eq!(
        engine.render("main", inputs).unwrap(),
        r#"<span class="pill" data-label="&lt;test&gt;&quot;" title="&lt;test&gt;&quot;"><b class="head">&lt;test&gt;&quot;</b>Body</span>"#
    );
}
