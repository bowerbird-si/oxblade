#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{EnvironmentBuilder, RestrictedPolicy},
    error::ErrorKind,
};
use serde_json::{Map, Value, json};

fn obj(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => panic!("expected JSON object"),
    }
}

fn env() -> oxblade::engine::RestrictedEnvironment {
    EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build()
}

#[test]
fn acceptance_table_allowed_outputs() {
    let e = env();

    // Row 1: Both {{ }} and {{{ }}} double-encode.
    let name_data = obj(json!({"name": "<&amp;>\"'"}));
    assert_eq!(
        e.render_str("Hello {{ name }} / {{{ name }}}", &name_data)
            .unwrap(),
        "Hello &lt;&amp;amp;&gt;&quot;&#039; / &lt;&amp;amp;&gt;&quot;&#039;"
    );

    // Row 2: Literal HTML + attribute + body escaping.
    assert_eq!(
        e.render_str("<p title=\"{{ name }}\">{{ name }}</p>", &name_data)
            .unwrap(),
        "<p title=\"&lt;&amp;amp;&gt;&quot;&#039;\">&lt;&amp;amp;&gt;&quot;&#039;</p>"
    );

    // Row 3: Comment hidden, @verbatim stays literal, data containing {{ name }} prints as text.
    let expr_data = obj(json!({"v": "{{ name }}"}));
    assert_eq!(
        e.render_str(
            "A{{-- hidden --}}@verbatim{{ name }}@endverbatim",
            &expr_data
        )
        .unwrap(),
        "A{{ name }}"
    );
    assert_eq!(e.render_str("{{ v }}", &expr_data).unwrap(), "{{ name }}");

    // Row 4: Escaped URL in href (no scheme/context validation).
    assert_eq!(
        e.render_str(
            "<a href=\"{{ url }}\">link</a>",
            &obj(json!({"url": "/p?a=1&b=2"}))
        )
        .unwrap(),
        "<a href=\"/p?a=1&amp;b=2\">link</a>"
    );

    // Row 5: @if / @elseif / @else.
    let cond_tpl = "@if(false)[a]@elseif(!off && ready)[b]@else[c]@endif";
    assert_eq!(
        e.render_str(cond_tpl, &obj(json!({"off": false, "ready": true})))
            .unwrap(),
        "[b]"
    );
    assert_eq!(
        e.render_str(cond_tpl, &obj(json!({"off": false, "ready": false})))
            .unwrap(),
        "[c]"
    );

    // Row 6: @unless.
    assert_eq!(
        e.render_str("@unless(off)[a]@endunless", &obj(json!({"off": false})))
            .unwrap(),
        "[a]"
    );
    assert_eq!(
        e.render_str("@unless(off)[a]@endunless", &obj(json!({"off": true})))
            .unwrap(),
        ""
    );

    // Row 7: Indexed field, optional field + coalesce, optional index + coalesce.
    assert_eq!(
        e.render_str(
            "{{ rows[0].name }} / {{ missing?.name ?? 'fallback' }} / {{ empty?.[0] ?? 'none' }}",
            &obj(json!({"rows": [{"name": "A"}], "empty": []}))
        )
        .unwrap(),
        "A / fallback / none"
    );

    // Row 8: Dynamic string index, inequality, logical or, None literal.
    assert_eq!(
        e.render_str(
            "{{ fields[key] }} / {{ 1 != 2 }} / {{ false || true }} / {{ None }}",
            &obj(json!({"fields": {"a": "A"}, "key": "a"}))
        )
        .unwrap(),
        "A / true / true / "
    );

    // Row 9: @foreach with escaping.
    assert_eq!(
        e.render_str(
            "@foreach(x in rows)[{{ x }}]@endforeach",
            &obj(json!({"rows": ["A", "<B>"]}))
        )
        .unwrap(),
        "[A][&lt;B&gt;]"
    );

    // Row 10: @forelse scoping and restoration.
    let forelse_tpl = "@forelse(x in rows)[{{ x }}]@empty[{{ x }}]@endforelse[{{ x }}]";
    assert_eq!(
        e.render_str(forelse_tpl, &obj(json!({"x": "outer", "rows": []})))
            .unwrap(),
        "[outer][outer]"
    );
    assert_eq!(
        e.render_str(forelse_tpl, &obj(json!({"x": "outer", "rows": ["inner"]})))
            .unwrap(),
        "[inner][outer]"
    );

    // Row 11: Six inline flag directives + @bool (both true and false).
    assert_eq!(
        e.render_str(
            "@checked(ok) @selected(ok) @disabled(ok) @readonly(ok) @required(ok) @bool(no)",
            &obj(json!({"ok": true, "no": false}))
        )
        .unwrap(),
        "checked selected disabled readonly required false"
    );
    assert_eq!(
        e.render_str(
            "@checked(no)@selected(no)@disabled(no)@readonly(no)@required(no)",
            &obj(json!({"no": false}))
        )
        .unwrap(),
        ""
    );
    assert_eq!(
        e.render_str("@bool(ok)", &obj(json!({"ok": true})))
            .unwrap(),
        "true"
    );

    // Row 12: No ambient errors / user / loop; supplied keys still work as ordinary data.
    let ambient_tpl = "{{ errors ?? 'absent' }}/{{ user ?? 'absent' }}@foreach(x in rows)/{{ loop ?? 'absent' }}@endforeach";
    assert_eq!(
        e.render_str(ambient_tpl, &obj(json!({"rows": [1]})))
            .unwrap(),
        "absent/absent/absent"
    );
    assert_eq!(
        e.render_str(
            ambient_tpl,
            &obj(json!({"rows": [1], "errors": "<e>", "user": "<u>", "loop": "<l>"}))
        )
        .unwrap(),
        "&lt;e&gt;/&lt;u&gt;/&lt;l&gt;"
    );

    // Row 14: Literal HTML class and style attributes stay text.
    assert_eq!(
        e.render_str(
            "<p class=\"x\" style=\"display:none\">ok</p>",
            &obj(json!({}))
        )
        .unwrap(),
        "<p class=\"x\" style=\"display:none\">ok</p>"
    );
}

#[test]
fn acceptance_table_rejections_and_locations() {
    let e = env();
    let empty = obj(json!({}));

    // Row 13: @class and @style rejected with Check at opener; inert in verbatim and comments.
    for tpl in [
        "@class('x')",
        "@style('display:none')",
        "@class(classes)",
        "@style(styles)",
    ] {
        let err = e.check_str(tpl).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Check, "{tpl}");
        assert!(
            err.message.contains("<inline>:1:1"),
            "{}: {}",
            tpl,
            err.message
        );
    }
    assert_eq!(
        e.render_str("@verbatim@class('x')@style('a:b')@endverbatim", &empty)
            .unwrap(),
        "@class('x')@style('a:b')"
    );
    assert_eq!(
        e.render_str("{{-- @class('x') @style('a:b') --}}", &empty)
            .unwrap(),
        ""
    );

    // Row 15: Runtime type errors return Render.
    let data = obj(json!({"profile": 0, "rows": {"a": 1}}));
    for tpl in [
        "{{ profile.name }}",
        "{{ rows }}",
        "@foreach(x in rows)[x]@endforeach",
    ] {
        assert_eq!(
            e.render_str(tpl, &data).unwrap_err().kind,
            ErrorKind::Render,
            "{tpl}"
        );
    }

    // Row 16: Raw echo, @let, @code, @php.
    assert_eq!(
        e.check_str("{!! None !!}").unwrap_err().kind,
        ErrorKind::Check
    );
    assert_eq!(
        e.check_str("@let(x = 1)").unwrap_err().kind,
        ErrorKind::Check
    );
    assert_eq!(
        e.check_str("@code let x = 1; @endcode").unwrap_err().kind,
        ErrorKind::Check
    );
    assert_eq!(
        e.check_str("@php echo 1; @endphp").unwrap_err().kind,
        ErrorKind::Parse
    );

    // Row 17: Collections, ranges, destructuring patterns.
    for tpl in [
        "{{ [a, a] }}",
        "{{ (a, a) }}",
        "{{ ({[k]: a}) }}",
        "{{ 0..=2 }}",
        "@foreach((k, v) in rows)[v]@endforeach",
    ] {
        assert_eq!(
            e.check_str(tpl).unwrap_err().kind,
            ErrorKind::Check,
            "{tpl}"
        );
    }

    // Row 18: Calls and methods, including same-named data binding canaries.
    let canary_data = obj(json!({
        "name": "Ada",
        "n": 1.5,
        "round": "not-a-fn",
        "e": "not-a-fn",
        "nl2br": "not-a-fn",
        "json": "not-a-fn",
        "js": "not-a-fn",
    }));
    for tpl in [
        "{{ round(n) }}",
        "{{ e(name) }}",
        "{{ nl2br(name) }}",
        "{{ json(name) }}",
        "{{ js(name) }}",
        "{{ name.to_uppercase() }}",
    ] {
        assert_eq!(
            e.check_str(tpl).unwrap_err().kind,
            ErrorKind::Check,
            "{tpl}"
        );
        assert_eq!(
            e.render_str(tpl, &canary_data).unwrap_err().kind,
            ErrorKind::Check,
            "{tpl}"
        );
    }

    // Row 19: Operands on branch separators and closers rejected (never silently dropped).
    for tpl in [
        "@if(true)[a]@else(true)[b]@endif",
        "@if(true)[a]@endif(1)",
        "@unless(false)[a]@endunless(1)",
        "@foreach(x in rows)[a]@endforeach(1)",
        "@forelse(x in rows)[a]@empty[b]@endforelse(1)",
        "@forelse(x in rows)[a]@empty(true)[b]@endforelse",
    ] {
        let err = e.render_str(tpl, &empty).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Parse, "{tpl}: {}", err.message);
    }

    // Row 20: Unreachable / short-circuited forbidden operations still rejected with Check.
    let nonempty = obj(json!({"rows": [1], "x": "a"}));
    for tpl in [
        "@if(false){!! name !!}@endif",
        "@forelse(x in rows)[x]@empty{{ e(x) }}@endforelse",
        "{{ true || e(x) }}",
        "@checked(e(x))",
    ] {
        assert_eq!(
            e.render_str(tpl, &nonempty).unwrap_err().kind,
            ErrorKind::Check,
            "{tpl}"
        );
    }

    // Row 21: Includes, layouts, components, services, request conditions rejected with Check.
    for tpl in [
        "@include('row')",
        "@includeFirst(['row'])",
        "@extends('page')",
        "@each('row', rows, 'item', 'raw|empty')",
        "<x-card />",
        "@inject(service: Service)",
        "@auth[x]@endauth",
    ] {
        let err = e.check_str(tpl).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Check, "{tpl}");
        assert!(
            err.message.contains("<inline>:1:1"),
            "{tpl}: {}",
            err.message
        );
    }

    // Row 23: Sequence `{{ name }}` -> `{!! name !!}` -> `{{ name }}`.
    let seq_data = obj(json!({"name": "<b>"}));
    assert_eq!(e.render_str("{{ name }}", &seq_data).unwrap(), "&lt;b&gt;");
    assert_eq!(
        e.render_str("{!! name !!}", &seq_data).unwrap_err().kind,
        ErrorKind::Check
    );
    assert_eq!(e.render_str("{{ name }}", &seq_data).unwrap(), "&lt;b&gt;");

    // Row 25 & 26: Exact numeric equality & signed endpoints.
    assert_eq!(
        e.render_str(
            "{{ n }} / {{ n == 1.0 }} / {{ n != 1.0 }}",
            &obj(json!({"n": 1}))
        )
        .unwrap(),
        "1 / true / false"
    );
    assert_eq!(
        e.render_str(
            "{{ 1.0 == n }} / {{ 1.0 != n }} / {{ f == 1 }}",
            &obj(json!({"n": 1, "f": 1.0}))
        )
        .unwrap(),
        "true / false / true"
    );
    assert_eq!(
        e.render_str(
            "{{ n }} / {{ n == rounded }}",
            &obj(json!({"n": 9_007_199_254_740_993i64, "rounded": 9_007_199_254_740_992.0f64}))
        )
        .unwrap(),
        "9007199254740993 / false"
    );
    assert_eq!(
        e.render_str(
            "{{ min }} / {{ max }} / {{ max == two63 }}",
            &obj(json!({
                "min": i64::MIN,
                "max": i64::MAX,
                "two63": 9_223_372_036_854_775_808.0_f64,
            }))
        )
        .unwrap(),
        "-9223372036854775808 / 9223372036854775807 / false"
    );

    // Row 28: Unused out-of-range u64 integer rejected cold and warm at <inline>:1:1.
    let bad_u64 = obj(json!({"big": u64::MAX}));
    let bad_mid = obj(json!({"big": 9_223_372_036_854_775_808u64}));
    assert_eq!(e.render_str("", &empty).unwrap(), ""); // prime slot with empty source
    for bad in [&bad_u64, &bad_mid] {
        let err_warm = e.render_str("", bad).unwrap_err();
        assert_eq!(err_warm.kind, ErrorKind::Render);
        assert!(
            err_warm.message.contains("<inline>:1:1"),
            "{}",
            err_warm.message
        );

        let cold_env = env();
        let err_cold = cold_env.render_str("", bad).unwrap_err();
        assert_eq!(err_cold.kind, ErrorKind::Render);
        assert!(
            err_cold.message.contains("<inline>:1:1"),
            "{}",
            err_cold.message
        );
    }

    // Row 32: CRLF + Unicode scalar column diagnostics (cold and warm).
    let crlf_raw = "é\r\nβ {!! n !!}";
    let err_check = e.check_str(crlf_raw).unwrap_err();
    assert_eq!(err_check.kind, ErrorKind::Check);
    assert!(
        err_check.message.contains("<inline>:2:3"),
        "{}",
        err_check.message
    );
    let err_render = e.render_str(crlf_raw, &empty).unwrap_err();
    assert_eq!(err_render.kind, ErrorKind::Check);
    assert!(
        err_render.message.contains("<inline>:2:3"),
        "{}",
        err_render.message
    );

    let crlf_field = "é\r\nβ {{ n.field }}";
    let bad_recv = obj(json!({"n": 0}));
    let err_cold = e.render_str(crlf_field, &bad_recv).unwrap_err();
    assert_eq!(err_cold.kind, ErrorKind::Render);
    assert!(
        err_cold.message.contains("<inline>:2:6"),
        "{}",
        err_cold.message
    );
    let err_warm = e.render_str(crlf_field, &bad_recv).unwrap_err();
    assert_eq!(err_warm.kind, ErrorKind::Render);
    assert!(
        err_warm.message.contains("<inline>:2:6"),
        "{}",
        err_warm.message
    );
}

#[test]
fn body_position_cross_product_allowed_and_denied() {
    let e = env();

    // (name, wrapper_template, leading_literal, trailing_literal, data)
    let positions: [(&str, &str, &str, &str, Value); 8] = [
        ("root", "BODY", "", "", json!({})),
        ("if", "@if(on)BODY @endif", "", " ", json!({"on": true})),
        (
            "unless",
            "@unless(off)BODY @endunless",
            "",
            " ",
            json!({"off": false}),
        ),
        (
            "elseif",
            "@if(false)@elseif(on)BODY @endif",
            "",
            " ",
            json!({"on": true}),
        ),
        ("else", "@if(false)@else BODY @endif", " ", " ", json!({})),
        (
            "foreach",
            "@foreach(outer in items)BODY @endforeach",
            "",
            " ",
            json!({"items": [1]}),
        ),
        (
            "forelse_body",
            "@forelse(outer in items)BODY @empty\n@endforelse",
            "",
            " ",
            json!({"items": [1]}),
        ),
        (
            "forelse_empty",
            "@forelse(outer in items)@empty BODY @endforelse",
            " ",
            " ",
            json!({"items": []}),
        ),
    ];

    let skipped_positions: [(&str, &str, Value); 7] = [
        ("if_skipped", "@if(false)BODY @endif", json!({})),
        ("unless_skipped", "@unless(true)BODY @endunless", json!({})),
        (
            "elseif_skipped",
            "@if(true)@elseif(false)BODY @endif",
            json!({}),
        ),
        ("else_skipped", "@if(true)@else BODY @endif", json!({})),
        (
            "foreach_skipped",
            "@foreach(outer in empty_items)BODY @endforeach",
            json!({"empty_items": []}),
        ),
        (
            "forelse_body_skipped",
            "@forelse(outer in empty_items)BODY @empty\n@endforelse",
            json!({"empty_items": []}),
        ),
        (
            "forelse_empty_skipped",
            "@forelse(outer in one_item)@empty BODY @endforelse",
            json!({"one_item": [1]}),
        ),
    ];

    let allowed_witnesses: [(&str, &str, &str); 15] = [
        ("echo_lt", "{{ '<' }}", "&lt;"),
        ("legacy_lt", "{{{ '<' }}}", "&lt;"),
        ("text", "lit", "lit"),
        ("comment", "{{-- note --}}", ""),
        (
            "verbatim",
            "@verbatim@class('x')@endverbatim",
            "@class('x')",
        ),
        ("if_nested", "@if(flag)[Y]@endif", "[Y]"),
        ("unless_nested", "@unless(no)[N]@endunless", "[N]"),
        (
            "foreach_nested",
            "@foreach(inner in sub)[{{ inner }}]@endforeach",
            "[a]",
        ),
        (
            "forelse_nested",
            "@forelse(inner in sub)[{{ inner }}]@empty[none]@endforelse",
            "[a]",
        ),
        ("checked", "@checked(flag)", "checked"),
        ("selected", "@selected(flag)", "selected"),
        ("disabled", "@disabled(flag)", "disabled"),
        ("readonly", "@readonly(flag)", "readonly"),
        ("required", "@required(flag)", "required"),
        ("bool", "@bool(flag)", "true"),
    ];

    let denied_witnesses: [(&str, &str); 32] = [
        ("raw_echo", "{!! v !!}"),
        ("class_lit", "@class('x')"),
        ("class_var", "@class(v)"),
        ("style_lit", "@style('color:red')"),
        ("style_var", "@style(v)"),
        ("let", "@let(a = 1)"),
        ("code_stmt", "@code(let a = 1)"),
        ("code_block", "@code let a = 1; @endcode"),
        ("for_loop", "@for(i in 0..2)[{{ i }}]@endfor"),
        ("while_loop", "@while(flag)[x]@endwhile"),
        ("switch", "@switch(v)@case(1)[a]@endswitch"),
        ("isset", "@isset(v)[a]@endisset"),
        ("empty_cond", "@empty(v)[a]@endempty"),
        ("auth", "@auth[a]@endauth"),
        ("guest", "@guest[a]@endguest"),
        ("can", "@can('edit')[a]@endcan"),
        ("cannot", "@cannot('edit')[a]@endcannot"),
        ("canany", "@canany(['edit'])[a]@endcanany"),
        ("env", "@env('local')[a]@endenv"),
        ("production", "@production[a]@endproduction"),
        ("session", "@session('k')[a]@endsession"),
        ("context", "@context('k')[a]@endcontext"),
        ("error", "@error('k')[a]@enderror"),
        ("hassection", "@hasSection('s')[a]@endif"),
        ("sectionmissing", "@sectionMissing('s')[a]@endif"),
        ("hasstack", "@hasStack('s')[a]@endif"),
        ("include", "@include('row')"),
        ("extends", "@extends('layout')"),
        (
            "component",
            "<x-card :a=\"v\" {{ bag }}><x-slot:head>h</x-slot:head></x-card>",
        ),
        ("section", "@section('s')[a]@endsection"),
        ("push", "@push('s')[a]@endpush"),
        ("inject", "@inject(svc: Service)"),
    ];

    for (pos_name, wrapper, lead, trail, base_data) in &positions {
        for (w_name, witness, expected) in &allowed_witnesses {
            let tpl = wrapper.replace("BODY", witness);
            let mut data = obj(base_data.clone());
            data.insert("flag".into(), json!(true));
            data.insert("no".into(), json!(false));
            data.insert("sub".into(), json!(["a"]));
            let out = e
                .render_str(&tpl, &data)
                .unwrap_or_else(|err| panic!("{pos_name} x {w_name} failed: {}", err.message));
            assert_eq!(
                out,
                format!("{lead}{expected}{trail}"),
                "{pos_name} x {w_name}"
            );
        }

        for (w_name, witness) in &denied_witnesses {
            let tpl = wrapper.replace("BODY", witness);
            let err = e
                .check_str(&tpl)
                .expect_err(&format!("{pos_name} x {w_name} must fail"));
            assert_eq!(
                err.kind,
                ErrorKind::Check,
                "{pos_name} x {w_name}: {}",
                err.message
            );
        }
    }

    // Skipped bodies MUST still reject every denied witness with Check.
    for (pos_name, wrapper, base_data) in &skipped_positions {
        let data = obj(base_data.clone());
        for (w_name, witness) in &denied_witnesses {
            let tpl = wrapper.replace("BODY", witness);
            let err = e
                .render_str(&tpl, &data)
                .expect_err(&format!("skipped {pos_name} x {w_name} must fail"));
            assert_eq!(
                err.kind,
                ErrorKind::Check,
                "skipped {pos_name} x {w_name}: {}",
                err.message
            );
        }
    }
}

#[test]
fn expression_slot_matrix_denied_and_runtime_type_errors() {
    let e = env();
    let slots: [(&str, &str); 18] = [
        ("echo", "{{ EXPR }}"),
        ("legacy_echo", "{{{ EXPR }}}"),
        ("if", "@if(EXPR)[a]@endif"),
        ("unless", "@unless(EXPR)[a]@endunless"),
        ("elseif", "@if(false)@elseif(EXPR)[a]@endif"),
        ("foreach", "@foreach(x in EXPR)[a]@endforeach"),
        ("forelse", "@forelse(x in EXPR)[a]@empty[b]@endforelse"),
        ("checked", "@checked(EXPR)"),
        ("selected", "@selected(EXPR)"),
        ("disabled", "@disabled(EXPR)"),
        ("readonly", "@readonly(EXPR)"),
        ("required", "@required(EXPR)"),
        ("bool", "@bool(EXPR)"),
        ("field_recv", "{{ (EXPR).a }}"),
        ("index_recv", "{{ (EXPR)[0] }}"),
        ("index_key", "{{ arr[EXPR] }}"),
        ("unary_not", "{{ !(EXPR) }}"),
        ("bin_rhs_short", "{{ true || (EXPR) }}"),
    ];

    let denied_exprs: [(&str, &str); 20] = [
        ("list", "[1, 2]"),
        ("tuple", "(1, 2)"),
        ("map", "({a: 1})"),
        ("computed_map", "({[k]: 1})"),
        ("range_excl", "0..2"),
        ("range_incl", "0..=2"),
        ("call", "foo(1)"),
        ("method", "a.len()"),
        ("opt_method", "a?.len()"),
        ("qualified_path", "Foo::BAR"),
        ("negate", "-1"),
        ("add", "1 + 2"),
        ("sub", "1 - 2"),
        ("mul", "1 * 2"),
        ("div", "1 / 2"),
        ("rem", "1 % 2"),
        ("lt", "1 < 2"),
        ("le", "1 <= 2"),
        ("gt", "1 > 2"),
        ("ge", "1 >= 2"),
    ];

    let extra_denied: [(&str, &str); 7] = [
        ("xor", "true ^ false"),
        ("cast", "1 as f64"),
        ("try", "a?"),
        ("if_expr", "if true { 1 } else { 2 }"),
        ("closure_block", "|x| { let y = x; y }"),
        ("match_expr", "match a { _ => 1 }"),
        ("closure", "|x| x"),
    ];

    for (slot_name, template) in &slots {
        for (expr_name, expr) in denied_exprs.iter().chain(extra_denied.iter()) {
            let src = template.replace("EXPR", expr);
            let err = e
                .check_str(&src)
                .expect_err(&format!("{slot_name} x {expr_name} (`{src}`) must fail"));
            assert_eq!(
                err.kind,
                ErrorKind::Check,
                "{slot_name} x {expr_name} (`{src}`): {}",
                err.message
            );
        }
    }

    // Mismatched scalar category equality and collection equality return Render.
    let data = obj(json!({
        "s": "1",
        "n": 1,
        "neg": -1,
        "b": true,
        "arr": [1],
        "obj": {"a": 1},
    }));
    for expr in [
        "None == ''",
        "1 == '1'",
        "true == 1",
        "arr == arr",
        "obj == obj",
        "arr != obj",
        "None != false",
    ] {
        let tpl = format!("{{{{ {expr} }}}}");
        assert_eq!(
            e.render_str(&tpl, &data).unwrap_err().kind,
            ErrorKind::Render,
            "{expr}"
        );
    }

    // Wrong types in optional/coalesce context are still Render errors (NOT null).
    for tpl in [
        "{{ n?.field ?? 'x' }}",
        "{{ n?.[0] ?? 'x' }}",
        "{{ arr[neg] }}",
        "{{ arr['0'] }}",
        "{{ obj[0] }}",
        "{{ !n }}",
        "{{ n && true }}",
        "{{ false || n }}",
        "@if(n)[a]@endif",
        "@checked(n)",
    ] {
        assert_eq!(
            e.render_str(tpl, &data).unwrap_err().kind,
            ErrorKind::Render,
            "{tpl}"
        );
    }

    // Extreme finite floats format in full without truncation.
    for val in [1e100_f64, 1e-100_f64, f64::MAX, -5e-324_f64] {
        let fdata = obj(json!({ "f": val }));
        assert_eq!(e.render_str("{{ f }}", &fdata).unwrap(), format!("{val}"));
    }
}
