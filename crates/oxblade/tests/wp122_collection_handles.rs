#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{Error, ErrorKind},
    extend::{ComponentOpener, MarkedHtml},
    loader::{Loader, MemoryLoader, Source, missing_view},
    value::{Object, Value, ValueMap},
};
use serde_json::json;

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

#[test]
fn nested_non_cyclic_arrays_inside_collection_encode_without_false_recursion() {
    assert_eq!(
        render("{{ php::json_encode(php::collect([[1], [2, [3]]])) }}|{{ php::strval(php::collect({a: {b: {c: 1}}})) }}|{{ php::collect([[1]]) }}")
            .unwrap(),
        r#"[[1],[2,[3]]]|{&quot;a&quot;:{&quot;b&quot;:{&quot;c&quot;:1}}}|[[1]]"#
    );
}

#[test]
fn closure_cycles_and_deep_chains_drop_cleanly_without_stack_overflow() {
    // Collection <-> Closure cycle breaks deterministically when root Eval drops.
    assert_eq!(
        render(
            "@code let mut c = php::collect(); let f = |x| x + 1; c['f'] = f; @endcode{{ c.len() }}"
        )
        .unwrap(),
        "1"
    );

    // 20,000-deep acyclic chain must drop iteratively without overflowing the call stack.
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@code let mut c = php::collect(); @endcode@for(i in 0..20000)@code c = php::collect([c]); @endcode@endfor{{ c.len() }}",
    ))
    .options(Options::default().with_limits(Limits::default().unlimited_work()))
    .build();
    assert_eq!(env.render_json("page", &json!({})).unwrap(), "1");
}

#[test]
fn display_paths_and_to_array_enforce_active_render_limits() {
    let tight = Limits::default().with_output(64).with_work(500);
    for tpl in [
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ c.to_string() }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ e(c) }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ format('{}', c) }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ c }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode@once(c) x @endonce",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ [c].join(',') }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ [c].to_css_classes() }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode{{ {a: c}.query() }}",
        "@code let c = php::collect([str::repeat('a', 100)]); @endcode<div @class([c])></div>",
        "@code let c = php::collect([str::repeat('a', 200)]); @endcode@for(i in 0..10)@code let _ = php::array_slice(c, 0, 0); @endcode@endfor",
        "@code let c = php::collect([str::repeat('a', 200)]); @endcode@for(i in 0..10)@code let _ = php::array_filter(c); @endcode@endfor",
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", tpl))
            .options(Options::default().with_limits(tight))
            .build();
        let err = env.render_json("page", &json!({})).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{tpl}: {}", err.message);
    }

    // DAG amplification in to_array() must hit output/expansion/work limits instead of OOMing.
    let dag_tpl = "@code \
let big = str::repeat('a', 20000); \
let mut c = php::collect([big, big]); \
@endcode@for(i in 0..14)@code c = php::collect([c, c]); @endcode@endfor@code let _ = c.to_array(); @endcode";
    let env = Environment::builder(MemoryLoader::new().view("page", dag_tpl))
        .options(Options::default().with_limits(Limits::default().with_output(256 * 1024)))
        .build();
    let err = env.render_json("page", &json!({})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{}", err.message);
}

#[test]
fn loose_eq_array_containing_collection_against_scalars_matches_php() {
    assert_eq!(
        render(
            "@code let a = [php::collect()]; @endcode\
{{ php::loose_eq(a, true) }}|\
{{ php::loose_eq(a, false) }}|\
{{ php::loose_eq(a, None) }}|\
{{ php::loose_eq(a, 0) }}|\
{{ php::loose_eq(a, 'foo') }}|\
{{ php::loose_eq(true, a) }}|\
{{ php::loose_eq(false, a) }}"
        )
        .unwrap(),
        "true|false|false|false|false|true|false"
    );
}

#[test]
fn nested_compound_assignment_and_pluck_handle_and_error_parity() {
    // Nested compound assignment on both mutable and immutable-root Collection paths.
    assert_eq!(
        render(
            "@code \
let inner = php::collect({x: 10}); \
let mut outer = php::collect({sub: inner}); \
outer['sub']['x'] += 5; \
let bag = [outer]; \
bag[0]['sub']['x'] += 7; \
@endcode{{ inner['x'] }}|{{ outer['sub']['x'] }}"
        )
        .unwrap(),
        "22|22"
    );

    // php::collection_pluck returns a PhpCollection handle when input is a PhpCollection.
    assert_eq!(
        render(
            "@code let p = php::collection_pluck(php::collect(), 'a', 'b'); @endcode\
{{ php::boolval(p) }}|{{ php::is_array(p) }}|{{ php::strval(p) }}"
        )
        .unwrap(),
        "true|false|[]"
    );

    // Immutable non-collection binding preserves the immutable-binding error instead of indexing error.
    let err = render("@code let bag = 'hi'; bag[0] = 'x'; @endcode").unwrap_err();
    assert!(
        err.message.contains("not a mutable local binding"),
        "{}",
        err.message
    );

    // Destructuring a missing key on a PhpCollection fails like PHP Undefined array key.
    let err = render("{{ php::destructure_get(php::collect([1]), 1) }}").unwrap_err();
    assert!(
        err.message.contains("missing PHP destructuring key"),
        "{}",
        err.message
    );
}

#[test]
fn nested_wrapping_bounds_depth_and_preserves_plain_array_elements() {
    // chunk / split / partition wrap strictly depth 1 and never promote plain array elements.
    assert_eq!(
        render(
            "@code \
let rows = php::collect([[1, 2], [3, 4], [5, 6]]); \
let chunks = rows.chunk(2); \
let splits = rows.split(2); \
let parts = rows.partition(|r| r[0] < 4); \
@endcode\
{{ php::is_array(chunks) }}|{{ php::is_array(chunks[0]) }}|{{ php::is_array(chunks[0][0]) }}|\
{{ php::is_array(splits) }}|{{ php::is_array(splits[0]) }}|{{ php::is_array(splits[0][0]) }}|\
{{ php::is_array(parts) }}|{{ php::is_array(parts[0]) }}|{{ php::is_array(parts[0][0]) }}"
        )
        .unwrap(),
        "false|false|true|false|false|true|false|false|true"
    );

    // group_by([]) wraps depth 0 (outer handle only, plain array elements untouched);
    // group_by(['a', 'b']) wraps depth 2 (outer + level-1 + level-2 handles, leaf elements plain).
    assert_eq!(
        render(
            "@code \
let items = php::collect([{a: 'x', b: 'p', v: 1}, {a: 'x', b: 'q', v: 2}]); \
let g0 = items.group_by([]); \
let g1 = items.group_by('a'); \
let g2 = items.group_by(['a', 'b']); \
let g2c = items.group_by(php::collect(['a', 'b'])); \
let ge = php::collect([]).group_by(['a', 'b']); \
@endcode\
{{ php::is_array(g0) }}|{{ php::is_array(g0[0]) }}|\
{{ php::is_array(g1) }}|{{ php::is_array(g1['x']) }}|{{ php::is_array(g1['x'][0]) }}|\
{{ php::is_array(g2) }}|{{ php::is_array(g2['x']) }}|{{ php::is_array(g2['x']['p']) }}|{{ php::is_array(g2['x']['p'][0]) }}|\
{{ php::is_array(g2c['x']['q']) }}|{{ php::is_array(g2c['x']['q'][0]) }}|\
{{ php::is_array(ge) }}|{{ ge.len() }}"
        )
        .unwrap(),
        "false|true|false|false|true|false|false|false|true|false|true|false|0"
    );

    // Element-returning methods never silently promote plain array elements to handles.
    assert_eq!(
        render(
            "@code \
let rows = php::collect({a: [1, 2], b: {k: 3}}); \
@endcode\
{{ php::is_array(rows.get('a')) }}|\
{{ php::is_array(rows.first()) }}|\
{{ php::is_array(rows.last()) }}|\
{{ php::is_array(rows.offset_get('b')) }}"
        )
        .unwrap(),
        "true|true|true|true"
    );
}

#[test]
fn callbacks_and_get_or_put_receive_live_handle_and_preserve_reentrant_mutations() {
    // when / unless / when_empty / when_not_empty / unless_empty / unless_not_empty / pipe /
    // pipe_through pass the live handle and preserve identity on no-op or None-returning branches.
    assert_eq!(
        render(
            "@code \
let c = php::collect({a: 1}); \
let alias = c; \
let r1 = c.when(|col| { let _ = col.put('cond', 1); col == alias }, |col, _| { let _ = col.put('body', 2); None }); \
let r2 = c.when(false, |col, _| col.put('never', 9)); \
let r3 = c.unless(false, |col, _| { let _ = col.put('unless_hit', 3); None }); \
let r4 = c.when_not_empty(|col, _| { let _ = col.put('ne', 4); None }); \
let r5 = c.unless_empty(|col, _| { let _ = col.put('ue', 5); None }); \
let piped = c.pipe(|col| col == alias); \
let r6 = c.pipe_through([|col| col.put('p1', 6), |col| col.put('p2', 7)]); \
let empty_c = php::collect(); \
let re = empty_c.when_empty(|col, _| { let _ = col.put('was_empty', true); None }); \
@endcode\
{{ r1 == c }}|{{ r2 == c }}|{{ r3 == c }}|{{ r4 == c }}|{{ r5 == c }}|{{ piped }}|{{ r6 == c }}|{{ re == empty_c }}|\
{{ alias['cond'] }}|{{ alias['body'] }}|{{ alias['unless_hit'] }}|{{ alias['ne'] }}|{{ alias['ue'] }}|{{ alias['p1'] }}|{{ alias['p2'] }}|{{ empty_c['was_empty'] }}"
        )
        .unwrap(),
        "true|true|true|true|true|true|true|true|1|2|3|4|5|6|7|true"
    );

    // get_or_put mutates in place, preserves re-entrant mutations made by the fallback closure,
    // and skips the fallback when the key already exists (even if its value is None).
    assert_eq!(
        render(
            "@code \
let c = php::collect({existing: None}); \
let alias = c; \
let same1 = c.get_or_put('existing', || { let _ = c.put('should_not_run', 1); 99 }) == c; \
let same2 = c.get_or_put('added', || { let _ = c.put('side', 7); 42 }) == c; \
let same3 = c.offset_set('k', 10) == c; \
let same4 = c.offset_set(None, 20) == c; \
let same5 = c.offset_unset('k') == c; \
@endcode\
{{ same1 }}|{{ same2 }}|{{ same3 }}|{{ same4 }}|{{ same5 }}|\
{{ php::json_encode(alias) }}"
        )
        .unwrap(),
        r#"true|true|true|true|true|{&quot;existing&quot;:null,&quot;side&quot;:7,&quot;added&quot;:42,&quot;0&quot;:20}"#
    );

    // get_or_put enforces expansion limits on live handle insertion.
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@code let c = php::collect([1, 2]); let _ = c.get_or_put('extra', || 3); @endcode",
    ))
    .options(Options::default().with_limits(Limits::default().with_expansion(2)))
    .build();
    let err = env.render_json("page", &json!({})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{}", err.message);

    // offset_unset meters O(N) IndexMap shift work against Limits::work.
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@code let c = php::collect(collection::range(0, 199)); @endcode\
@for(i in 0..100)@code let _ = c.offset_unset(i); @endcode@endfor",
    ))
    .options(Options::default().with_limits(Limits::default().with_work(2_500)))
    .build();
    let err = env.render_json("page", &json!({})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{}", err.message);

    // group_by('a', true) preserves original keys on packed handles; pipe_through accepts a
    // PhpCollection of closures and rejects non-closure entries.
    assert_eq!(
        render(
            "@code \
let items = php::collect([{a: 'x'}, {a: 'y'}]); \
let preserved = items.group_by('a', true); \
let c = php::collect({n: 1}); \
let pipes = php::collect([|col| col.put('p', 2)]); \
let same = c.pipe_through(pipes) == c; \
@endcode\
{{ php::json_encode(preserved['y']) }}|{{ same }}|{{ c['p'] }}"
        )
        .unwrap(),
        r#"{&quot;1&quot;:{&quot;a&quot;:&quot;y&quot;}}|true|2"#
    );
    let err = render("@code let c = php::collect([1]); let _ = c.pipe_through([123]); @endcode")
        .unwrap_err();
    assert!(
        err.message
            .contains("pipe_through expects a list of closures"),
        "{}",
        err.message
    );

    // Transparent Object::underlying() wrappers (such as DisplayValue) unwrap consistently in
    // nested_collection_depth (group_by) and pipe_through.
    #[derive(Debug)]
    struct Wrapped<'a>(Value<'a>);
    impl<'a> Object<'a> for Wrapped<'a> {
        fn type_name(&self) -> &'static str {
            "Wrapped"
        }

        fn underlying(&self) -> Option<&Value<'a>> {
            Some(&self.0)
        }
    }
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@code \
let items = php::collect([{a: 'x', b: 'p'}]); \
let g0 = items.group_by(empty_paths); \
let g2 = items.group_by(two_paths); \
let c = php::collect({k: 1}); \
let pt = c.pipe_through(empty_pipes); \
@endcode\
{{ php::is_array(g0) }}|{{ php::is_array(g0[0]) }}|\
{{ php::is_array(g2['x']['p']) }}|{{ php::is_array(g2['x']['p'][0]) }}|\
{{ pt == c }}",
    ))
    .build();
    let mut data = ValueMap::new();
    data.insert(
        "empty_paths".into(),
        Value::object(Wrapped(Value::List(vec![]))),
    );
    data.insert(
        "two_paths".into(),
        Value::object(Wrapped(Value::List(vec![
            Value::string("a"),
            Value::string("b"),
        ]))),
    );
    data.insert(
        "empty_pipes".into(),
        Value::object(Wrapped(Value::List(vec![]))),
    );
    assert_eq!(
        env.render("page", data).unwrap(),
        "false|true|false|true|true"
    );
}
