#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    error::ErrorKind,
    loader::MemoryLoader,
    value::{Value, ValueMap},
};
use serde::Serialize;
use serde_json::json;

#[test]
fn implicit_callback_can_install_legacy_child_limits() {
    let child = Environment::builder(MemoryLoader::new().view("child", "12345")).build();
    let env = Environment::builder(MemoryLoader::new().view("parent", "@child()"))
        .directive_fn("child", move |_, _, cx| {
            assert!(cx.request().budget.is_none());
            let request = cx
                .request()
                .clone()
                .with_budget(RenderBudget::new(Limits::default().with_output(3)));
            child
                .render_layers("child", [ValueMap::new()], &request, None)
                .map(|_| ())
        })
        .unwrap()
        .build();
    let error = env.render("parent", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(error.message.starts_with("render output limit exceeded"));
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("show")]
struct Calendar {
    #[shape(display = "month")]
    month: String,
}

#[test]
fn join_uses_the_registered_object_display() {
    let env = Environment::builder(MemoryLoader::new().view("show", "{{ [month].join(', ') }}"))
        .stringable("month", |_| "December".into())
        .build();
    assert_eq!(
        env.render_model(&Calendar { month: "12".into() }).unwrap(),
        "December"
    );
}

#[test]
fn equal_length_swap_terms_keep_large_valid_text() {
    let env =
        Environment::builder(MemoryLoader::new().view("page", "{{ subject.swap(terms) }}")).build();
    let text = "x".repeat(552_000);
    let terms = (0..128)
        .map(|index| (format!("{index:04}"), json!("changed")))
        .collect::<serde_json::Map<_, _>>();
    assert_eq!(
        env.render_json("page", &json!({ "subject": text, "terms": terms }))
            .unwrap(),
        text
    );
}

#[test]
fn byte_regex_stages_can_rejoin_utf8() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@for(i in 0..10){{ subject.replace_matches(patterns, '') }}@endfor",
    ))
    .build();
    let data = json!({ "subject": "é!", "patterns": [r"/\xC3/", r"/\xA9/"] });
    assert_eq!(env.render_json("page", &data).unwrap(), "!".repeat(10));
}

#[test]
fn byte_regex_stages_preserve_numbered_captures() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "{{ subject.replace_matches(patterns, replacements) }}",
    ))
    .build();
    let data = json!({
        "subject": "éé!",
        "patterns": [r"/\xC3/", r"/(\xA9)(!?)/", r"/\xA9/"],
        "replacements": ["", r"[${2}\1]", ""]
    });
    assert_eq!(env.render_json("page", &data).unwrap(), "[][!]");
}

#[test]
fn string_precision_retains_legacy_output_ceiling() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "{{ php::sprintf('%.100s','Tea') }}"),
    )
    .options(Options::default().with_limits(Limits::default().with_output(32)))
    .build();
    let error = env.render("page", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error
            .message
            .starts_with("render output limit exceeded while evaluating text")
    );
}

#[test]
fn string_precision_is_not_output_and_allocations_are_not_writes() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@for(i in 0..1024){{ php::sprintf('%.65536s', 'Tea') }}@endfor",
            )
            .view(
                "repeat",
                "1234567890@code let s = str::repeat('x', 30); @endcode",
            ),
    )
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "Tea".repeat(1024)
    );

    let request =
        RequestContext::default().with_budget(RenderBudget::new(Limits::default().with_output(32)));
    assert_eq!(
        env.render_layers("repeat", [ValueMap::new()], &request, None)
            .unwrap(),
        "1234567890"
    );
}

#[test]
fn staged_string_helpers_preserve_output_and_empty_behavior() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "{{ str::replace('tEa', 'coffee', 'Tea tea TEA', false) }}|",
            "{{ 'abbb ♥♥'.deduplicate_with(['ab', '♥']) }}|",
            "{{ 'abc'.deduplicate_with(['', 'a']) }}|",
            "{{ 'abc'.deduplicate_with(['a', '']) }}|",
            "{{ str::contains_all('abc', []) }}|",
            "{{ str::starts_with('abc', ['', 'a']) }}"
        ),
    ))
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "coffee coffee coffee|ab ♥|||false|true",
    );
}

/// Diff the WP63-PROBE lines from this test on the release tag and the current tree.
#[test]
fn differential_helper_table() {
    println!();
    type Rendered = oxblade::error::Result<String>;

    fn record(name: &str, result: Rendered, expect_error: bool) {
        assert_eq!(result.is_err(), expect_error, "{name}: {result:?}");
        let expected = match name {
            "tight output typed display" => Some("0123456789abcdef20"),
            "tight output slot" => Some("0123456789abcdef30"),
            "callbacks with raw regex intermediates" => Some("é"),
            "interior unmatched regex capture" => Some("b||b"),
            "unequal map sizes" => Some("false"),
            "errors" => Some(
                "2|true|true|false|&lt;first&gt;||&lt;first&gt;,other|&lt;first&gt;,other,last|&lt;first&gt;",
            ),
            _ => None,
        };
        if let Some(expected) = expected {
            assert_eq!(result.as_deref().unwrap(), expected, "{name}");
        }
        let result = match result {
            Ok(output) => json!({"output": output}),
            Err(error) => json!({
                "kind": format!("{:?}", error.kind),
                "message": error.message,
                "span": format!("{:?}", error.span),
                "chain": format!("{:?}", error.chain),
                "help": error.help,
            }),
        };
        println!("WP63-PROBE {}", json!([name, result]));
    }

    fn bounded(output: usize) -> Options {
        Options::default().with_limits(Limits::default().with_output(output))
    }

    let text = json!({
        "large": "x".repeat(65_536),
        "rows": (0..16_384).collect::<Vec<_>>(),
        "subject": "é",
        "colon": [r"/(?=\xA9)/", "/:/"],
        "bad_capture": [r"/\xC3/", r"/\xA9/"],
        "bad_output": [r"/^(?=.)/", r"/(?=\xA9)/"],
    });
    let long_map = (0..100_001)
        .map(|index| (format!("key{index}"), json!(index)))
        .collect::<serde_json::Map<_, _>>();
    let map_data = json!({"small": {"one": 1}, "large": long_map});
    let map_options = Options::default().with_limits(Limits::default().with_expansion(210_000));
    let env = Environment::builder(
        MemoryLoader::new()
            .view("map-size", "{{ small == large }}")
            .view("map-size-legacy-left-cap", "{{ large == small }}"),
    )
    .options(map_options)
    .build();
    record(
        "unequal map sizes",
        env.render_json("map-size", &map_data),
        false,
    );
    record(
        "legacy left map entry cap",
        env.render_json("map-size-legacy-left-cap", &map_data),
        true,
    );

    let notice = format!("Note{}", "x".repeat(18_000));
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@for(i in 0..4096){{ if filled(notice) { 'notice ready|' } else { '' } }}@endfor",
    ))
    .build();
    let result = env.render_json("page", &json!({"notice": notice}));
    assert_eq!(result.as_ref().unwrap().len(), 53_248);
    record("filled notice in 4096 rows", result, false);

    let data = json!({
        "nested": "[".repeat(511) + "0" + &"]".repeat(511),
        "too_deep": "[".repeat(512) + "0" + &"]".repeat(512),
        "large_exponent": " 1e9999 ",
        "emoji": r#""\ud83d\ude42""#,
        "lone": r#""\ud83d""#,
        "ascii": "Aé aé AÉ",
        "rules": ["", "aé", "!", ""],
        "replacements": ["skip", "!", "ok", "skip"],
        "subjects": {"08": "Aé aé AÉ", "name": false, "int": 1},
        "empty_terms": vec![""; 8192],
        "array_subject": vec!["A"; 4096],
    });
    let ready = json!({"notice": format!("Ready\n{}", "x".repeat(18_000))});
    let template = "@for(i in 0..4096)<td>{{ str::before(notice, '\\n') }}</td>@endfor";
    let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    let result = env.render_json("page", &ready);
    assert_eq!(result.as_ref().unwrap().len(), 57_344);
    assert_eq!(result.as_ref().unwrap(), &"<td>Ready</td>".repeat(4096));
    record("Ready headline in 4096 rows", result, false);

    let policy = json!({
        "rows": (0..10_000).collect::<Vec<_>>(),
        "policy": format!("Please review policies {}", "section ".repeat(14_000)),
    });
    let template =
        "@foreach(row in rows)<tr><td>{{ row }}</td><td>{{ policy.words(3) }}</td></tr>@endforeach";
    let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    let result = env.render_json("page", &policy);
    let expected: String = (0..10_000)
        .map(|row| format!("<tr><td>{row}</td><td>Please review policies...</td></tr>"))
        .collect();
    assert_eq!(result.as_ref().unwrap().len(), 558_890);
    assert_eq!(result.as_ref().unwrap(), &expected);
    record(
        "policy words in 10000 rows",
        result.map(|text| text.len().to_string()),
        false,
    );

    let forget = json!({
        "rows": (0..12_000).collect::<Vec<_>>(),
        "remove": (0..3_000).collect::<Vec<_>>(),
        "nested": [{"a":"keep"}, {"x.y": 1, "x": {"y": 2, "z": 3}}, ["p", "q", "r"], "tail"],
        "keyed": {"a.b": 1, "a": {"b": 2, "c": 3}, "z": 4},
    });
    let template = concat!(
        "{{ json([arr::forget(rows, remove).first(), arr::forget(rows, remove).len(), ",
        "arr::forget(nested, ['0','2.1','1.x.y','1.x.y','00','2.0','0.a']), ",
        "arr::forget(keyed, ['a.b','a.b','z']), arr::forget(keyed, ['a','a.c'])]) }}",
    );
    let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    record(
        "bulk forget preserves original indices and path order",
        env.render_json("page", &forget),
        false,
    );

    let template = r#"{{ json([
        ' one, two three '.words(2), 'a b c'.words(1), 'a᠎b c'.words(1),
        'a\0 b c'.words(1), 'a b c'.words(0), 'a b c'.words(65536),
        '東京です'.limit(3), 'leading plain words'.limit(8, '!', true),
        '東京 Words later'.limit(4, '!', true), '    One two three'.limit(8, '!', true),
        '<b>Visit Lisbon</b>'.limit(8, '!', true), 'a b '.limit(9, '!', true),
        'x\nlarge'.excerpt('x'), 'tail\n'.excerpt('tail'), 'a\nb'.excerpt('a\nb'),
        'AaAA'.replace('A','b'), 'aaaaa'.replace('aa',''), 'é猫'.replace('','!'),
        'ZG E='.from_base64(true), php::base64_decode('Zg= A', true),
        '==='.from_base64(true), php::base64_decode('YQ', true),
        php::json_decode('{"x":"a\\u0000b","y": -1e2}', true)
    ]) }}"#;
    let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    record(
        "metered prefix and replacement edge cases",
        env.render_json("page", &json!({})),
        false,
    );

    let env =
        Environment::builder(MemoryLoader::new().view("page", "{{ str::limit(3, -1) }}")).build();
    record(
        "limit validates width before subject",
        env.render_json("page", &json!({})),
        true,
    );

    let template = r#"{{ json([
        str::parse_callback('Controller@show@extra', 'default'),
        str::parse_callback('Model@anonymous\0/file', 'run'),
        str::parse_callback('Model@anonymous\0/file@run', 'default'),
        str::parse_callback('Controller@'), str::parse_callback('NoMethod'),
        php::wordwrap('a!b c', 2, '!', true), 'a!b c'.word_wrap(2, '!', true),
        php::wordwrap('éé é', 2, '🙂', true), str::word_wrap('猫a]馬 b', 2, ']', true),
        str::word_wrap('a\0\0b\0 c', 2, '|x|', true),
        str::word_wrap('猫\0\0a\0 b', 2, '|x|', true),
        php::strtolower('CAFÉ'), php::strtoupper('café'),
        php::ucfirst('élan'), php::lcfirst('HELLO'), php::ucwords('é foo-bar', '- ')
    ]) }}"#;
    let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
    record(
        "callback, word wrapping and PHP case metering preserves output",
        env.render_json("page", &json!({})),
        false,
    );

    let directional = json!({
        "search": "あああ! ab[Ready][Other]z",
        "rules": (0..64).map(|id| format!("missing-{id}")).collect::<Vec<_>>(),
        "labels": vec!["a"; 128],
    });
    let cases = [
        (
            "directional and overlapping selectors",
            "{{ json(['abc'.before(''), 'abc'.after(''), 'abc'.before_last(''), 'abc'.after_last(''), 'あああ!'.before_last('ああ'), 'あああ!'.after_last('ああ'), search.between('[', ']'), search.between_first('[', ']'), 'abc]'.between('[', ']'), 'abc'.before('missing')]) }}",
            false,
        ),
        (
            "replace one occurrence and affixes",
            "{{ json(['aaa'.replace_first('aa','Z'), 'aaa'.replace_last('aa','Z'), 'aaa'.replace_start('aa','Z'), 'aaa'.replace_end('aa','Z'), 'aaa'.replace_end('','Z')]) }}",
            false,
        ),
        (
            "literal and unicode splitters",
            "{{ json([php::explode('aa','aaaaa',-1), php::explode('aa','aaaaa',0), php::explode('aa','aaaaa',2), 'a,b,c'.explode(',',-1), 'éx'.split(''), 'a,,'.split(','), php::mb_str_split('é猫a',2), php::implode(',', ['a',None,'é'])]) }}",
            false,
        ),
        (
            "split argument order and empty separator",
            "{{ php::explode('', 'Ready') }}",
            true,
        ),
        (
            "bounded byte count and positions",
            "{{ json([php::substr_count('ééx','é',1,-1), php::substr_count('aaaa','aa',1,3), php::substr_count('aaaa','aa',4,0), 'ééx'.substr_count('x',-1,1), 'éax'.position('x',-1), 'éax'.position('a',1,'binary'), 'éax'.position('x',2,'UTF-8'), 'éax'.position('',-2)]) }}",
            false,
        ),
        (
            "out of range count error",
            "{{ php::substr_count('éx','x',1,3) }}",
            true,
        ),
        (
            "out of range character offset",
            "{{ 'éx'.position('x',3) }}",
            true,
        ),
        (
            "length-rejected PHP replacement rules",
            "{{ json([php::str_replace(rules,'x',labels).len(),php::str_ireplace(rules,'x',labels).first()]) }}",
            false,
        ),
    ];
    for (name, template, error) in cases {
        let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
        record(name, env.render_json("page", &directional), error);
    }

    let cases = [
        (
            "empty PHP search rules against an array",
            "{{ php::str_ireplace(empty_terms, 'wrong', array_subject).first() }}",
        ),
        (
            "JSON recognition without numeric conversion",
            "{{ json([str::is_json(nested),str::is_json(too_deep),str::is_json(large_exponent),str::is_json(emoji),str::is_json(lone)]) }}",
        ),
        (
            "ASCII-folded PHP replacement with empty rule pairing",
            "{{ json(php::str_ireplace(rules,replacements,subjects)) }}|{{ php::str_ireplace('aé','!',ascii) }}",
        ),
        (
            "numeric and loose comparison early exits",
            "{{ json([php::loose_eq(true, 'x'), php::loose_eq({x:'01',y:None},{y:None,x:1}), php::is_numeric('1.5e+02'), php::intval('  +12ab'), php::floatval('1e+rest')]) }}",
        ),
        (
            "comparison and substring early exits",
            "{{ json([str::starts_with('straße','str'),str::ends_with('straße','ße'),str::contains('abcab','cab'),str::is('a*c','abc'),str::is('*','abc'),'a'.cmp('z')]) }}",
        ),
    ];
    for (name, template) in cases {
        let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
        record(name, env.render_json("page", &data), false);
    }

    let cases = [
        ("raw PHP substr", r"php::substr(large, 0, 1)"),
        ("Laravel substr", r"str::substr(large, 0, 1)"),
        (
            "explicit byte encoding",
            r"str::substr(large, -1, 1, '8bit')",
        ),
        (
            "fluent substr and case mapping",
            r"large.substr(0, 1).upper().lower()",
        ),
        ("multibyte substr", r"php::mb_substr(large, 0, 1)"),
        ("multibyte width trim", r"php::mb_strimwidth(large, 0, 1)"),
        ("display-width limit", r"str::limit(large, 1, '')"),
        ("limit preserving words", r"large.limit(1, '', true)"),
        ("character indexing", r"large.char_at(-1)"),
        ("first characters", r"large.take(1)"),
        ("last characters", r"large.take(-1)"),
        ("sprintf integer precision", r"php::sprintf('%.65536d', 7)"),
        ("sprintf string precision", r"php::sprintf('%.65536s', 'x')"),
        ("borrowed collection metadata", r"rows.len()"),
    ];
    for (name, expression) in cases {
        let template = format!("@for(i in 0..1024){{{{ {expression} }}}}@endfor");
        let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
        record(name, env.render_json("page", &text), false);
    }

    // These are also checked in the focused tests where a single expected value
    // usefully describes the compatibility boundary.
    let options = bounded(32);
    let env = Environment::builder(
        MemoryLoader::new()
            .view("show", "0123456789abcdef{{ month.pad_right(20).len() }}")
            .view("page", "0123456789abcdef<x-probe>Tea</x-probe>")
            .view("components.probe", "{{ slot.pad_right(30).len() }}"),
    )
    .stringable("month", |_| "December".into())
    .options(options)
    .build();
    record(
        "tight output typed display",
        env.render_model(&Calendar { month: "12".into() }),
        false,
    );
    record(
        "tight output slot",
        env.render("page", ValueMap::new()),
        false,
    );

    let bags = json!({
        "first": ["<first>", "other"],
        "empty": [],
        "last": ["last"],
    });
    let malformed = json!({"ok": ["exists"], "wrong": 42});
    let request = RequestContext::default().with_errors(ValueMap::from([
        ("default".into(), Value::Json(&bags)),
        ("bad".into(), Value::Json(&malformed)),
    ]));
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "errors",
                concat!(
                    "{{ [errors, errors].unique().len() }}|{{ errors.any() }}|",
                    "{{ errors.has('first') }}|{{ errors.has('missing') }}|",
                    "{{ errors.first('first') }}|{{ errors.first('empty') }}|",
                    "{{ errors.get('first').join(',') }}|{{ errors.all().join(',') }}|",
                    "@error('first'){{ message }}@enderror"
                ),
            )
            .view("bad-errors", "{{ errors.bag('bad').any() }}")
            .view("no-count", "{{ errors.count() }}"),
    )
    .build();
    for (name, error) in [("errors", false), ("bad-errors", true), ("no-count", true)] {
        record(
            name,
            env.render_layers(name, [ValueMap::new()], &request, None),
            error,
        );
    }

    for (name, template, error) in [
        (
            "interior unmatched regex capture",
            "{{ 'b'.replace_matches(['/(a)?(b)/','/z/'], |hit| hit.join('|')) }}",
            false,
        ),
        ("wildcard checks pattern first", "{{ str::is(1, 2) }}", true),
        (
            "wildcard checks subject before flags",
            "{{ str::is('*', 2, 'invalid') }}",
            true,
        ),
        (
            "native regex checks subject before pattern",
            "{{ str::is_match(1, 2) }}",
            true,
        ),
        (
            "replace checks subject before flags",
            "{{ str::replace(1, 2, 3, 'invalid') }}",
            true,
        ),
        (
            "PHP replacement scalar/list validation",
            "{{ php::str_replace('a', ['b'], 'a') }}",
            true,
        ),
        (
            "PHP staged replacements preserve ordering and coercion",
            "{{ json(php::str_replace(['a', 'b', '', 3], ['b', 'C', '!'], {'0': 'ab3', '08': false, 'k': [1]})) }}|{{ php::str_ireplace(['é', 'a', 'B'], ['b', 'b', '!'], 'Aé Éb') }}",
            false,
        ),
        (
            "PHP multibyte offset range error",
            "{{ php::mb_substr('é', -9223372036854775807 - 1, 1) }}",
            true,
        ),
        (
            "signed and encoded slice parity",
            "{{ json(['é猫z'.substr(-7, -1), 'é猫z'.substr(2, -2), 'é猫z'.char_at(-4), 'é猫z'.char_at(-3), str::substr('é猫z', -1, 1, 'UTF8'), php::mb_substr('é猫z', -2, -1), php::mb_strimwidth('é猫z', -2, -1), str::limit(' <b>Tea</b> time', 7, '!', true)]) }}",
            false,
        ),
        (
            "callbacks with raw regex intermediates",
            "{{ subject.replace_matches(colon, |hit| if hit[0] == '' { ':' } else { '' }) }}",
            false,
        ),
        (
            "callbacks validate individual captures",
            "{{ subject.replace_matches(bad_capture, |_hit| '') }}",
            true,
        ),
        (
            "raw regex validates final result",
            "{{ subject.replace_matches(bad_output, |_hit| ':') }}",
            true,
        ),
        (
            "optional captures and lookarounds",
            "{{ 'ab ab'.replace_matches(['/(?=(a))/', '/(a)(b)?/'], |hit| if hit.len() == 1 { '' } else { '[' + hit[1] + ']' }) }}",
            false,
        ),
        (
            "literal regex pattern limit",
            "{{ 'aab'.replace_matches(['/a/', '/b/'], ['b', 'c'], 1) }}",
            false,
        ),
        (
            "query path encoding",
            "{{ {'a b': { 'é': [true, false, None, '<&'] }, '0': ''}.query() }}",
            false,
        ),
        (
            "set comparisons and strict selection",
            "{{ json([[[1], [1], [2]].unique(), [1,2,3].diff([2]), [1,2,3].intersect([2,4]), [{x: 1}, {x: '1'}].where('x', 1), [{x: 1}].where_in('x', [1])]) }}",
            false,
        ),
        (
            "ordering and grouping",
            "{{ json([[3,1,2].sort(), [{n: 2}, {n: 1}].sort_by('n'), [{n: 'a'}, {n: 'a'}].group_by('n'), [{n: 'a'}].key_by('n'), [1,2,3].chunk(2)]) }}",
            false,
        ),
        (
            "array paths and recursive copies",
            "{{ json([arr::get({a: {b: 2}}, 'a.b'), arr::has({a: {b: 2}}, 'a.b'), {a: {b: 2}}.dot(), [[1], [2]].flatten(), [1].merge([2,3]), {a: 1}.replace({a: 2}), {a: {b: 2}}.get('a.b')]) }}",
            false,
        ),
        (
            "mutation and ranges",
            "@code let mut rows = [1]; rows.push(2); @endcode{{ json([rows, collection::range(1, 3), collection::times(3), php::array_fill(1, 2, 'x')]) }}",
            false,
        ),
        (
            "aggregation and callbacks",
            "{{ json([[1,2,3].sum(), [1,2,3].avg(), [1,2,3].min(), [1,2,3].max(), [1,2,3].map(|n| n * 2).filter(|n| n > 2), [1,2].join(',')]) }}",
            false,
        ),
        (
            "encoding, comparison and fallback",
            "{{ json([{x: 'é<&'}, [1, 2] == [1, 2], Some('x').unwrap_or('y'), blank(' '), filled('Hi'), empty(None)]) }}|{{ js({'x': '<&'}) }}|@json(['<&'])|@js(['<&'])",
            false,
        ),
        (
            "translation replacements",
            "{{ __(':name :NAME :Name', {name: 'tea'}) }}|{{ trans_choice('One :count|Many :count', 2, {}) }}",
            false,
        ),
        (
            "character-chain namespace parity",
            "{{ str::of('abc').substr(0, 1) }}",
            true,
        ),
        (
            "PHP byte slice splits a scalar",
            "{{ php::substr(subject, 0, 1) }}",
            true,
        ),
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
        record(name, env.render_json("page", &text), error);
    }

    fn collection_argument(value: &serde_json::Value, path: String) -> String {
        if let Some(callback) = value["$callback"].as_str() {
            return match callback {
                "add" | "plus_index" => "|a, b| a + b",
                "around" => "|value| [value, -value]",
                "case_insensitive" => "|a, b| a.to_string().to_ascii_lowercase().cmp(b.to_string().to_ascii_lowercase())",
                "descending" => "|a, b| b.to_string().cmp(a.to_string())",
                "even" => "|value| value % 2 == 0",
                "fallback" => "| | 'fallback'",
                "fold" => "|acc, value, key| format('{}{}{}', acc, key, value)",
                "identity" => "|value| value",
                "key_b" => "|_, key| key == 'b'",
                "pairs" => "|value, key| {[key.to_string()]: value * 2}",
                "parity_groups" => "|value| if value % 2 == 0 { {even: value} } else { {odd: value} }",
                "positive" => "|value| value > 0",
                "same_bucket" => "|value, _, group| value == group.last()",
                "size" => "|value| value.len()",
                "spread_fold" => "|a, b, value| [a + value, b + 1]",
                "twice" => "|value| value * 2",
                _ => panic!("missing recipe for collection fixture callback {callback}"),
            }
            .into();
        }
        if let Some(items) = value.as_array()
            && items.iter().any(|item| item.get("$callback").is_some())
        {
            let items = items
                .iter()
                .enumerate()
                .map(|(index, item)| collection_argument(item, format!("{path}[{index}]")))
                .collect::<Vec<_>>();
            return format!("[{}]", items.join(", "));
        }
        path
    }

    // Exercise the collection fixtures through the metered template dispatcher.
    // Represent the fixture callback recipes as template closures.
    for (index, line) in include_str!("../../../conformance/collections/laravel13.jsonl")
        .lines()
        .enumerate()
    {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let args = row["args"].as_array().unwrap();
        let name = row["method"].as_str().unwrap();
        let surface = row["surface"].as_str().unwrap();
        let mut args = args
            .iter()
            .enumerate()
            .map(|(i, value)| collection_argument(value, format!("probe_args[{i}]")))
            .collect::<Vec<_>>();
        let target = match surface {
            "method" => format!("probe_input.{name}"),
            "arr" => {
                args.insert(0, "probe_input".into());
                format!("arr::{name}")
            }
            "collection" => format!("collection::{name}"),
            _ => panic!("unknown collection fixture surface: {surface}"),
        };
        let template = format!("{{{{ json({target}({})) }}}}", args.join(", "));
        let data = json!({"probe_input": row["input"], "probe_args": row["args"]});
        let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
        let result = env.render_json("page", &data);
        // Some direct-bridge fixtures assume dispatch or argument forms that
        // are not available in a template. Compare those diagnostics as well.
        let error = result.is_err();
        record(
            &format!("collection fixture {index} {surface}::{name}"),
            result,
            error,
        );
    }

    macro_rules! fixture {
        ($folder:literal) => {{
            let mut data = serde_json::from_str::<serde_json::Value>(include_str!(concat!(
                "../../../conformance/cases/",
                $folder,
                "/data.json"
            )))
            .unwrap();
            if $folder == "formatting/php-values-and-numbers" {
                // The conformance runner normally decodes this tagged integer.
                data["huge"] = json!(i64::MAX);
            }
            let template = include_str!(concat!(
                "../../../conformance/cases/",
                $folder,
                "/template.blade.html"
            ));
            let env = Environment::builder(MemoryLoader::new().view("page", template))
                .clock(std::sync::Arc::new(|| {
                    "2026-12-04T12:00:00+00:00[UTC]".parse().unwrap()
                }))
                .build();
            record($folder, env.render_json("page", &data), false);
        }};
    }
    fixture!("formatting/str-transform");
    fixture!("formatting/str-search");
    #[cfg(feature = "markdown")]
    fixture!("formatting/str-regex-and-markdown");
    fixture!("formatting/str-identifiers");
    fixture!("formatting/php-values-and-numbers");
    fixture!("formatting/php-strings");
    fixture!("formatting/php-escaping-and-codecs");
    fixture!("issue-31/php-functions");
    fixture!("issue-31/decoded-object-iteration");
    fixture!("wp53/common-collection-methods");
    fixture!("wp54/collection-key-paths");
}

#[test]
fn errors_has_first_and_error_directive_match_laravel_message_bag() {
    let empty_first = json!({"email": ["", "later"]});
    let only_empty = json!({"email": [""]});
    let two_fields = json!({"email": ["bad"], "name": ["req"]});
    let wildcard = json!({
        "user.email": ["bad email"],
        "user.name": ["bad name"],
        "items.0.code": ["bad code"],
        "User.Caps": ["caps"],
    });
    let wildcard_empty_first = json!({
        "user.a": [""],
        "user.b": ["bad b"],
    });
    let wildcard_empty_arr = json!({
        "user.a": [],
        "user.b": ["bad b"],
    });
    let wildcard_literal = json!({
        "user.*": ["literal"],
        "user.email": ["matched"],
    });
    let empty_bag = json!({"email": []});
    let zero_string = json!({"count": ["0"]});

    let render = |bag: &serde_json::Value, template: &str| {
        let request = RequestContext::default()
            .with_errors(ValueMap::from([("default".into(), Value::Json(bag))]));
        let env = Environment::builder(MemoryLoader::new().view("v", template)).build();
        env.render_layers("v", [ValueMap::new()], &request, None)
    };

    // Empty first message suppresses has() and @error, while has(None)/has([]) follow any().
    assert_eq!(
        render(
            &only_empty,
            "A @error('email') E @else N @enderror B|{{ errors.has('email') }}|{{ errors.has(None) }}|{{ errors.has([]) }}|{{ errors.has([None]) }}|{{ errors.first() }}"
        )
        .unwrap(),
        "A  N  B|false|true|true|false|"
    );
    assert_eq!(
        render(
            &empty_first,
            "{{ errors.has('email') }}|@error('email') E @else N @enderror|{{ errors.first('email') }}"
        )
        .unwrap(),
        "false| N |"
    );
    assert_eq!(
        render(
            &empty_bag,
            "{{ errors.has('email') }}|{{ errors.has(None) }}|{{ errors.has([]) }}|{{ errors.first() }}"
        )
        .unwrap(),
        "false|false|false|"
    );

    // Variadic keys and list keys require every key's first message to be non-empty.
    assert_eq!(
        render(
            &two_fields,
            "{{ errors.has('email', 'name') }}|{{ errors.has('email', 'missing') }}|{{ errors.has(['email', 'name']) }}|{{ errors.has(['email', 'missing']) }}|{{ errors.has(None) }}|{{ errors.has([None]) }}|{{ errors.first() }}|{{ errors.first(None) }}"
        )
        .unwrap(),
        "true|false|true|false|true|true|bad|bad"
    );

    // Wildcard keys follow Str::is (case-sensitive, bag insertion order), and @error binds message.
    assert_eq!(
        render(
            &wildcard,
            "{{ errors.has('user.*') }}|{{ errors.has('user.*', 'items.*.code') }}|{{ errors.has('user.*', 'missing') }}|{{ errors.has('User.*') }}|{{ errors.has('user.Caps') }}|{{ errors.first('user.*') }}|@error('user.*'){{ message }}@enderror|@error('items.*.code'){{ message }}@enderror"
        )
        .unwrap(),
        "true|true|false|true|false|bad email|bad email|bad code"
    );

    // First matching wildcard field with empty string suppresses has() and @error;
    // empty message list is skipped in favor of the next matching field.
    assert_eq!(
        render(
            &wildcard_empty_first,
            "{{ errors.has('user.*') }}|{{ errors.first('user.*') }}|@error('user.*') {{ message }} @else N @enderror"
        )
        .unwrap(),
        "false|| N "
    );
    assert_eq!(
        render(
            &wildcard_empty_arr,
            "{{ errors.has('user.*') }}|{{ errors.first('user.*') }}|@error('user.*'){{ message }}@enderror"
        )
        .unwrap(),
        "true|bad b|bad b"
    );

    // Exact key takes precedence over wildcard matching.
    assert_eq!(
        render(
            &wildcard_literal,
            "{{ errors.has('user.*') }}|{{ errors.first('user.*') }}|@error('user.*'){{ message }}@enderror"
        )
        .unwrap(),
        "true|literal|literal"
    );

    // "0" is non-empty (matches PHP's !== '').
    assert_eq!(
        render(
            &zero_string,
            "{{ errors.has('count') }}|@error('count'){{ message }}@enderror"
        )
        .unwrap(),
        "true|0"
    );

    // Invalid argument types fail cleanly even on an empty bag.
    assert!(render(&empty_bag, "{{ errors.has(123) }}").is_err());
    assert!(render(&empty_bag, "{{ errors.has('email', 123) }}").is_err());
    assert!(render(&empty_bag, "{{ errors.has(['email', 123]) }}").is_err());
    assert!(render(&empty_bag, "{{ errors.has(['email'], 'name') }}").is_err());
    assert!(render(&empty_bag, "{{ errors.has(None, 123) }}").is_err());
    assert!(render(&empty_bag, "{{ errors.has() }}").is_err());

    // Variadic None edge cases matching Laravel's MessageBag::has.
    let other_empty_first = json!({"other": [""], "email": ["bad"]});
    let email_then_empty = json!({"email": ["bad"], "other": [""]});
    assert_eq!(
        render(&only_empty, "{{ errors.has(None, 'missing') }}").unwrap(),
        "true"
    );
    assert_eq!(
        render(&other_empty_first, "{{ errors.has('email', None) }}").unwrap(),
        "false"
    );
    assert_eq!(
        render(&email_then_empty, "{{ errors.has('email', None) }}").unwrap(),
        "true"
    );

    // Wildcard edge cases: non-overlapping prefix/suffix, consecutive '*', newlines, UTF-8.
    let edge_keys = json!({
        "abc": ["overlap"],
        "m\nb\nc": ["multiline"],
        "café.naïve": ["utf8"],
    });
    assert_eq!(
        render(
            &edge_keys,
            "{{ errors.has('ab*bc') }}|{{ errors.has('a**c') }}|{{ errors.has('m*b*c') }}|{{ errors.has('*') }}|{{ errors.has('café.*') }}|{{ errors.first('m*b*c') }}|{{ errors.first('café.*') }}"
        )
        .unwrap(),
        "false|true|true|true|true|multiline|utf8"
    );

    // Borrowed native sequence keys and message lists are metered before materialization.
    let big_keys: Vec<String> = (0..5_000).map(|i| format!("k{i}")).collect();
    let big_messages: Vec<String> = vec!["invalid".to_owned(); 50_000];
    let borrowed_bag = ValueMap::from([("email".into(), Value::borrowed(&big_messages))]);
    let borrowed_request = RequestContext::default().with_errors(ValueMap::from([(
        "default".into(),
        Value::Map(borrowed_bag),
    )]));
    let env = Environment::builder(
        MemoryLoader::new()
            .view("ok", "{{ errors.has('email') }}")
            .view("keys", "{{ errors.has(keys) }}"),
    )
    .work_limit(128)
    .build();
    assert_eq!(
        env.render_layers("ok", [ValueMap::new()], &borrowed_request, None)
            .unwrap(),
        "true"
    );
    let error = env
        .render_layers(
            "keys",
            [ValueMap::from([(
                "keys".into(),
                Value::borrowed(&big_keys),
            )])],
            &borrowed_request,
            None,
        )
        .unwrap_err();
    assert_eq!(error.kind, oxblade::error::ErrorKind::Limit);

    // Wildcard matching is work-metered against Limits::with_work.
    let many: serde_json::Map<String, serde_json::Value> = (0..200)
        .map(|i| (format!("field_{i:03}_name"), json!(["err"])))
        .collect();
    let many_val = serde_json::Value::Object(many);
    let request = RequestContext::default()
        .with_errors(ValueMap::from([("default".into(), Value::Json(&many_val))]));
    let env = Environment::builder(MemoryLoader::new().view("v", "{{ errors.has('missing_*') }}"))
        .work_limit(200)
        .build();
    let error = env
        .render_layers("v", [ValueMap::new()], &request, None)
        .unwrap_err();
    assert_eq!(error.kind, oxblade::error::ErrorKind::Limit);
}

#[cfg(feature = "check")]
#[test]
fn checker_accepts_laravel_errors_has_and_first_forms() {
    use oxblade::check::{Checker, Scope};
    use oxblade::lexer::DirectiveTable;
    use oxblade::parser::parse;
    use oxblade::shape::TypeRegistry;
    use oxblade::span::SourceMap;

    let directives = DirectiveTable::default();
    let mut sources = SourceMap::new();
    let ok_src = concat!(
        "{{ errors.has('email') }}",
        "{{ errors.has('email', 'name') }}",
        "{{ errors.has([]) }}",
        "{{ errors.has(['email', 'name']) }}",
        "{{ errors.has(['email', None]) }}",
        "{{ errors.has(None) }}",
        "{{ errors.has('user.*') }}",
        "{{ errors.first() }}",
        "{{ errors.first(None) }}",
        "{{ errors.first('user.*') }}",
    );
    let ok_id = sources.add("page.blade.html", ok_src).unwrap();
    let ok_parsed = parse(ok_id, ok_src, &directives);
    assert!(ok_parsed.errors.is_empty(), "{:?}", ok_parsed.errors);

    for bad_src in [
        "{{ errors.has() }}",
        "{{ errors.has(123) }}",
        "{{ errors.has(['email'], 'name') }}",
    ] {
        let bad_id = sources.add("bad.blade.html", bad_src).unwrap();
        let bad_parsed = parse(bad_id, bad_src, &directives);
        assert!(bad_parsed.errors.is_empty(), "{:?}", bad_parsed.errors);

        let registry = TypeRegistry::default();
        let checker = Checker::new(&registry, &sources, &());
        let bad_report = checker.check(&bad_parsed.template, &Scope::new());
        assert!(
            !bad_report.is_clean(),
            "expected checker error for {bad_src}"
        );
    }

    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &());
    let ok_report = checker.check(&ok_parsed.template, &Scope::new());
    assert!(ok_report.is_clean(), "{ok_report:?}");
}
