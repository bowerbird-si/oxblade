use oxblade::{engine::Environment, loader::MemoryLoader};

use super::*;

fn render_views(views: &[(&str, &str)], config: &Config, data: serde_json::Value) -> String {
    let mut loader = MemoryLoader::new();
    for (view_name, php_source) in views {
        let (migrated, report, _) =
            migration::migrate(php_source, &format!("{view_name}.blade.php"), config);
        assert_eq!(report.pending, 0, "{view_name}: {migrated}");
        loader = loader.view(*view_name, migrated);
    }
    Environment::builder(loader)
        .build()
        .render_json(views[0].0, &data)
        .unwrap()
}

#[test]
fn issue_104_include_parent_child_renders_end_to_end() {
    let html = render_views(
        &[
            ("parent", "@include('child', ['pageTitle' => 'Guide'])"),
            ("child", "<h1>{{ $pageTitle }}</h1>"),
        ],
        &Config::default(),
        serde_json::json!({}),
    );
    assert_eq!(html, "<h1>Guide</h1>");
}

#[test]
fn issue_104_all_include_forms_compact_and_each_normalize_keys() {
    let mut config = Config::default();
    config
        .extensions
        .include_aliases
        .insert("fixtureRow".into());

    for (input, expected) in [
        (
            "@include('child', ['pageTitle' => 'Guide', 'itemCount' => $itemCount])",
            "@include('child', { page_title: 'Guide', item_count })",
        ),
        (
            "@includeIf('child', ['pageTitle' => 'Guide'])",
            "@includeIf('child', { page_title: 'Guide' })",
        ),
        (
            "@includeWhen($showBanner, 'child', ['pageTitle' => 'Guide'])",
            "@includeWhen(php::boolval(show_banner), 'child', { page_title: 'Guide' })",
        ),
        (
            "@includeUnless($hideBanner, 'child', ['pageTitle' => 'Guide'])",
            "@includeUnless(php::boolval(hide_banner), 'child', { page_title: 'Guide' })",
        ),
        (
            "@includeFirst(['missing', 'child'], ['pageTitle' => 'Guide'])",
            "@includeFirst(['missing', 'child'], { page_title: 'Guide' })",
        ),
        (
            "@includeIsolated('child', ['pageTitle' => 'Guide'])",
            "@includeIsolated('child', { page_title: 'Guide' })",
        ),
        ("@include('child', [])", "@include('child', {})"),
        (
            "@include('child', array('pageTitle' => 'Guide'))",
            "@include('child', { page_title: 'Guide' })",
        ),
        (
            "@include('child', compact('pageTitle', 'otherVar'))",
            "@include('child', { page_title, other_var })",
        ),
        (
            "@includeWhen($showBanner, 'child', compact('pageTitle'))",
            "@includeWhen(php::boolval(show_banner), 'child', { page_title })",
        ),
        (
            "@each('item', $posts, 'postItem', 'empty')",
            "@each('item', posts, 'post_item', 'empty')",
        ),
        (
            "@each('item', $posts, \"postItem\")",
            "@each('item', posts, \"post_item\")",
        ),
        (
            "@fixtureRow(['pageTitle' => 'Guide'])",
            "@fixtureRow({ page_title: 'Guide' })",
        ),
        (
            "@extends('layouts.app', ['pageTitle' => 'Guide'])",
            "@extends('layouts.app', { page_title: 'Guide' })",
        ),
        (
            "@extendsFirst(['layouts.custom', 'layouts.app'], ['pageTitle' => 'Guide'])",
            "@extendsFirst(['layouts.custom', 'layouts.app'], { page_title: 'Guide' })",
        ),
        (
            "@component('alert', ['alertTitle' => 'Notice'])Body @endcomponent",
            "@component('alert', { alert_title: 'Notice' })Body @endcomponent",
        ),
        (
            "@componentFirst(['alerts.custom', 'alert'], ['alertTitle' => 'Notice'])Body @endcomponentFirst",
            "@componentFirst(['alerts.custom', 'alert'], { alert_title: 'Notice' })Body @endcomponentFirst",
        ),
        (
            "@include('child', ['true' => true, 'false' => false])",
            "@include('child', { true: true, false: false })",
        ),
    ] {
        let (output, report, _) = migration::migrate(input, "page.blade.php", &config);
        assert_eq!(report.pending, 0, "{input} -> {output}");
        assert_eq!(output, expected, "{input}");
    }

    // End-to-end render for compact(...) and @each with camelCase variable names.
    let compact_html = render_views(
        &[
            (
                "parent",
                "@php $pageTitle = 'Docs'; $otherVar = 3; @endphp\n\
                 @include('child', compact('pageTitle', 'otherVar'))",
            ),
            ("child", "{{ $pageTitle }}:{{ $otherVar }}"),
        ],
        &Config::default(),
        serde_json::json!({}),
    );
    assert_eq!(compact_html, "Docs:3");

    let each_html = render_views(
        &[
            ("parent", "@each('item', $posts, 'postItem')"),
            ("item", "<li>{{ $postItem }}</li>"),
        ],
        &Config::default(),
        serde_json::json!({ "posts": ["First", "Second"] }),
    );
    assert_eq!(each_html, "<li>First</li><li>Second</li>");

    // End-to-end render for literal boolean map entries (must not use shorthand `{ true }`).
    let bool_key_html = render_views(
        &[
            (
                "parent",
                "@include('child', ['true' => true, 'false' => false, 'ok' => 'yes'])",
            ),
            ("child", "{{ $ok }}"),
        ],
        &Config::default(),
        serde_json::json!({}),
    );
    assert_eq!(bool_key_html, "yes");

    // End-to-end render for @extends and @component with camelCase data keys.
    let extends_html = render_views(
        &[
            (
                "page",
                "@extends('layout', ['pageTitle' => 'Guide'])\n@section('body')Hi @endsection",
            ),
            ("layout", "<title>{{ $pageTitle }}</title>@yield('body')"),
        ],
        &Config::default(),
        serde_json::json!({}),
    );
    assert_eq!(extends_html, "<title>Guide</title>Hi ");

    let component_html = render_views(
        &[
            (
                "page",
                "@component('alert', ['alertTitle' => 'Heads up'])Body @endcomponent",
            ),
            ("alert", "<b>{{ $alertTitle }}</b>:{{ $slot }}"),
        ],
        &Config::default(),
        serde_json::json!({}),
    );
    assert_eq!(component_html, "<b>Heads up</b>:Body");

    // Known already-normalized literal string variable in @each stays unbroken (issue-93).
    let (dynamic_known, known_report, _) = migration::migrate(
        "@php($c = collect(['x' => 1]))@php($field = 'bag')@each('child', [[$c]], $field)|{{ $c['x'] }}",
        "template.blade.php",
        &Config::default(),
    );
    assert_eq!(known_report.pending, 0, "{dynamic_known}");
    assert!(dynamic_known.contains("@each('child', [[c]], field)"));
}

#[test]
fn issue_104_conservative_include_data_cases_stay_pending_and_parse_cleanly() {
    let mut config = Config::default();
    config
        .extensions
        .include_aliases
        .insert("fixtureRow".into());

    for input in [
        // Non-literal / dynamic data expressions
        "@include('child', $data)",
        "@includeIf('child', $data)",
        "@includeWhen($cond, 'child', $data)",
        "@includeUnless($cond, 'child', $data)",
        "@includeFirst(['a', 'b'], $data)",
        "@include('child', compact($key))",
        "@include('child', compact(['pageTitle']))",
        "@include('child', get_defined_vars())",
        "@include('child', [...$extra, 'pageTitle' => 'Guide'])",
        "@include('child', array_merge(['pageTitle' => 'Guide'], $extra))",
        "@include('child', [$key => 'Guide'])",
        "@fixtureRow($data)",
        // Normalized key collisions
        "@include('child', ['pageTitle' => 'A', 'page_title' => 'B'])",
        "@includeWhen($cond, 'child', ['pageTitle' => 'A', 'page_title' => 'B'])",
        "@include('child', compact('pageTitle', 'page_title'))",
        // Invalid identifiers
        "@include('child', ['123' => 'x'])",
        "@include('child', ['foo-bar' => 'x'])",
        "@include('child', ['' => 'x'])",
        "@include('child', ['_' => 'x'])",
        "@include('child', ['Guide'])",
        "@include('child', [0 => 'Guide'])",
        "@include('child', compact('foo-bar'))",
        "@each('item', $posts, '123')",
        "@each('item', $posts, 'foo-bar')",
        "@each('item', $posts, '')",
        "@each('item', $posts, $varName)",
        "@php($varName = 'postItem')@each('item', $posts, $varName)",
        "@extends('layout', $data)",
        "@extendsFirst(['a', 'b'], $data)",
        "@extends('layout', ['pageTitle' => 'A', 'page_title' => 'B'])",
    ] {
        let (output, report, _) = migration::migrate(input, "page.blade.php", &config);
        assert_eq!(report.pending, 1, "{input} -> {output}");
        assert_eq!(
            report.by_kind.get("include-data"),
            Some(&1),
            "{input} -> {output}"
        );
        assert!(
            output.contains("RUST-BLADE-TODO(include-data):"),
            "{input} -> {output}"
        );
        // The pending comment must compile and render cleanly without introducing a syntax error.
        let env = Environment::builder(MemoryLoader::new().view("page", output.clone())).build();
        assert_eq!(
            env.render_json("page", &serde_json::json!({})),
            Ok(String::new()),
            "pending output failed to compile for {input}: {output}"
        );
    }

    // Block directives (@component / @componentFirst) keep balanced tags via todo(...) when pending.
    for input in [
        "@component('alert', $data)Body @endcomponent",
        "@componentFirst(['a', 'b'], $data)Body @endcomponentFirst",
        "@component('alert', ['pageTitle' => 'A', 'page_title' => 'B'])Body @endcomponent",
    ] {
        let (output, report, _) = migration::migrate(input, "page.blade.php", &config);
        assert_eq!(report.pending, 1, "{input} -> {output}");
        assert_eq!(
            report.by_kind.get("include-data"),
            Some(&1),
            "{input} -> {output}"
        );
        assert!(
            output.contains("todo('include-data:"),
            "{input} -> {output}"
        );
        let env = Environment::builder(MemoryLoader::new().view("page", output.clone())).build();
        let err = env.render_json("page", &serde_json::json!({})).unwrap_err();
        assert!(
            err.message.contains("unknown function `todo`"),
            "pending output failed to compile for {input}: {err}"
        );
    }
}

#[test]
fn issue_123_unproven_comparisons_with_stringable_and_collection_do_not_silently_mismatch() {
    // Included view with untyped $v: both Str::of('') and collect([]) must fail
    // visibly instead of silently comparing as plain scalar/array via php:: helpers.
    for (parent_php, label) in [
        ("@include('child', ['v' => Str::of('')])", "stringable"),
        ("@include('child', ['v' => collect([])])", "collection"),
    ] {
        for (child_php, expected_expr) in [
            ("{{ $v <=> false }}", "v.cmp(false) as i8"),
            ("{{ $v > false }}", "v > false"),
            ("{{ $v < false }}", "v < false"),
            ("{{ $v <= false }}", "v <= false"),
            ("{{ $v >= false }}", "v >= false"),
        ] {
            let (parent, parent_report, _) =
                migration::migrate(parent_php, "parent.blade.php", &Config::default());
            let (child, child_report, _) =
                migration::migrate(child_php, "child.blade.php", &Config::default());
            assert_eq!(parent_report.pending, 0, "{label}: {parent}");
            assert_eq!(child_report.pending, 0, "{label}: {child}");
            assert!(
                child.contains(expected_expr),
                "{label} {child_php} -> {child}"
            );
            assert!(
                !child.contains("php::spaceship") && !child.contains("php::rel"),
                "{label} {child_php} -> {child}"
            );
            let env = Environment::builder(
                MemoryLoader::new()
                    .view("parent", parent)
                    .view("child", child),
            )
            .build();
            let Err(err) = env.render_json("parent", &serde_json::json!({})) else {
                panic!("{label} {child_php} must fail visibly instead of silently comparing");
            };
            assert!(
                !err.message.is_empty(),
                "{label} {child_php} produced empty error"
            );
        }
    }

    // Template-local Stringable and Collection operands also must not use php::spaceship / php::rel.
    for source in [
        "{{ Str::of('') <=> false }}",
        "{{ Str::of('') > false }}",
        "{{ collect([]) <=> false }}",
        "{{ collect([]) > false }}",
        "@php $v = Str::of(''); @endphp{{ $v <=> false }}",
        "@php $v = Str::of(''); @endphp{{ $v > false }}",
        "@php $v = collect([]); @endphp{{ $v <=> false }}",
        "@php $v = collect([]); @endphp{{ $v > false }}",
    ] {
        let (output, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 0, "{source} -> {output}");
        assert!(
            !output.contains("php::spaceship") && !output.contains("php::rel"),
            "{source} -> {output}"
        );
        let env = Environment::builder(MemoryLoader::new().view("page", output.clone())).build();
        assert!(
            env.render_json("page", &serde_json::json!({})).is_err(),
            "{source} -> {output} should fail visibly at render time"
        );
    }

    // Loose equality against explicit Collection objects stays pending instead of
    // silently treating empty Collection as [] (where [] == false is true in PHP).
    for source in [
        "{{ collect([]) == false }}",
        "{{ collect([]) != false }}",
        "{{ collect([]) == [] }}",
    ] {
        let (output, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{source} -> {output}");
        assert_eq!(
            report.by_kind.get("collection-method"),
            Some(&1),
            "{source} -> {output}"
        );
    }
}

#[test]
fn issue_98_simple_php_assignment_blocks_convert_and_render() {
    // Heimdall pattern 1: ternary checkbox boolean and CSS class computation
    let ternary_block = r#"@php
    $checked = (isset($item) && $item->pinned) ? true : false;
    $class = $checked ? 'pinned' : 'unpinned';
@endphp
<input type="checkbox" class="{{ $class }}" @checked($checked)>"#;
    let (migrated, report, _) =
        migration::migrate(ternary_block, "checkbox.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{migrated}");
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "item": { "pinned": true } }))
            .unwrap()
            .trim(),
        r#"<input type="checkbox" class="pinned" checked>"#
    );
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "item": { "pinned": false } }))
            .unwrap()
            .trim(),
        r#"<input type="checkbox" class="unpinned" >"#
    );

    // Heimdall pattern 2: string building with .= (both string-only and mixed types)
    let concat_block = r#"@php
    $classes = 'item';
    if ($pinned) {
        $classes .= ' pinned';
    }
    if ($extra !== '') {
        $classes .= ' ' . $extra;
    }
@endphp
<div class="{{ $classes }}"></div>"#;
    let (migrated, report, _) =
        migration::migrate(concat_block, "classes.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{migrated}");
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json(
            "page",
            &serde_json::json!({ "pinned": true, "extra": "wide" })
        )
        .unwrap()
        .trim(),
        r#"<div class="item pinned wide"></div>"#
    );

    let mixed_concat = "@php\n$label = 42;\n$label .= 'px';\n@endphp{{ $label }}";
    let (migrated, report, _) =
        migration::migrate(mixed_concat, "mixed.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{migrated}");
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({})).unwrap(),
        "42px"
    );

    // Heimdall pattern 3: null-coalescing assignment ??=
    let coalesce_block = "@php\n$title ??= 'Heimdall';\n$x = null;\n$x ??= 'fallback';\n@endphp{{ $title }}:{{ $x }}";
    let (migrated, report, _) =
        migration::migrate(coalesce_block, "coalesce.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{migrated}");
    assert!(
        report.skeleton.contains("pub title: Option<String>,"),
        "expected optional String skeleton field for ??=, got:\n{}",
        report.skeleton
    );
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({})).unwrap(),
        "Heimdall:fallback"
    );
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "title": "Dashboard" }))
            .unwrap(),
        "Dashboard:fallback"
    );

    // Exhaustive top-level if/else with ??= hoists cleanly and preserves caller values.
    let if_else_coalesce =
        "@php if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } @endphp{{ $title }}";
    let (migrated, report, _) = migration::migrate(
        if_else_coalesce,
        "if_else_coalesce.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{migrated}");
    let env = Environment::builder(MemoryLoader::new().view("page", migrated)).build();
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "cond": true }))
            .unwrap(),
        "Heimdall"
    );
    assert_eq!(
        env.render_json(
            "page",
            &serde_json::json!({ "cond": true, "title": "Custom" })
        )
        .unwrap(),
        "Custom"
    );
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "cond": false }))
            .unwrap(),
        "Other"
    );

    // Unsupported or unprovable @php constructs must stay pending (never approximate).
    for unsupported in [
        "@php $undeclared .= 'x'; @endphp",
        "@php $c = collect([]); $c .= 'x'; @endphp",
        "@php echo 'side effect'; @endphp",
        "@php $x = new \\stdClass(); @endphp",
        // Undeclared ??= inside conditionals or loops must stay pending (never discard writes).
        "@php if ($cond) { $title ??= 'Heimdall'; } @endphp{{ $title }}",
        "@if($cond)\n@php $title ??= 'Heimdall'; @endphp\n@endif{{ $title }}",
        "@php foreach ([1] as $i) { $title ??= 'Heimdall'; } @endphp{{ $title }}",
        "@php if ($outer) { if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } } @endphp{{ $title }}",
        // Mutating immutable foreach, unproven-destructure, and @error bindings must stay pending.
        "@foreach(['a', 'b'] as $x)@php $x .= '!'; @endphp@endforeach",
        "@foreach($items as $x)@php $x .= '!'; @endphp@endforeach",
        "@php foreach (['a', 'b'] as $x) { $x .= '!'; } @endphp",
        "@foreach([null, 'ok'] as $x)@php $x ??= 'fallback'; @endphp@endforeach",
        "@php [$x] = $pair; $x .= '!'; @endphp",
        "@error('email')@php $message .= '!'; @endphp@enderror",
        // Conditionally-unset hoisted slots must stay pending for .=.
        "@if($cond)@php $s = 'a'; @endphp@endif@php $s .= 'b'; @endphp{{ $s }}",
    ] {
        let (output, report, _) =
            migration::migrate(unsupported, "pending.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{unsupported} -> {output}");
    }

    // Untyped .= operands preserve the non_ascii hazard on downstream byte writes.
    let (output, report, _) = migration::migrate(
        "@php $s = 'a'; $s .= $u; $a = [$s]; $a[0][0] = 'x'; @endphp",
        "non_ascii_concat.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 1, "{output}");
    assert_eq!(report.by_kind.get("string-offset"), Some(&1), "{output}");
}

#[test]
fn issue_98_exhaustive_if_else_coalesce_does_not_clobber_escaped_assignment() {
    // Scenario A (plain template, wp72 enabled): earlier conditional opaque assignment puts
    // `title` into `legacy_escapes`; the later exhaustive if/else with `??=` must not hoist
    // `let mut title: Any = title ?? None;` and must stay pending.
    for scenario_a in [
        "@if ($pre) @php $title = $obj; @endphp @endif\n\
         @php if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } @endphp{{ $title }}",
        "@if ($pre) @php $title = $obj; @endphp @endif\n\
         @php if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } $out = $title; @endphp{{ $out }}",
    ] {
        let (output, report, _) =
            migration::migrate(scenario_a, "scenario_a.blade.php", &Config::default());
        assert!(!report.object_fallback, "{scenario_a} -> {output}");
        assert_eq!(report.pending, 1, "{scenario_a} -> {output}");
        assert!(
            !output.contains("let mut title: Any = title ?? None;"),
            "{scenario_a} -> {output}"
        );
    }

    // Scenario B (object-bearing template, !wp72): without a downstream read of `$title`,
    // skipping coalesce-only hoisting leaves the if/else pending instead of clobbering the
    // earlier escaped conditional assignment.
    let scenario_b_pending = "@php $c = collect([]); @endphp\n\
        @if ($pre) @php $title = $obj; @endphp @endif\n\
        @php if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } @endphp";
    let (output, report, _) = migration::migrate(
        scenario_b_pending,
        "scenario_b_pending.blade.php",
        &Config::default(),
    );
    assert!(report.object_fallback, "{output}");
    assert_eq!(report.pending, 1, "{output}");
    assert!(
        !output.contains("let mut title: Any = title ?? None;"),
        "{output}"
    );

    // Scenario B with a trailing `{{ $title }}`: skipping coalesce-only hoisting in Pass 1 lets
    // `{{ $title }}` hoist `_oxblade_local_title` so Pass 2 preserves the escaped assignment.
    let scenario_b_trailing = "@php $c = collect([]); @endphp\n\
        @if ($pre) @php $title = $obj; @endphp @endif\n\
        @php if ($cond) { $title ??= 'Heimdall'; } else { $title = 'Other'; } @endphp{{ $title }}";
    let (output, report, _) = migration::migrate(
        scenario_b_trailing,
        "scenario_b_trailing.blade.php",
        &Config::default(),
    );
    assert!(report.object_fallback, "{output}");
    assert_eq!(report.pending, 0, "{output}");
    assert!(
        !output.contains("let mut title: Any = title ?? None;"),
        "{output}"
    );
    assert!(output.contains("_oxblade_local_title"), "{output}");
    let env = Environment::builder(MemoryLoader::new().view("page", output)).build();
    assert_eq!(
        env.render_json(
            "page",
            &serde_json::json!({ "pre": true, "cond": true, "obj": "FromPre" })
        )
        .unwrap()
        .trim(),
        "FromPre"
    );
    assert_eq!(
        env.render_json(
            "page",
            &serde_json::json!({ "pre": false, "cond": true, "title": "Caller" })
        )
        .unwrap()
        .trim(),
        "Caller"
    );
    assert_eq!(
        env.render_json("page", &serde_json::json!({ "pre": false, "cond": true }))
            .unwrap()
            .trim(),
        "Heimdall"
    );
    assert_eq!(
        env.render_json(
            "page",
            &serde_json::json!({ "pre": true, "cond": false, "obj": "FromPre" })
        )
        .unwrap()
        .trim(),
        "Other"
    );
}

#[test]
fn issue_98_html_builder_chains_use_dedicated_pending_category() {
    for input in [
        "{{ html()->form('POST', '/items')->open() }}",
        "{!! html()->text('title', $item->title)->class('form-control') !!}",
        "{{ html()->select('type', $types, $item->type) }}",
        "{{ html()->checkbox('pinned', $checked) }}",
        "{{ html()->form()->close() }}",
    ] {
        let (output, report, _) = migration::migrate(input, "form.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{input} -> {output}");
        assert_eq!(
            report.by_kind.get("html-builder"),
            Some(&1),
            "{input} -> {output}"
        );
        assert!(
            report.todos[0].message.contains("component")
                && report.todos[0].message.contains("helper"),
            "{}",
            report.todos[0].message
        );
    }

    // Bare html() with no method chain is not classified as html-builder.
    let (output, report, _) =
        migration::migrate("{{ html() }}", "bare_html.blade.php", &Config::default());
    assert_eq!(report.pending, 1, "{output}");
    assert_eq!(report.by_kind.get("php-function"), Some(&1), "{output}");
    assert_eq!(report.by_kind.get("html-builder"), None, "{output}");

    // Explicit [helpers] or [shared] mapping still overrides the pending marker.
    let config = toml::from_str::<Config>(
        r#"
[shared]
"html()->form()->close()" = "form_close"
"#,
    )
    .unwrap();
    let (output, report, _) =
        migration::migrate("{{ html()->form()->close() }}", "form.blade.php", &config);
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(output, "{{ php::echo(form_close) }}");
}

#[test]
fn issue_98_ini_get_and_runtime_queries_point_to_helpers_and_shared() {
    for input in [
        "{{ ini_get('upload_max_filesize') }}",
        "{{ getenv('APP_ENV') }}",
        "{{ phpversion() }}",
        "{{ extension_loaded('mbstring') }}",
    ] {
        let (output, report, _) = migration::migrate(input, "env.blade.php", &Config::default());
        assert_eq!(report.pending, 1, "{input} -> {output}");
        assert_eq!(
            report.by_kind.get("php-function"),
            Some(&1),
            "{input} -> {output}"
        );
        let msg = &report.todos[0].message;
        assert!(
            msg.contains("[helpers]")
                && msg.contains("[shared]")
                && msg.contains("oxblade-migrate.toml"),
            "{input}: {msg}"
        );
    }

    let helper_cfg = toml::from_str::<Config>(
        r#"
[helpers]
ini_get = "php_ini_get"
"#,
    )
    .unwrap();
    let (output, report, _) = migration::migrate(
        "{{ ini_get('upload_max_filesize') }}",
        "env.blade.php",
        &helper_cfg,
    );
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(
        output,
        "{{ php::echo(php_ini_get('upload_max_filesize')) }}"
    );

    let shared_cfg = toml::from_str::<Config>(
        r#"
[shared]
"ini_get('upload_max_filesize')" = "upload_max_filesize"
"#,
    )
    .unwrap();
    let (output, report, _) = migration::migrate(
        "{{ ini_get('upload_max_filesize') }}",
        "env.blade.php",
        &shared_cfg,
    );
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(output, "{{ php::echo(upload_max_filesize) }}");
}
