#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{Error, ErrorKind},
    extend::{ComponentOpener, MarkedHtml},
    loader::{Loader, Source, missing_view},
    value::ValueMap,
};

struct Views(Vec<(&'static str, &'static str)>);

impl Loader for Views {
    fn load(&self, name: &str) -> oxblade::error::Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|&(_, source)| Source::new(name, source))
            .ok_or_else(|| missing_view(name))
    }
}

fn render_views(views: &[(&'static str, &'static str)]) -> oxblade::error::Result<String> {
    Environment::builder(Views(views.to_vec()))
        .build()
        .render("main", ValueMap::new())
}

fn render(template: &'static str) -> oxblade::error::Result<String> {
    render_views(&[("main", template)])
}

#[test]
fn public_types_preserve_send_sync_auto_traits() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Environment<Views>>();
    assert_send_sync::<Limits>();
    assert_send_sync::<Options>();
    assert_send_sync::<Error>();
    assert_send_sync::<MarkedHtml>();
    assert_send_sync::<ComponentOpener<'static>>();
}

#[test]
fn shared_handle_mutation_across_copies_include_aware_and_each() {
    // Local copied array shares collection handle.
    assert_eq!(
        render(
            "@code let mut c = php::collect({x: 1}); let a = [c]; let mut b = a; b = php::array_set(b, [0, 'x'], 7); @endcode{{ a[0]['x'] }}|{{ b[0]['x'] }}|{{ c['x'] }}"
        )
        .unwrap(),
        "7|7|7"
    );

    // Direct append through alias mutates shared handle.
    assert_eq!(
        render(
            "@code let mut c = php::collect([10]); let mut d = c; d = php::array_append(d, [], 20); @endcode{{ php::json_encode(c) }}|{{ php::json_encode(d) }}"
        )
        .unwrap(),
        "[10,20]|[10,20]"
    );

    // @include child mutating through immutable caller binding `bag[0]['x'] = 7` and `php::array_set`.
    assert_eq!(
        render_views(&[
            (
                "main",
                "@code let c = php::collect({x: 1}); @endcode@include('child', {bag: [c]})|{{ c['x'] }}"
            ),
            (
                "child",
                "@code(bag[0]['x'] = 7){{ php::echo(php::offset_get(php::offset_get(bag, 0), 'x')) }}"
            ),
        ])
        .unwrap(),
        "7|7"
    );
    assert_eq!(
        render_views(&[
            (
                "main",
                "@code let c = php::collect({x: 1}); @endcode@include('child', {bag: [c]})|{{ c['x'] }}"
            ),
            (
                "child",
                "@code let mut bag = php::array_set(bag, [0, 'x'], 7); @endcode{{ bag[0]['x'] }}"
            ),
        ])
        .unwrap(),
        "7|7"
    );

    // Component + @aware child mutating through inherited binding.
    assert_eq!(
        render_views(&[
            (
                "main",
                "@code let c = php::collect({x: 1}); @endcode<x-outer :bag=\"[c]\" />|{{ c['x'] }}"
            ),
            ("components.outer", "@props(bag)<x-middle />"),
            ("components.middle", "<x-inner />"),
            (
                "components.inner",
                "@aware(bag)@code(bag[0]['x'] = 7){{ bag[0]['x'] }}"
            ),
        ])
        .unwrap(),
        "7|7"
    );

    // @each dynamic item binding mutating through shared handle.
    assert_eq!(
        render_views(&[
            (
                "main",
                "@code let c = php::collect({x: 1}); let field = 'bag'; @endcode@each('child', [[c]], field)|{{ c['x'] }}"
            ),
            ("child", "@code(bag[0]['x'] = 7){{ bag[0]['x'] }}"),
        ])
        .unwrap(),
        "7|7"
    );

    // Plain array on an immutable caller binding still rejects direct mutation.
    let err = render_views(&[
        ("main", "@include('child', {bag: [{x: 1}]})"),
        ("child", "@code(bag[0]['x'] = 7)"),
    ])
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render);
    assert!(
        err.message.contains("not a mutable local binding"),
        "{}",
        err.message
    );
}

#[test]
fn truthiness_type_checks_and_string_conversion_match_laravel() {
    assert_eq!(
        render(
            "@code let e = php::collect(); let a = php::collect([1, 2]); let m = php::collect({a: 1}); let s = php::collect({'1': 'x'}); let sl = php::collect(['a/b']); @endcode\
{{ php::boolval(e) }}|\
{{ php::is_array(e) }}|\
{{ e.len() }}|\
{{ php::strval(e) }}|\
{{ php::echo(a) }}|\
{{ php::strval(m) }}|\
{{ php::strval(s) }}|\
{{ php::strval(sl) }}|\
@if(php::boolval(e))[T]@else[F]@endif|\
<div @class({on: php::boolval(e)})></div>"
        )
        .unwrap(),
        r#"true|false|0|[]|[1,2]|{&quot;a&quot;:1}|{&quot;1&quot;:&quot;x&quot;}|[&quot;a\/b&quot;]|[T]|<div class="on"></div>"#
    );

    // offset_isset / offset_empty match Collection::offsetExists / empty().
    assert_eq!(
        render(
            "@code let c = php::collect({a: None, b: 0, c: '1'}); @endcode\
{{ php::offset_isset(c, 'a') }}|\
{{ php::offset_isset(c, 'b') }}|\
{{ php::offset_isset(c, 'missing') }}|\
{{ php::offset_empty(c, 'a') }}|\
{{ php::offset_empty(c, 'b') }}|\
{{ php::offset_empty(c, 'c') }}"
        )
        .unwrap(),
        "false|true|false|true|true|false"
    );
}

#[test]
fn mutating_vs_pure_methods_all_to_array_and_shallow_copy() {
    // php::collect($c1) shallow-copies items into a fresh handle while keeping inner handles shared.
    assert_eq!(
        render(
            "@code \
let inner = php::collect({z: 1}); \
let c1 = php::collect({x: 1, inner: inner}); \
let mut c2 = php::collect(c1); \
c2 = php::array_set(c2, ['x'], 9); \
c2 = php::array_set(c2, ['inner', 'z'], 42); \
@endcode{{ c1['x'] }}|{{ c2['x'] }}|{{ c1['inner']['z'] }}|{{ inner['z'] }}"
        )
        .unwrap(),
        "1|9|42|42"
    );

    // Mutators mutate in place and return the same handle; map/filter/values return fresh handles.
    assert_eq!(
        render(
            "@code \
let m1 = php::collect({a: 1}); \
let m2 = m1; \
let same_put = m2.put('b', 2) == m1; \
let same_push = m2.push(3) == m1; \
let same_pre = m2.prepend(0) == m1; \
let same_fgt = m2.forget('a') == m1; \
let m3 = m2.map(|v| v * 10); \
let diff_map = m3 != m1; \
let _ = php::array_set(m3, ['x'], 99); \
@endcode{{ same_put }}|{{ same_push }}|{{ same_pre }}|{{ same_fgt }}|{{ diff_map }}|{{ php::json_encode(m1) }}|{{ php::json_encode(m3) }}"
        )
        .unwrap(),
        r#"true|true|true|true|true|{&quot;0&quot;:0,&quot;b&quot;:2,&quot;1&quot;:3}|{&quot;0&quot;:0,&quot;b&quot;:20,&quot;1&quot;:30,&quot;x&quot;:99}"#
    );

    // all() returns a plain array preserving inner handles; to_array() converts recursively.
    assert_eq!(
        render(
            "@code \
let outer = php::collect({a: php::collect({k: 1})}); \
let all = outer.all(); \
let _ = php::array_set(all, ['a', 'k'], 5); \
let to_arr = outer.to_array(); \
@endcode{{ php::is_array(all) }}|{{ php::is_array(all['a']) }}|{{ outer['a']['k'] }}|{{ php::is_array(to_arr['a']) }}|{{ to_arr['a']['k'] }}"
        )
        .unwrap(),
        "true|false|5|true|5"
    );
}

#[test]
fn strict_identity_vs_loose_equality_and_data_get() {
    assert_eq!(
        render(
            "@code \
let x1 = php::collect({a: 1}); \
let x2 = php::collect({a: 1}); \
let x3 = x1; \
@endcode{{ x1 == x2 }}|\
{{ x1 == x3 }}|\
{{ php::loose_eq(x1, x2) }}|\
{{ php::loose_eq(x1, {a: 1}) }}|\
{{ php::loose_eq(php::collect(), true) }}|\
{{ php::loose_eq(php::collect(), false) }}|\
{{ php::loose_eq([x1], [x2]) }}|\
{{ [x1] == [x2] }}|\
{{ [x1] == [x3] }}|\
{{ php::data_get({a: php::collect({b: 42})}, 'a.b') }}"
        )
        .unwrap(),
        "false|true|true|false|true|false|true|false|true|42"
    );
}

#[test]
fn indirect_modification_of_plain_array_inside_collection_fails_like_laravel() {
    let err = render(
        "@code let mut c = php::collect({sub: {k: 1}}); c = php::array_set(c, ['sub', 'k'], 9); @endcode",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render);
    assert!(
        err.message.contains("indirect modification"),
        "{}",
        err.message
    );
}

#[test]
fn cyclic_collection_references_fail_cleanly_without_panicking_or_overflowing() {
    // Self-referential write succeeds, len() works, and json_encode / strval / to_array / loose_eq
    // detect recursion cleanly without stack overflow or RefCell panic.
    assert_eq!(
        render("@code let c = php::collect(); let _ = php::array_set(c, ['self'], c); @endcode{{ c.len() }}")
            .unwrap(),
        "1"
    );

    for tpl in [
        "@code let c = php::collect(); let _ = php::array_set(c, ['self'], c); @endcode{{ php::json_encode(c) }}",
        "@code let c = php::collect(); let _ = php::array_set(c, ['self'], c); @endcode{{ php::strval(c) }}",
        "@code let c = php::collect(); let _ = php::array_set(c, ['self'], c); @endcode{{ c.to_array() }}",
        "@code let c1 = php::collect(); let c2 = php::collect(); let _ = php::array_set(c1, ['self'], c1); let _ = php::array_set(c2, ['self'], c2); @endcode{{ php::loose_eq(c1, c2) }}",
    ] {
        let err = render(tpl).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Render, "{tpl}: {}", err.message);
    }
}
