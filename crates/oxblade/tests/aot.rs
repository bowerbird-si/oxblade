//! Unit and security tests for ahead-of-time Blade compilation (`oxblade::aot`).

use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use oxblade::{
    aot::{
        AotBudget, Builder, compile_views,
        rt::{AotAttributes, AotSlot, write_css_directive},
    },
    engine::Limits,
    error::ErrorKind,
    shape::Html,
};

fn views(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "oxblade-aot-test-{label}-{}-{nanos}",
        std::process::id()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn compile_views_is_deterministic() {
    let map = views(&[
        ("layouts.app", "<html>@yield('body')</html>"),
        (
            "home",
            "@extends('layouts.app')@section('body')<h1>{{ title }}</h1>@endsection",
        ),
        (
            "components.badge",
            "@props(kind = 'info')<span {{ attributes.merge({ 'class': 'badge' }) }}>{{ slot }}</span>",
        ),
        ("card", "<x-badge class=\"hi\">{{ label }}</x-badge>"),
    ]);
    let first = compile_views(&map);
    let second = compile_views(&map);
    assert!(first.is_ok(), "expected compile success: {first:?}");
    assert_eq!(first.ok(), second.ok());
}

#[test]
fn rejects_reserved_oxblade_prefix_identifiers() {
    let cases = [
        ("var", "{{ __oxblade_out }}"),
        ("let_stmt", "@let(__oxblade_budget = 1)ok"),
        (
            "foreach_var",
            "@foreach(__oxblade_item in items) x @endforeach",
        ),
        ("field", "{{ user.__oxblade_secret }}"),
        ("include_key", "@include('p', { '__oxblade_x': 1 })"),
        ("each_var", "@each('p', items, '__oxblade_x')"),
    ];
    for (name, tpl) in cases {
        let map = views(&[("main", tpl), ("p", "ok")]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "case `{name}` should be rejected");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile, "case `{name}`: {err}");
            assert!(
                err.message.contains("__oxblade_"),
                "case `{name}` unexpected error: {}",
                err.message
            );
        }
    }
}

#[test]
fn rejects_unrawable_rust_keywords() {
    for kw in ["self", "Self", "super", "crate"] {
        let tpl = format!("{{{{ {kw} }}}}");
        let map = views(&[("main", &tpl)]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "keyword `{kw}` should be rejected");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile);
        }
    }
}

#[test]
fn raw_escapes_strict_rust_keywords() {
    let map = views(&[("main", "{{ type }}:{{ ref }}:{{ fn }}")]);
    let code = compile_views(&map);
    assert!(code.is_ok(), "strict keywords should raw-escape: {code:?}");
    if let Ok(code) = code {
        assert!(code.contains("r#type"));
        assert!(code.contains("r#ref"));
        assert!(code.contains("r#fn"));
    }
}

#[test]
fn rejects_dynamic_only_constructs() {
    let cases = [
        ("inject", "@inject(metrics: Metrics)"),
        (
            "dynamic_component",
            "<x-dynamic-component :component=\"name\" />",
        ),
        ("auth", "@auth hi @endauth"),
        ("guest", "@guest hi @endguest"),
        ("can", "@can('edit', post) hi @endcan"),
        ("aware", "@aware(color = 'gray')"),
        ("use_directive", "@use(crate::Models)"),
        ("dynamic_include", "@include(view_name)"),
        ("dynamic_extends", "@extends(layout_name)"),
        ("dynamic_section", "@section(sec_name) x @endsection"),
        ("dynamic_yield", "@yield(sec_name)"),
        ("unsupported_helper", "{{ route('home') }}"),
    ];
    for (name, tpl) in cases {
        let map = views(&[("main", tpl)]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "case `{name}` must be rejected in AOT mode");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile, "case `{name}`: {err}");
        }
    }
}

#[test]
fn rejects_static_cycles() {
    let include_cycle = views(&[("a", "@include('b')"), ("b", "@include('a')")]);
    let err = compile_views(&include_cycle).err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("cycle"), "{}", err.message);
    }

    let extends_cycle = views(&[("a", "@extends('b')"), ("b", "@extends('a')")]);
    let err = compile_views(&extends_cycle).err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("cycle"), "{}", err.message);
    }

    let component_cycle = views(&[
        ("main", "<x-a />"),
        ("components.a", "<x-b />"),
        ("components.b", "<x-a />"),
    ]);
    let err = compile_views(&component_cycle).err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("cycle"), "{}", err.message);
    }
}

#[test]
fn rejects_static_depth_overflow() {
    let mut map = BTreeMap::new();
    for i in 0..70 {
        let body = if i + 1 < 70 {
            format!("@include('v{}')", i + 1)
        } else {
            "leaf".to_owned()
        };
        map.insert(format!("v{i}"), body);
    }
    let err = compile_views(&map).err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("depth"), "{}", err.message);
    }
}

#[cfg(unix)]
#[test]
fn builder_rejects_symlink_escape() {
    use std::os::unix::fs::symlink;

    let root = temp_dir("symlink");
    let views_dir = root.join("views");
    let outside = root.join("outside.blade.html");
    let out_file = root.join("out.rs");
    let _ = fs::create_dir_all(&views_dir);
    let _ = fs::write(&outside, "secret");
    let _ = symlink(&outside, views_dir.join("leak.blade.html"));

    let res = Builder::new(&views_dir).out_file(&out_file).compile();
    let _ = fs::remove_dir_all(&root);

    assert!(res.is_err(), "symlink escaping views_dir must fail");
    if let Err(err) = res {
        assert_eq!(err.kind, ErrorKind::Compile);
    }
}

#[test]
fn builder_compiles_directory_and_is_idempotent() {
    let root = temp_dir("dir");
    let views_dir = root.join("views");
    let out_file = root.join("oxblade_compiled.rs");
    let _ = fs::create_dir_all(views_dir.join("partials"));
    let _ = fs::write(
        views_dir.join("home.blade.html"),
        "<h1>{{ title }}</h1>@include('partials.footer')",
    );
    let _ = fs::write(
        views_dir.join("partials/footer.blade.html"),
        "<footer>ok</footer>",
    );

    let first = Builder::new(&views_dir)
        .out_file(&out_file)
        .emit_rerun_if_changed(false)
        .compile();
    assert!(first.is_ok(), "first compile failed: {first:?}");
    let contents_1 = fs::read_to_string(&out_file).unwrap_or_default();
    assert!(contents_1.contains("macro_rules! bind_template"));
    assert!(contents_1.contains("\"home\""));
    assert!(contents_1.contains("\"partials.footer\""));

    let second = Builder::new(&views_dir)
        .out_file(&out_file)
        .emit_rerun_if_changed(false)
        .compile();
    assert!(second.is_ok());
    let contents_2 = fs::read_to_string(&out_file).unwrap_or_default();
    assert_eq!(contents_1, contents_2);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn aot_budget_enforces_output_and_iteration_limits() {
    let mut limits = Limits::default();
    limits.output = 8;
    let mut budget = AotBudget::new(limits);
    let mut out = String::new();
    assert!(budget.write_str(&mut out, "12345").is_ok());
    let err = budget.write_str(&mut out, "6789").err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Limit);
    }

    let mut iter_limits = Limits::default();
    iter_limits.iterations = 2;
    let mut budget = AotBudget::new(iter_limits);
    assert!(budget.tick_iteration().is_ok());
    assert!(budget.tick_iteration().is_ok());
    let err = budget.tick_iteration().err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Limit);
    }

    let mut css_limits = Limits::default();
    css_limits.output = 10;
    let mut budget = AotBudget::new(css_limits);
    let mut out = String::new();
    let err = write_css_directive(
        &mut out,
        &mut budget,
        true,
        &[("very-long-class-name", true)],
    )
    .err();
    assert!(err.is_some());
    if let Some(err) = err {
        assert_eq!(err.kind, ErrorKind::Limit);
    }
}

#[test]
fn aot_attributes_and_slot_match_runtime_rules() {
    let slot = AotSlot::new("  \n\t<b>hi</b>\r\n  ".to_owned(), AotAttributes::new());
    assert_eq!(slot.as_str(), "<b>hi</b>");
    assert!(slot.is_not_empty());
    assert!(slot.has_actual_content());

    let mut attrs = AotAttributes::new();
    assert!(attrs.set_text("class", "extra").is_ok());
    assert!(attrs.set_bound("disabled", &true).is_ok());
    assert!(attrs.set_bound("hidden", &false).is_ok());
    assert!(attrs.set_bound("data-none", &Option::<&str>::None).is_ok());
    assert!(attrs.set_bound("data-id", &Some(42i64)).is_ok());
    let merged = attrs
        .merge([("class", "card"), ("role", "region")])
        .class([("active", true), ("muted", false)]);
    let html = merged.to_html();
    assert!(html.is_ok(), "to_html failed: {html:?}");
    if let Ok(html) = html {
        assert_eq!(
            html.as_str(),
            "class=\"active card extra\" role=\"region\" disabled=\"disabled\" data-id=\"42\""
        );
    }

    // Invalid attribute name in merge surfaces on render instead of being silently dropped.
    let bad = AotAttributes::new().merge([("bad attr", "x")]);
    assert!(bad.to_html().is_err());
    assert!(AotAttributes::new().set_text("onclick\"bad", "1").is_err());

    // Static Html value roundtrip
    let mut raw_attrs = AotAttributes::new();
    assert!(raw_attrs.set_bound("data-x", &Html::new("a&amp;b")).is_ok());
    assert!(raw_attrs.has("data-x"));
    assert!(raw_attrs.has(["data-x"]));
    assert!(raw_attrs.only("data-x").has("data-x"));
    assert!(!raw_attrs.except(["data-x"]).has("data-x"));
}
