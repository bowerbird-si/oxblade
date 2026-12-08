//! Unit and security tests for ahead-of-time Blade compilation (`oxblade::aot`).

use std::{collections::BTreeMap, fs};

use oxblade::{
    aot::{
        AotBudget, Builder, compile_views,
        rt::{
            AotAdd, AotAttributes, AotBlank, AotDiv, AotEmpty, AotIndex, AotRem, AotRender,
            AotSlot, AotStacks, e_metered, metered_str_case, nl2br_metered, write_css_directive,
        },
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
fn rejects_code_injection_in_identifiers() {
    let cases = [
        (
            "include_map_key_breakout",
            "@include('p', { 'x = (); }; fn pwn() { let _': 1 })",
        ),
        (
            "each_var_breakout",
            "@each('p', items, 'x in []; } fn pwn() { for _')",
        ),
        (
            "slot_name_breakout",
            "<x-box><x-slot name=\"a = 1; } fn pwn() { let b\">hi</x-slot></x-box>",
        ),
        ("include_key_empty", "@include('p', { '': 1 })"),
        ("include_key_underscore", "@include('p', { '_': 1 })"),
        ("include_key_digit", "@include('p', { '123': 1 })"),
        ("include_key_dash", "@include('p', { 'a-b': 1 })"),
        ("each_var_digit", "@each('p', items, '123')"),
        ("each_var_dot", "@each('p', items, 'a.b')"),
        (
            "slot_name_punctuation",
            "<x-box><x-slot name=\"a;b\">hi</x-slot></x-box>",
        ),
    ];
    for (name, tpl) in cases {
        let map = views(&[
            ("main", tpl),
            ("p", "ok"),
            ("components.box", "<div>{{ slot }}</div>"),
        ]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "case `{name}` must be rejected");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile, "case `{name}`: {err}");
        }
    }
}

#[test]
fn rejects_arbitrary_paths_and_unallowlisted_methods() {
    let cases = [
        ("std_env_vars", "{{ std::env::vars() }}"),
        ("std_process", "{{ std::process::Command::new('sh') }}"),
        ("qualified_path_expr", "{{ std::env::consts::OS }}"),
        ("str_repeat", "{{ s.repeat(1000000) }}"),
        ("option_unwrap", "{{ opt.unwrap() }}"),
        ("option_expect", "{{ opt.expect('boom') }}"),
        ("str_split_at", "{{ s.split_at(99) }}"),
        ("arbitrary_method", "{{ user.delete_all() }}"),
        ("non_attr_class", "{{ user.class(['a']) }}"),
        ("non_attr_merge", "{{ user.merge({ 'a': 'b' }) }}"),
        ("cast_bool", "{{ x as bool }}"),
    ];
    for (name, tpl) in cases {
        let map = views(&[("main", tpl)]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "case `{name}` must be rejected");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile, "case `{name}`: {err}");
        }
    }
}

#[test]
fn rejects_isolated_scope_leaks() {
    let cases = [
        (
            "include_isolated",
            "@includeIsolated('p')",
            "p",
            "{{ outer }}",
        ),
        (
            "each_isolated",
            "@each('p', items, 'item')",
            "p",
            "{{ item }}:{{ outer }}",
        ),
        (
            "component_isolated",
            "<x-box>hi</x-box>",
            "components.box",
            "{{ outer }}",
        ),
    ];
    for (name, main_tpl, child_name, child_tpl) in cases {
        let map = views(&[("main", main_tpl), (child_name, child_tpl)]);
        let err = compile_views(&map).err();
        assert!(err.is_some(), "case `{name}` must reject scope leak");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Compile, "case `{name}`: {err}");
            assert!(
                err.message.contains("isolated scope"),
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

    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let outside = tmp.path().join("outside.blade.html");
    let out_file = tmp.path().join("out.rs");
    let _ = fs::create_dir_all(&views_dir);
    let _ = fs::write(&outside, "secret");
    let _ = symlink(&outside, views_dir.join("leak.blade.html"));

    let res = Builder::new(&views_dir)
        .out_file(&out_file)
        .emit_rerun_if_changed(false)
        .compile();

    assert!(res.is_err(), "symlink escaping views_dir must fail");
    if let Err(err) = res {
        assert_eq!(err.kind, ErrorKind::Compile);
    }
}

#[cfg(unix)]
#[test]
fn builder_rejects_directory_symlink_cycle_and_allows_in_root_file_symlink() {
    use std::os::unix::fs::symlink;

    // 1. Directory symlink cycle fails cleanly instead of recursing forever.
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let sub = views_dir.join("sub");
    let _ = fs::create_dir_all(&sub);
    let _ = fs::write(views_dir.join("ok.blade.html"), "ok");
    let _ = symlink(&views_dir, sub.join("loop"));

    let res = Builder::new(&views_dir)
        .out_file(tmp.path().join("out.rs"))
        .emit_rerun_if_changed(false)
        .compile();
    assert!(res.is_err(), "directory symlink cycle must fail");
    if let Err(err) = res {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("cycle"), "{}", err.message);
    }

    // 2. Valid in-root file symlink preserves its logical view name.
    let tmp2 = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir2 = tmp2.path().join("views");
    let out_file2 = tmp2.path().join("out.rs");
    let _ = fs::create_dir_all(&views_dir2);
    let _ = fs::write(views_dir2.join("real.blade.html"), "hello");
    let _ = symlink(
        views_dir2.join("real.blade.html"),
        views_dir2.join("alias.blade.html"),
    );

    let res2 = Builder::new(&views_dir2)
        .out_file(&out_file2)
        .emit_rerun_if_changed(false)
        .compile();
    assert!(
        res2.is_ok(),
        "in-root file symlink should compile: {res2:?}"
    );
    let generated = fs::read_to_string(&out_file2).unwrap_or_default();
    assert!(generated.contains("\"real\""));
    assert!(generated.contains("\"alias\""));
}

#[test]
fn builder_rejects_view_name_collision_and_missing_include_view() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let _ = fs::create_dir_all(views_dir.join("a"));
    let _ = fs::write(views_dir.join("a.b.blade.html"), "one");
    let _ = fs::write(views_dir.join("a/b.blade.html"), "two");

    let collision = Builder::new(&views_dir)
        .out_file(tmp.path().join("out.rs"))
        .emit_rerun_if_changed(false)
        .compile();
    assert!(collision.is_err(), "view name collision must fail");
    if let Err(err) = collision {
        assert_eq!(err.kind, ErrorKind::Compile);
        assert!(err.message.contains("duplicate"), "{}", err.message);
    }

    // Missing include_view fails cleanly.
    let tmp2 = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir2 = tmp2.path().join("views");
    let _ = fs::create_dir_all(&views_dir2);
    let _ = fs::write(views_dir2.join("ok.blade.html"), "ok");

    let missing = Builder::new(&views_dir2)
        .include_view("does.not.exist")
        .out_file(tmp2.path().join("out.rs"))
        .emit_rerun_if_changed(false)
        .compile();
    assert!(missing.is_err(), "missing include_view must fail");
    if let Err(err) = missing {
        assert_eq!(err.kind, ErrorKind::Load);
    }
}

#[cfg(unix)]
#[test]
fn builder_rejects_newline_in_path_when_emitting_rerun() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let _ = fs::create_dir_all(&views_dir);
    let _ = fs::write(views_dir.join("bad\nname.blade.html"), "ok");

    let res = Builder::new(&views_dir)
        .out_file(tmp.path().join("out.rs"))
        .emit_rerun_if_changed(true)
        .compile();
    assert!(res.is_err(), "newline in path must fail rerun emission");
    if let Err(err) = res {
        assert_eq!(err.kind, ErrorKind::Compile);
    }
}

#[test]
fn builder_exclude_view_skips_parsing_runtime_only_view() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let out_file = tmp.path().join("out.rs");
    let _ = fs::create_dir_all(&views_dir);
    let _ = fs::write(views_dir.join("ok.blade.html"), "<h1>{{ title }}</h1>");
    // Unparseable / runtime-only template with custom directive or invalid AOT construct.
    let _ = fs::write(
        views_dir.join("runtime_only.blade.html"),
        "@inject(svc: Service) {{ @@@broken",
    );

    let res = Builder::new(&views_dir)
        .exclude_view("runtime_only")
        .out_file(&out_file)
        .emit_rerun_if_changed(false)
        .compile();
    assert!(
        res.is_ok(),
        "excluded runtime-only view must not fail build: {res:?}"
    );
    let generated = fs::read_to_string(&out_file).unwrap_or_default();
    assert!(generated.contains("\"ok\""));
    assert!(!generated.contains("\"runtime_only\""));
}

#[test]
fn builder_compiles_directory_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let views_dir = tmp.path().join("views");
    let out_file = tmp.path().join("oxblade_compiled.rs");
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
}

#[test]
fn aot_budget_enforces_output_iteration_json_attributes_stacks_and_helpers() {
    let mut limits = Limits::default();
    limits.output = 8;
    let mut budget = AotBudget::new(limits);
    let mut out = String::new();
    assert!(budget.write_str(&mut out, "12345").is_ok());
    let err = budget.write_str(&mut out, "6789").err();
    assert_eq!(err.map(|e| e.kind), Some(ErrorKind::Limit));

    let mut iter_limits = Limits::default();
    iter_limits.iterations = 2;
    let mut budget = AotBudget::new(iter_limits);
    assert!(budget.tick_iteration().is_ok());
    assert!(budget.tick_iteration().is_ok());
    assert_eq!(
        budget.tick_iteration().err().map(|e| e.kind),
        Some(ErrorKind::Limit)
    );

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
    assert_eq!(err.map(|e| e.kind), Some(ErrorKind::Limit));

    // Bounded @json serialization rejects oversized input BEFORE allocating full serde_json::Value.
    let mut json_limits = Limits::default();
    json_limits.output = 64;
    json_limits.expansion = 16;
    let mut budget = AotBudget::new(json_limits);
    let mut out = String::new();
    let huge = "x".repeat(10_000);
    assert_eq!(
        budget
            .write_json(&huge, &mut out, None, None)
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );
    let many: Vec<i64> = (0..100).collect();
    let mut budget2 = AotBudget::new(json_limits);
    assert_eq!(
        budget2
            .write_json(&many, &mut out, None, None)
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );

    // Bounded AotAttributes rendering returns ErrorKind::Limit.
    let mut attr_limits = Limits::default();
    attr_limits.output = 16;
    let mut attrs = AotAttributes::new();
    assert!(
        attrs
            .set_text("data-big", "0123456789abcdef0123456789")
            .is_ok()
    );
    let mut budget = AotBudget::new(attr_limits);
    let mut out = String::new();
    assert_eq!(
        attrs
            .aot_render(&mut out, &mut budget, false)
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );

    // Bounded AotStacks expansion cap.
    let mut stack_limits = Limits::default();
    stack_limits.expansion = 2;
    let mut budget = AotBudget::new(stack_limits);
    let mut stacks = AotStacks::new();
    assert!(
        stacks
            .push_metered("s", "a".to_owned(), &mut budget)
            .is_ok()
    );
    assert!(
        stacks
            .push_metered("s", "b".to_owned(), &mut budget)
            .is_ok()
    );
    assert_eq!(
        stacks
            .push_metered("s", "c".to_owned(), &mut budget)
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );

    // Metered e(), nl2br(), metered_str_case(), and string concat.
    let mut tiny = Limits::default();
    tiny.output = 8;
    assert_eq!(
        e_metered("<<<<>>>>", &mut AotBudget::new(tiny))
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );
    assert_eq!(
        nl2br_metered("a\nb\nc\nd", &mut AotBudget::new(tiny))
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );
    assert_eq!(
        metered_str_case("hello world", true, false, &mut AotBudget::new(tiny))
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );
    assert_eq!(
        "hello"
            .aot_add(" world!", &mut AotBudget::new(tiny))
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Limit)
    );
}

#[test]
fn aot_checked_operators_and_blank_semantics() {
    // Checked division / modulo / overflow / indexing never panic.
    assert_eq!(
        10i64.aot_div(&0i64).err().map(|e| e.kind),
        Some(ErrorKind::Render)
    );
    assert_eq!(
        10i64.aot_rem(&0i64).err().map(|e| e.kind),
        Some(ErrorKind::Render)
    );
    assert_eq!(
        i64::MIN.aot_div(&-1i64).err().map(|e| e.kind),
        Some(ErrorKind::Render)
    );
    assert_eq!(
        i64::MAX
            .aot_add(&1i64, &mut AotBudget::default())
            .err()
            .map(|e| e.kind),
        Some(ErrorKind::Render)
    );
    let items = vec!["a", "b"];
    assert_eq!(
        items.as_slice().aot_index(&-1i64).err().map(|e| e.kind),
        Some(ErrorKind::Render)
    );
    assert_eq!(
        items.as_slice().aot_index(&99i64).err().map(|e| e.kind),
        Some(ErrorKind::Render)
    );

    // blank() vs @empty() distinction.
    assert!(!0i64.aot_is_blank());
    assert!(0i64.aot_is_empty());
    assert!(!false.aot_is_blank());
    assert!(false.aot_is_empty());
    assert!(!"0".aot_is_blank());
    assert!("0".aot_is_empty());
    assert!("   \t\n".aot_is_blank());
    assert!(!"   \t\n".aot_is_empty());
}

#[test]
fn aot_attributes_and_slot_match_runtime_rules() {
    let slot = AotSlot::new("  \n\t<b>hi</b>\r\n  ".to_owned(), AotAttributes::new());
    assert_eq!(slot.as_str(), "<b>hi</b>");
    assert!(slot.is_not_empty());
    assert!(slot.has_actual_content());

    // Comment-only slot has no actual content.
    let comment_only = AotSlot::new(
        "  <!-- first --> \n <!-- second --> ".to_owned(),
        AotAttributes::new(),
    );
    assert!(comment_only.is_not_empty());
    assert!(!comment_only.has_actual_content());

    let mut attrs = AotAttributes::new();
    assert!(attrs.is_empty());
    assert!(attrs.set_text("class", "extra").is_ok());
    assert!(attrs.is_not_empty());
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
