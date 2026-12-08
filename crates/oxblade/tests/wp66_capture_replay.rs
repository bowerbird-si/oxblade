#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use oxblade::{
    engine::{
        __adapter_finalize_response, Environment, Limits, RenderBudget, RenderState, RequestContext,
    },
    error::ErrorKind,
    extend::{
        MountSelection, PrefixComponentRender, StructuralEvent, StructuralFrameState,
        StructuralInstrumentation, StructuralRender,
    },
    loader::MemoryLoader,
    region::Registration,
};

const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";
const FOREIGN_OPEN: &str = "<!--child-open-->";
const FOREIGN_CLOSE: &str = "<!--child-close-->";

fn registration() -> StructuralInstrumentation {
    StructuralInstrumentation::new(Registration::new("test.capture", "1")).markers(OPEN, CLOSE)
}

fn marked_request(budget: RenderBudget) -> RequestContext<'static> {
    RequestContext {
        budget: Some(budget.with_extension(StructuralRender::new().markers(true))),
        ..RequestContext::default()
    }
}

fn render_marked(
    env: &Environment<MemoryLoader>,
    view: &str,
    request: &RequestContext<'_>,
    fragment: Option<&str>,
) -> oxblade::error::Result<String> {
    let prepared = env.__adapter_prepare_response(view, [], request, fragment)?;
    let bytes = __adapter_finalize_response(prepared).into_response_bytes();
    Ok(String::from_utf8(bytes).unwrap())
}

#[test]
fn sections_parent_multilevel_extends_append_overwrite_and_shared_sections() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "layout",
                "<L>@section('body')@if(true)L @endif\n@show|@yield('body')|@yield('app')|@yield('over')</L>",
            )
            .view(
                "mid",
                "@extends('layout')\n\
                 @section('body')@if(true)M1 @endif\n@parent{{ '' }}@if(true)M2 @endif\n@endsection\n\
                 @section('app')@if(true)A1 @endif\n@endsection\n\
                 @section('app')@if(true)A2 @endif\n@append\n\
                 @section('over')@if(true)OLD @endif\n@endsection\n\
                 @section('over')@if(true)NEW @endif\n@overwrite",
            )
            .view(
                "leaf",
                "@extends('mid')\n\
                 @section('body')@if(false)@endif\n@parent{{ '' }}@if(false)@endif\n@endsection",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let off = render_marked(&env, "leaf", &RequestContext::default(), None).unwrap();
    assert_eq!(off, "<L>M1 L M2 |M1 L M2 |A1 A2 |NEW </L>");

    let on_req = marked_request(RenderBudget::new(Limits::default()));
    let on = render_marked(&env, "leaf", &on_req, None).unwrap();
    let expected_body =
        format!("{OPEN}{CLOSE}{OPEN}M1 {CLOSE}{OPEN}L {CLOSE}{OPEN}M2 {CLOSE}{OPEN}{CLOSE}");
    assert_eq!(
        on,
        format!(
            "<L>{expected_body}|{expected_body}|{OPEN}A1 {CLOSE}{OPEN}A2 {CLOSE}|{OPEN}NEW {CLOSE}</L>"
        )
    );
    assert_eq!(on.replace(OPEN, "").replace(CLOSE, ""), off);

    // Value render stays clean even when StructuralRender::markers(true) is attached.
    assert_eq!(env.render_layers("leaf", [], &on_req, None).unwrap(), off);

    // Shared sections across renders: marked producer -> marked consumer replays sites
    // (including @@parent -> @parent offset shift); marked producer -> clean consumer stays clean.
    let shared_env = Environment::builder(
        MemoryLoader::new()
            .view(
                "producer",
                "@section('s')@if(true)A @endif\n@@parent{{ '' }}@if(true)B @endif\n@endsection",
            )
            .view("consumer", "[@yield('s')]"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let state = RenderState::with_shared_sections();
    let marked_req =
        marked_request(RenderBudget::new(Limits::default()).with_render_state(state.clone()));
    let clean_req = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(state)),
        ..RequestContext::default()
    };
    render_marked(&shared_env, "producer", &marked_req, None).unwrap();

    let marked_out = render_marked(&shared_env, "consumer", &marked_req, None).unwrap();
    assert_eq!(
        marked_out,
        format!("[{OPEN}A {CLOSE}@parent{OPEN}B {CLOSE}]")
    );
    let clean_out = render_marked(&shared_env, "consumer", &clean_req, None).unwrap();
    assert_eq!(clean_out, "[A @parentB ]");
    assert_eq!(
        shared_env
            .render_layers("consumer", [], &marked_req, None)
            .unwrap(),
        "[A @parentB ]"
    );
}

#[test]
fn stacks_prepend_push_once_stack_context_and_shared_state_replay_markers() {
    let child = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "@if(true)C @endif"))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("foreign", "1"))
                    .markers(FOREIGN_OPEN, FOREIGN_CLOSE),
            )
            .unwrap()
            .build(),
    );

    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "producer",
                "@push('s')@if(true)P1 @endif\n@endpush\n\
                 @prepend('s')@if(true)PRE @endif\n@endprepend\n\
                 @pushOnce('s', 'k1')@if(true)ONCE @endif\n@endPushOnce\n\
                 @pushOnce('s', 'k1')@if(true)DUP @endif\n@endPushOnce\n\
                 @pushIf(true, 's')@if(true)PIF @endif\n@endPushIf\n\
                 @push_child()",
            )
            .view("consumer", "<S>@stack('s')|@stack('s')</S>"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .directive_fn("push_child", move |_, _, ctx| {
        let piece = child.render_marked_layers("child", [], ctx.request(), None)?;
        ctx.stacks().push("s", |out| out.write_marked(piece))
    })
    .unwrap()
    .build();

    let state = RenderState::new();
    let marked_req =
        marked_request(RenderBudget::new(Limits::default()).with_render_state(state.clone()));
    let clean_req = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(state)),
        ..RequestContext::default()
    };

    render_marked(&env, "producer", &marked_req, None).unwrap();
    let expected_once = format!(
        "{OPEN}PRE {CLOSE}{OPEN}P1 {CLOSE}{OPEN}ONCE {CLOSE}{OPEN}PIF {CLOSE}{FOREIGN_OPEN}C {FOREIGN_CLOSE}"
    );
    let marked_out = render_marked(&env, "consumer", &marked_req, None).unwrap();
    assert_eq!(
        marked_out,
        format!("<S>{expected_once}|{expected_once}</S>")
    );

    // Clean consumer sharing the exact same RenderState gets clean HTML only.
    let clean_out = render_marked(&env, "consumer", &clean_req, None).unwrap();
    assert_eq!(clean_out, "<S>PRE P1 ONCE PIF C |PRE P1 ONCE PIF C </S>");
    assert_eq!(
        env.render_layers("consumer", [], &marked_req, None)
            .unwrap(),
        clean_out
    );
}

#[test]
fn component_slots_preserve_trim_whitespace_nesting_and_clean_predicates() {
    let child = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "@if(true)I @endif"))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("foreign", "1"))
                    .markers(FOREIGN_OPEN, FOREIGN_CLOSE),
            )
            .unwrap()
            .build(),
    );

    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "components.box",
                "<B data-empty=\"{{ slot.is_empty() }}\" data-len=\"{{ slot.len() }}\" data-actual=\"{{ slot.has_actual_content() }}\">[{{ slot }}]</B>",
            )
            .view(
                "components.outer",
                "<O><x-inner><x-slot:head>{{ head }}</x-slot:head>{{ slot }}</x-inner></O>",
            )
            .view(
                "components.inner",
                "<I><H>{{ head }}</H><M>{{ slot }}</M><C>{{ slot.to_html() }}</C></I>",
            )
            .view(
                "page",
                "<x-box>  @if(false)X @endif  </x-box>\
                 <x-box>  @if(true)   @endif  </x-box>\
                 <x-box>  @if(true) X @endif  </x-box>\
                 <x-outer><x-slot:head> @if(true)T @endif </x-slot:head> @island() </x-outer>",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("unused", |_, _, _, _| Ok(PrefixComponentRender::Direct))
    .directive_fn("island", move |_, out, ctx| {
        let piece = child.render_marked_layers("child", [], ctx.request(), None)?;
        out.write_marked(piece)
    })
    .unwrap()
    .build();

    let off = render_marked(&env, "page", &RequestContext::default(), None).unwrap();
    assert_eq!(
        off,
        r#"<B data-empty="true" data-len="0" data-actual="false">[]</B><B data-empty="true" data-len="0" data-actual="false">[]</B><B data-empty="false" data-len="1" data-actual="true">[X]</B><O><I><H>T</H><M>I</M><C>I</C></I></O>"#
    );

    let on_req = marked_request(RenderBudget::new(Limits::default()));
    let on = render_marked(&env, "page", &on_req, None).unwrap();
    assert_eq!(
        on,
        format!(
            r#"<B data-empty="true" data-len="0" data-actual="false">[{OPEN}{CLOSE}]</B><B data-empty="true" data-len="0" data-actual="false">[{OPEN}   {CLOSE}]</B><B data-empty="false" data-len="1" data-actual="true">[{OPEN} X {CLOSE}]</B><O><I><H>{OPEN}T {CLOSE}</H><M>{FOREIGN_OPEN}I {FOREIGN_CLOSE}</M><C>I</C></I></O>"#
        )
    );

    // Outer @if plus inner @if inside a component slot matches Livewire 4.4.11 byte-for-byte.
    let parity_env = Environment::builder(
        MemoryLoader::new()
            .view("components.box", "<div>{{ slot }}</div>")
            .view(
                "page",
                "<main>@if(true)outside @endif<x-box>@if(true)inside @endif</x-box></main>",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    let parity_on = render_marked(
        &parity_env,
        "page",
        &marked_request(RenderBudget::new(Limits::default())),
        None,
    )
    .unwrap();
    assert_eq!(
        parity_on,
        format!("<main>{OPEN}outside {CLOSE}<div>{OPEN}inside {CLOSE}</div></main>")
    );
    let parity_off = render_marked(&parity_env, "page", &RequestContext::default(), None).unwrap();
    assert_eq!(parity_off, "<main>outside <div>inside</div></main>");
}

#[test]
fn fragments_replay_in_marked_responses_and_stay_clean_in_value_renders() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<P>@fragment('card')@if(true)F @endif\n@endfragment</P>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let on_req = marked_request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render_marked(&env, "page", &on_req, None).unwrap(),
        format!("<P>{OPEN}F {CLOSE}</P>")
    );
    assert_eq!(
        render_marked(&env, "page", &on_req, Some("card")).unwrap(),
        format!("{OPEN}F {CLOSE}")
    );
    // All clean value renders stay marker-free.
    assert_eq!(
        env.render_layers("page", [], &on_req, Some("card"))
            .unwrap(),
        "F "
    );
    assert_eq!(
        env.render_fragment_layers("page", [], &on_req, Some(&["card"]))
            .unwrap(),
        "F "
    );
}

#[test]
fn eager_and_lazy_custom_blocks_replay_forwarded_bodies_and_isolate_modifications() {
    let child = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "@if(true)Z @endif"))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("foreign", "1"))
                    .markers(FOREIGN_OPEN, FOREIGN_CLOSE),
            )
            .unwrap()
            .build(),
    );

    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@eager_dup()@if(true)E @endif\n@endeager_dup|\
         @eager_empty()@if(false)X @endif\n@endeager_empty|\
         @eager_mod()@if(true)M @endif\n@endeager_mod|\
         @lazy_dup()@if(true)L @endif\n@child()@endlazy_dup|\
         @lazy_drop()@if(true)D @endif\n@endlazy_drop",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .directive_fn("child", move |_, out, ctx| {
        let piece = child.render_marked_layers("child", [], ctx.request(), None)?;
        out.write_marked(piece)
    })
    .unwrap()
    .block_directive_fn("eager_dup", "endeager_dup", |_, body, out, _| {
        out.raw(body.as_str())?;
        out.raw("+")?;
        out.raw(body.as_str())
    })
    .unwrap()
    .block_directive_fn("eager_empty", "endeager_empty", |_, body, out, _| {
        // Unrelated empty literal must NOT replay; exact body pointer MUST replay.
        out.raw("")?;
        out.raw("[")?;
        out.raw(body.as_str())?;
        out.raw("]")
    })
    .unwrap()
    .block_directive_fn("eager_mod", "endeager_mod", |_, body, out, _| {
        let modified = format!("({})", body.as_str());
        out.raw(&modified)
    })
    .unwrap()
    .block_directive_fn_lazy("lazy_dup", "endlazy_dup", |_, body, out, _| {
        let captured = body.render()?;
        out.raw(captured.as_str())?;
        out.raw("+")?;
        out.raw(captured.as_str())
    })
    .unwrap()
    .block_directive_fn_lazy("lazy_drop", "endlazy_drop", |_, body, _, _| {
        let _discarded = body.render()?;
        Ok(())
    })
    .unwrap()
    .build();

    let on_req = marked_request(RenderBudget::new(Limits::default()));
    let on = render_marked(&env, "page", &on_req, None).unwrap();
    let expected_lazy = format!("{OPEN}L {CLOSE}{FOREIGN_OPEN}Z {FOREIGN_CLOSE}");
    assert_eq!(
        on,
        format!(
            "{OPEN}E {CLOSE}+{OPEN}E {CLOSE}|[{OPEN}{CLOSE}]|(M )|{expected_lazy}+{expected_lazy}|"
        )
    );
    let off = render_marked(&env, "page", &RequestContext::default(), None).unwrap();
    assert_eq!(off, "E +E |[]|(M )|L Z +L Z |");
}

#[test]
fn captures_keep_smart_key_frames_isolated_and_enforce_output_limits_on_replay() {
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&events);

    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.card", "<div>{{ slot }}</div>")
            .view(
                "page",
                "@section('s')@foreach(x in [1, 2]){{ x }}@endforeach\n@endsection\n\
                 @push('p')@foreach(x in [1]){{ x }}@endforeach\n@endpush\n\
                 <x-card>@foreach(x in [1]){{ x }}@endforeach</x-card>\
                 @yield('s')|@stack('p')|\
                 @foreach(x in [1]){{ x }}@endforeach",
            ),
    )
    .structural_instrumentation(
        StructuralInstrumentation::new(Registration::new("test.both", "1"))
            .markers(OPEN, CLOSE)
            .smart_keys(MountSelection::default().prefix("wire")),
    )
    .unwrap()
    .build();

    let state = StructuralFrameState::new();
    let budget = RenderBudget::new(Limits::default()).with_extension(
        StructuralRender::new()
            .markers(true)
            .frames(true)
            .frame_state(state)
            .observe(move |event| {
                if let StructuralEvent::Loop { phase, .. } = event {
                    log.lock().unwrap().push(format!("{phase:?}"));
                }
            }),
    );
    let req = RequestContext {
        budget: Some(budget),
        ..RequestContext::default()
    };

    let html = render_marked(&env, "page", &req, None).unwrap();
    // All four loops emit markers (3 from captures + 1 top-level).
    assert_eq!(html.matches(OPEN).count(), 4, "{html}");
    assert_eq!(html.matches(CLOSE).count(), 4, "{html}");
    // Only the single top-level loop fires smart-key frame events (Enter, IterationStart, NormalTail, Leave(Exhausted)).
    assert_eq!(
        events.lock().unwrap().len(),
        4,
        "captures must not trigger smart-key frame events: {:?}",
        events.lock().unwrap()
    );

    // Output limit enforced when replaying a section with markers.
    let tight_env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@section('s')@if(true)X @endif\n@endsection\n@yield('s')@yield('s')",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    // Single capture fits (~60 bytes), but two replays with markers exceed 80 bytes.
    let tight_req = marked_request(RenderBudget::new(Limits {
        output: 80,
        ..Limits::default()
    }));
    let err = render_marked(&tight_env, "page", &tight_req, None).unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Limit,
        "expected output limit on replay: {err}"
    );
}

#[test]
fn parent_placeholder_invariants_survive_mixed_shared_state_and_non_parent_boundaries() {
    // 1. Mixed clean + marked shared stack containing @parent inside an extending section
    //    must never desync Buffer.parents vs Edit::Parent or panic in materialize.
    let env = Environment::builder(
        MemoryLoader::new()
            .view("clean_push", "@push('s')AA{{ '' }}@parent\n@endpush")
            .view(
                "marked_push",
                "@push('s')@if(true)B @endif\n@parent\n@endpush",
            )
            .view("layout", "<L>@section('body')@show</L>")
            .view(
                "page",
                "@extends('layout')\n@section('body')@stack('s')@endsection",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let state = RenderState::new();
    let clean_req = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(state.clone())),
        ..RequestContext::default()
    };
    let marked_req = marked_request(RenderBudget::new(Limits::default()).with_render_state(state));
    render_marked(&env, "clean_push", &clean_req, None).unwrap();
    render_marked(&env, "marked_push", &marked_req, None).unwrap();
    let html = render_marked(&env, "page", &marked_req, None).unwrap();
    assert_eq!(html, format!("<L>AA{OPEN}B {CLOSE}</L>"));

    // 2. Mixed clean + marked @append with @parent on RenderState::with_shared_sections().
    let append_env = Environment::builder(
        MemoryLoader::new()
            .view("s1", "@section('b')@if(true)M @endif\n@parent\n@endsection")
            .view("s2", "@section('b')C{{ '' }}@parent\n@append")
            .view("layout", "@section('b')P{{ '' }}@show"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    let shared = RenderState::with_shared_sections();
    let m_req =
        marked_request(RenderBudget::new(Limits::default()).with_render_state(shared.clone()));
    let c_req = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(shared)),
        ..RequestContext::default()
    };
    render_marked(&append_env, "s1", &m_req, None).unwrap();
    render_marked(&append_env, "s2", &c_req, None).unwrap();
    let merged = render_marked(&append_env, "layout", &m_req, None).unwrap();
    assert_eq!(merged, format!("{OPEN}M {CLOSE}PCP"));

    // 3. Phantom @parent inside a component slot or yielded unresolved section must NOT
    //    split an enclosing section's markers.
    let boundary_env = Environment::builder(
        MemoryLoader::new()
            .view("components.box", "<div>{{ slot }}</div>")
            .view("layout", "<L>@section('body')BASE{{ '' }}@show</L>")
            .view(
                "page",
                "@extends('layout')\n\
                 @section('unresolved')@if(true)U @endif\n@parent\n@endsection\n\
                 @section('body')<x-box>@if(true)S @endif\n@parent\n</x-box>@yield('unresolved')@if(true)A @endif\n@parent\n@endsection",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    let boundary_html = render_marked(
        &boundary_env,
        "page",
        &marked_request(RenderBudget::new(Limits::default())),
        None,
    )
    .unwrap();
    assert_eq!(
        boundary_html,
        format!("<L><div>{OPEN}S {CLOSE}</div>{OPEN}U {CLOSE}{OPEN}A {CLOSE}BASE</L>")
    );

    // 4. Clean shared @stack carrying @parent followed directly by @if (and by @parent + @if)
    //    must backfill the pre-existing @parent before initializing markers.
    let direct_env = Environment::builder(
        MemoryLoader::new()
            .view("clean_push", "@push('s')AA{{ '' }}@parent\n@endpush")
            .view("layout", "<L>@section('body')P{{ '' }}@show</L>")
            .view(
                "after_if",
                "@extends('layout')\n@section('body')@stack('s')@if(true)B @endif\n@endsection",
            )
            .view(
                "after_parent_and_if",
                "@extends('layout')\n@section('body')@stack('s')@parent{{ '' }}@if(true)B @endif\n@endsection",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    let direct_state = RenderState::new();
    let dc_req = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(direct_state.clone())),
        ..RequestContext::default()
    };
    let dm_req =
        marked_request(RenderBudget::new(Limits::default()).with_render_state(direct_state));
    render_marked(&direct_env, "clean_push", &dc_req, None).unwrap();
    assert_eq!(
        render_marked(&direct_env, "after_if", &dm_req, None).unwrap(),
        format!("<L>AAP{OPEN}B {CLOSE}</L>")
    );
    assert_eq!(
        render_marked(&direct_env, "after_parent_and_if", &dm_req, None).unwrap(),
        format!("<L>AAPP{OPEN}B {CLOSE}</L>")
    );
}

#[test]
fn slot_trim_strips_trailing_retained_whitespace_from_included_views() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.box", "[{{ slot }}]")
            .view("v", " @if(false)X @endif   ")
            .view(
                "page",
                "<x-box>@include('v')</x-box>|<x-box>X{{ '' }}@include('v')</x-box>|<x-box> X{{ '' }}@include('v')</x-box>",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let off = render_marked(&env, "page", &RequestContext::default(), None).unwrap();
    assert_eq!(off, "[]|[X]|[X]");
    let on = render_marked(
        &env,
        "page",
        &marked_request(RenderBudget::new(Limits::default())),
        None,
    )
    .unwrap();
    assert_eq!(
        on,
        format!("[{OPEN}{CLOSE}]|[X{OPEN}{CLOSE}]|[X{OPEN}{CLOSE}]")
    );
    assert_eq!(on.replace(OPEN, "").replace(CLOSE, ""), off);
}

#[test]
fn fragment_and_clean_forwarded_custom_blocks_do_not_leak_armed_boundaries() {
    let child = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "@if(true)C @endif"))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("foreign", "1"))
                    .markers(FOREIGN_OPEN, FOREIGN_CLOSE),
            )
            .unwrap()
            .build(),
    );

    let child_for_block = Arc::clone(&child);
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "frag",
                "@fragment('f')@child()@endfragment@verbatim\nN@endverbatim",
            )
            .view("clean_fwd", "@wrap()\n\nLINE{{ '' }}@endwrap"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .directive_fn("child", move |_, out, ctx| {
        let piece = child.render_marked_layers("child", [], ctx.request(), None)?;
        out.write_marked(piece)
    })
    .unwrap()
    .block_directive_fn("wrap", "endwrap", move |_, body, out, ctx| {
        let piece1 = child_for_block.render_marked_layers("child", [], ctx.request(), None)?;
        out.write_marked(piece1)?;
        // First forward of a clean body starting with '\n' after write_marked must not strip '\n'.
        out.raw(body.as_str())?;
        // Repeat forward after a second armed write_marked must also keep '\n'.
        let piece2 = child_for_block.render_marked_layers("child", [], ctx.request(), None)?;
        out.write_marked(piece2)?;
        out.raw(body.as_str())
    })
    .unwrap()
    .build();

    let req = marked_request(RenderBudget::new(Limits::default()));
    let frag_on = render_marked(&env, "frag", &req, None).unwrap();
    let frag_off = render_marked(&env, "frag", &RequestContext::default(), None).unwrap();
    assert_eq!(frag_off, "C \nN");
    assert_eq!(frag_on, format!("{FOREIGN_OPEN}C {FOREIGN_CLOSE}\nN"));

    let fwd_on = render_marked(&env, "clean_fwd", &req, None).unwrap();
    let fwd_off = render_marked(&env, "clean_fwd", &RequestContext::default(), None).unwrap();
    assert_eq!(fwd_off, "C \nLINEC \nLINE");
    assert_eq!(
        fwd_on,
        format!("{FOREIGN_OPEN}C {FOREIGN_CLOSE}\nLINE{FOREIGN_OPEN}C {FOREIGN_CLOSE}\nLINE")
    );
}

#[test]
fn failed_write_inside_custom_block_preserves_capture_credit_for_recovery() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@try_then_forward()@if(true)OK @endif\n@endtry_then_forward",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .block_directive_fn(
        "try_then_forward",
        "endtry_then_forward",
        |_, body, out, _| {
            // Try writing a giant string that fails the output limit, catch it,
            // then forward the already-paid body cleanly.
            let oversized = "x".repeat(500);
            assert!(out.raw(&oversized).is_err());
            out.raw(body.as_str())
        },
    )
    .unwrap()
    .build();

    let req = marked_request(RenderBudget::new(Limits {
        output: 120,
        ..Limits::default()
    }));
    let html = render_marked(&env, "page", &req, None).unwrap();
    assert_eq!(html, format!("{OPEN}OK {CLOSE}"));
}

#[test]
fn marked_html_value_replays_through_echoes_static_objects_and_captures() {
    use oxblade::value::{Arg, Object, Value, ValueMap};

    struct ViewHost {
        env: Arc<Environment<MemoryLoader>>,
    }

    impl std::fmt::Debug for ViewHost {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("ViewHost")
        }
    }

    impl Object<'static> for ViewHost {
        fn type_name(&self) -> &'static str {
            "view_host"
        }

        fn as_any(&self) -> Option<&dyn std::any::Any> {
            Some(self)
        }

        fn method(
            &self,
            name: &str,
            args: Vec<Arg<'static, '_>>,
        ) -> Option<oxblade::error::Result<Value<'static>>> {
            if name == "render_child" && args.is_empty() {
                let req = marked_request(RenderBudget::new(Limits::default()));
                return Some(
                    self.env
                        .render_marked_layers("child", [], &req, None)
                        .map(Value::marked_html),
                );
            }
            if name == "echo_arg"
                && let [Arg::Value(value)] = args.as_slice()
            {
                return Some(value.display().map(Value::string));
            }
            None
        }
    }

    let child_env = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "<div>@if(true)P @endif</div>"))
            .structural_instrumentation(registration())
            .unwrap()
            .build(),
    );

    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.box", "<B>{{ slot }}</B>")
            .view(
                "page",
                "{{ piece }}|{!! piece !!}|<x-box>{{ host.render_child() }}</x-box>|\
                 {{ piece.to_string() + '!' }}|{{ piece.to_string().len() }}|\
                 {{ piece.to_string() == '<div>P </div>' }}|{{ host.echo_arg(piece) }}|@json(piece)",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let on_req = marked_request(RenderBudget::new(Limits::default()));
    let piece = child_env
        .render_marked_layers("child", [], &on_req, None)
        .unwrap();
    let marked_val = Value::marked_html(piece);
    assert!(
        !format!("{marked_val:?}").contains(OPEN),
        "Debug must not expose markers: {marked_val:?}"
    );

    let top_level = ValueMap::from([
        ("piece".into(), marked_val),
        (
            "host".into(),
            Value::object(ViewHost {
                env: Arc::clone(&child_env),
            }),
        ),
    ]);
    let top_level_rebound = oxblade::value::__rebind_static_layer(top_level.clone()).unwrap();
    let marked_out = env
        .__adapter_render_marked_layers_with_top_level("page", [], top_level_rebound, &on_req, None)
        .unwrap();
    let mut response = oxblade::extend::MarkedResponse::new(on_req.budget.as_ref().unwrap());
    response.write_marked(marked_out).unwrap();
    let wire = String::from_utf8(response.into_response().into_response_bytes()).unwrap();
    let marked_div = format!("<div>{OPEN}P {CLOSE}</div>");
    assert_eq!(
        wire,
        format!(
            r#"{marked_div}|{marked_div}|<B>{marked_div}</B>|&lt;div&gt;P &lt;/div&gt;!|13|true|&lt;div&gt;P &lt;/div&gt;|"\u003Cdiv\u003EP \u003C\/div\u003E""#
        )
    );

    // Clean value render strips markers even when Value::marked_html is passed in.
    let clean_out = env
        .__adapter_render_layers_with_top_level("page", [], top_level, &on_req, None)
        .unwrap();
    assert_eq!(
        clean_out,
        r#"<div>P </div>|<div>P </div>|<B><div>P </div></B>|&lt;div&gt;P &lt;/div&gt;!|13|true|&lt;div&gt;P &lt;/div&gt;|"\u003Cdiv\u003EP \u003C\/div\u003E""#
    );
    assert_eq!(wire.replace(OPEN, "").replace(CLOSE, ""), clean_out);

    // Output limit enforced when echoing Value::marked_html with markers.
    let tight_req = marked_request(RenderBudget::new(Limits {
        output: 30,
        ..Limits::default()
    }));
    let piece2 = child_env
        .render_marked_layers("child", [], &on_req, None)
        .unwrap();
    let tight_env = Environment::builder(MemoryLoader::new().view("p", "{{ piece }}"))
        .structural_instrumentation(registration())
        .unwrap()
        .build();
    let err = tight_env
        .__adapter_render_marked_layers_with_top_level(
            "p",
            [],
            ValueMap::from([("piece".into(), Value::marked_html(piece2))]),
            &tight_req,
            None,
        )
        .err()
        .expect("expected output limit on marked value echo");
    assert_eq!(err.kind, ErrorKind::Limit);

    // Parity with Value::Html across str::*, php::*, collections, @class, unwrap_or,
    // equality, and field/index rejection.
    let parity_env = Environment::builder(
        MemoryLoader::new()
            .view(
                "ops",
                "{{ str::upper(piece) }}|{{ piece.contains(piece) }}|{{ php::strlen(piece) }}|\
                 {{ php::loose_eq(piece, '<div>P </div>') }}|{{ php::offset_get(piece, 0) }}|\
                 {{ php::json_encode([piece]) }}|{{ collect([piece]).to_json() }}|\
                 <i @class(piece)></i>|{{ piece.unwrap_or('fb') }}|{{ piece == plain }}",
            )
            .view("bad_field", "{{ piece?.foo }}")
            .view("bad_index", "{{ piece?['foo'] }}"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .build();
    let p_marked = Value::marked_html(
        child_env
            .render_marked_layers("child", [], &on_req, None)
            .unwrap(),
    );
    let p_plain = Value::html("<div>P </div>");
    let ops_marked = parity_env
        .__adapter_render_marked_layers_with_top_level(
            "ops",
            [],
            ValueMap::from([
                ("piece".into(), p_marked.clone()),
                ("plain".into(), p_plain.clone()),
            ]),
            &on_req,
            None,
        )
        .unwrap();
    let ops_plain = parity_env
        .__adapter_render_layers_with_top_level(
            "ops",
            [],
            ValueMap::from([
                ("piece".into(), p_plain.clone()),
                ("plain".into(), p_plain.clone()),
            ]),
            &on_req,
            None,
        )
        .unwrap();
    assert_eq!(ops_marked.html().as_str(), ops_plain);
    let mut ops_resp = oxblade::extend::MarkedResponse::new(on_req.budget.as_ref().unwrap());
    ops_resp.write_marked(ops_marked).unwrap();
    let ops_wire = String::from_utf8(ops_resp.into_response().into_response_bytes()).unwrap();
    // piece.unwrap_or('fb') preserves markers, while all string/php/collection results stay clean.
    assert_eq!(ops_wire.matches(OPEN).count(), 1, "{ops_wire}");
    assert_eq!(ops_wire.replace(OPEN, "").replace(CLOSE, ""), ops_plain);

    // Optional field read and optional index must fail identically to Value::Html.
    for view_name in ["bad_field", "bad_index"] {
        let marked_err = parity_env
            .__adapter_render_marked_layers_with_top_level(
                view_name,
                [],
                ValueMap::from([("piece".into(), p_marked.clone())]),
                &on_req,
                None,
            )
            .err()
            .expect("MarkedHtmlObject must reject field/index like Value::Html");
        let plain_err = parity_env
            .__adapter_render_layers_with_top_level(
                view_name,
                [],
                ValueMap::from([("piece".into(), p_plain.clone())]),
                &on_req,
                None,
            )
            .expect_err("Value::Html rejects field/index");
        assert_eq!(marked_err.message, plain_err.message);
    }
}

#[test]
fn direct_prefix_slots_marked_forwards_markers_and_enforces_budgets() {
    use oxblade::{
        extend::MarkedResponse,
        value::{Value, ValueMap},
    };

    let child_env = Arc::new(
        Environment::builder(MemoryLoader::new().view(
            "child",
            "<article><header>{{ page_header }}</header>{{ slot }}</article>",
        ))
        .structural_instrumentation(registration())
        .unwrap()
        .build(),
    );

    let slot_fragments: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_names: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clean_text: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let child_for_cb = Arc::clone(&child_env);
    let fragments_for_cb = Arc::clone(&slot_fragments);
    let names_for_cb = Arc::clone(&seen_names);
    let text_for_cb = Arc::clone(&seen_clean_text);

    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<main><x-ox-panel><x-slot:pageHeader>@if(true)<h1>H</h1>@endif</x-slot:pageHeader> @if(true)<b>slot</b>@endif</x-ox-panel></main>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("ox", move |_, _, context, output| {
        let slots = context.slots();
        *names_for_cb.lock().unwrap() = slots.names().map(str::to_owned).collect();
        assert!(slots.marked("missing")?.is_none());

        // `text()` stays clean even inside marked renders.
        *text_for_cb.lock().unwrap() = vec![slots.text("slot"), slots.text("pageHeader")];

        let default_slot = slots.marked("slot")?.expect("default slot present");
        let header_slot = slots.marked("pageHeader")?.expect("named slot present");

        // Record finalized slotFragments using the active budget when present.
        if let Some(budget) = context.request().budget.as_ref() {
            let mut recorded = Vec::new();
            for (label, carrier) in [
                ("slot", default_slot.forward_copy(budget)?),
                ("page_header", header_slot.forward_copy(budget)?),
            ] {
                let mut resp = MarkedResponse::new(budget);
                resp.write_marked(carrier)?;
                let wire = String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
                recorded.push((label.to_owned(), wire));
            }
            *fragments_for_cb.lock().unwrap() = recorded;
        }

        // Forward both slots as Value::marked_html into the child's marked render.
        let top_level = ValueMap::from([
            ("slot".into(), Value::marked_html(default_slot)),
            ("page_header".into(), Value::marked_html(header_slot)),
        ]);
        let child_rendered = child_for_cb.__adapter_render_marked_layers_with_top_level(
            "child",
            [],
            top_level,
            context.request(),
            None,
        )?;
        output.write_marked(child_rendered)?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    // 1. Marked response preserves markers in both the child render and slotFragments.
    let on_req = marked_request(RenderBudget::new(Limits::default()));
    let marked = render_marked(&env, "page", &on_req, None).unwrap();
    let expected_marked = format!(
        "<main><article><header>{OPEN}<h1>H</h1>{CLOSE}</header>{OPEN}<b>slot</b>{CLOSE}</article></main>"
    );
    assert_eq!(marked, expected_marked);
    assert_eq!(
        *seen_names.lock().unwrap(),
        vec!["page_header".to_owned(), "slot".to_owned()]
    );
    assert_eq!(
        *seen_clean_text.lock().unwrap(),
        vec!["<b>slot</b>".to_owned(), "<h1>H</h1>".to_owned()]
    );
    assert_eq!(
        *slot_fragments.lock().unwrap(),
        vec![
            ("slot".to_owned(), format!("{OPEN}<b>slot</b>{CLOSE}")),
            ("page_header".to_owned(), format!("{OPEN}<h1>H</h1>{CLOSE}")),
        ]
    );

    // 2. Clean value render (even with StructuralRender::markers(true)) strips all marker sites.
    slot_fragments.lock().unwrap().clear();
    let clean_value = env.render_layers("page", [], &on_req, None).unwrap();
    let expected_clean = "<main><article><header><h1>H</h1></header><b>slot</b></article></main>";
    assert_eq!(clean_value, expected_clean);
    assert_eq!(
        *slot_fragments.lock().unwrap(),
        vec![
            ("slot".to_owned(), "<b>slot</b>".to_owned()),
            ("page_header".to_owned(), "<h1>H</h1>".to_owned()),
        ]
    );

    // 3. Markers-off response stays clean.
    let off = render_marked(&env, "page", &RequestContext::default(), None).unwrap();
    assert_eq!(off, expected_clean);

    // 4. Plain-text render rejects `Slots::marked`.
    let plain_env =
        Environment::builder(MemoryLoader::new().view("plain", "<x-ox-panel>hello</x-ox-panel>"))
            .plain_text(true)
            .component_prefix("ox", |_, _, context, _| {
                let _ = context.slots().marked("slot")?;
                Ok(PrefixComponentRender::Direct)
            })
            .build();
    let err = plain_env.render("plain", Default::default()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render, "{err}");
    assert!(
        err.to_string()
            .contains("plain-text slot is not trusted HTML"),
        "{err}"
    );

    // 5. WP63 output and work budgets are enforced before cloning the slot.
    let budget_env = Environment::builder(MemoryLoader::new().view(
        "big",
        "<x-ox-panel>@if(true)<b>12345678901234567890</b>@endif</x-ox-panel>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("ox", |_, _, context, output| {
        let slot = context.slots().marked("slot")?.unwrap();
        output.write_marked(slot)?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let tight_output = marked_request(RenderBudget::new(Limits {
        output: 90,
        ..Limits::default()
    }));
    let err = render_marked(&budget_env, "big", &tight_output, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");

    let tight_work = marked_request(RenderBudget::new(Limits::default()).with_work_limit(80));
    let err = render_marked(&budget_env, "big", &tight_work, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");

    // Isolated output-budget test: dropping the slot before write_marked proves
    // Slots::marked itself enforces Limits::output on a fresh budget.
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let entered_cb = Arc::clone(&entered);
    let drop_env = Environment::builder(MemoryLoader::new().view(
        "big",
        "<x-ox-panel>@if(true)<b>12345678901234567890</b>@endif</x-ox-panel>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("ox", move |_, _, context, _| {
        entered_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        let _slot = context.slots().marked("slot")?.unwrap();
        Ok(PrefixComponentRender::Direct)
    })
    .build();
    let fresh_tight_output = marked_request(RenderBudget::new(Limits {
        output: 90,
        ..Limits::default()
    }));
    let err = render_marked(&drop_env, "big", &fresh_tight_output, None).unwrap_err();
    assert!(
        entered.load(std::sync::atomic::Ordering::SeqCst),
        "component callback must run so Slots::marked itself hits the output limit"
    );
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");

    // Named `<x-slot name="...">` syntax works identically to `<x-slot:...>`, and
    // `render_section_layers` (`without_structural`) inside a marked request gets clean MarkedHtml.
    let nested_wire: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let nested_wire_cb = Arc::clone(&nested_wire);
    let at_slot_env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                r#"<x-ox-panel><x-slot name="title">@if(true)<h1>T</h1>@endif</x-slot> @if(true)<b>body</b>@endif</x-ox-panel>"#,
            )
            .view(
                "sec_page",
                r#"@section('body')<x-ox-panel><x-slot name="title">@if(true)<h1>T</h1>@endif</x-slot> @if(true)<b>body</b>@endif</x-ox-panel>@endsection"#,
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("ox", move |_, _, context, output| {
        let title = context.slots().marked("title")?.expect("title slot");
        let body = context.slots().marked("slot")?.expect("default slot");
        if let Some(budget) = context.request().budget.as_ref() {
            let mut resp = MarkedResponse::new(budget);
            resp.write_marked(body.forward_copy(budget)?)?;
            *nested_wire_cb.lock().unwrap() =
                String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
        }
        output.write_marked(title)?;
        output.write_marked(body)?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();
    let at_slot_out = render_marked(&at_slot_env, "page", &on_req, None).unwrap();
    assert_eq!(
        at_slot_out,
        format!("{OPEN}<h1>T</h1>{CLOSE}{OPEN}<b>body</b>{CLOSE}")
    );
    assert_eq!(
        *nested_wire.lock().unwrap(),
        format!("{OPEN}<b>body</b>{CLOSE}")
    );

    // Under `render_section_layers` (`without_structural`), even with `on_req`,
    // Slots::marked strips marker sites.
    nested_wire.lock().unwrap().clear();
    let sections = at_slot_env
        .render_section_layers("sec_page", [], &on_req)
        .unwrap();
    assert_eq!(
        sections.get("body").map(String::as_str),
        Some("<h1>T</h1><b>body</b>")
    );
    assert_eq!(*nested_wire.lock().unwrap(), "<b>body</b>");
}

#[test]
fn marked_html_trusted_bytes_round_trips_lazy_slot_across_requests_and_enforces_budgets() {
    use oxblade::{
        extend::{MarkedHtml, MarkedResponse},
        value::{Value, ValueMap},
    };

    // Request 1 (mount): capture default & named slots from a direct prefix callback
    // and serialize them to bytes as if persisting inside a signed snapshot.
    type SavedSlots = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
    let saved_slots: SavedSlots = Arc::new(Mutex::new(Vec::new()));
    let saved_for_cb = Arc::clone(&saved_slots);

    let mount_env = Environment::builder(MemoryLoader::new().view(
        "parent",
        "<section><x-ox-lazy><x-slot:header>@if(true)<h1>H</h1>@endif</x-slot:header> @if(true)<b>slot</b>@endif</x-ox-lazy></section>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix("ox", move |_, _, context, output| {
        let slots = context.slots();
        let default_slot = slots.marked("slot")?.expect("default slot present");
        let header_slot = slots.marked("header")?.expect("named slot present");
        *saved_for_cb.lock().unwrap() = vec![
            ("slot".to_owned(), default_slot.to_bytes()),
            ("header".to_owned(), header_slot.to_bytes()),
        ];
        output.raw("<div wire:lazy></div>")?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let mount_req = marked_request(RenderBudget::new(Limits::default()));
    let mount_html = render_marked(&mount_env, "parent", &mount_req, None).unwrap();
    assert_eq!(mount_html, "<section><div wire:lazy></div></section>");
    let persisted = saved_slots.lock().unwrap().clone();
    assert_eq!(persisted.len(), 2);

    // Request 2 (__lazyLoad): fresh Environment and fresh RenderBudget restore both slots.
    let resume_env = Environment::builder(MemoryLoader::new().view(
        "lazy_child",
        "<article><header>{{ header }}</header>{{ slot }}</article>",
    ))
    .structural_instrumentation(registration())
    .unwrap()
    .build();

    let resume_budget = RenderBudget::new(Limits::default()).with_work_limit(100_000);
    let resume_req = marked_request(resume_budget.clone());
    let slot_carrier = MarkedHtml::from_trusted_bytes(&persisted[0].1, &resume_budget)
        .unwrap()
        .expect("default slot restores");
    let header_carrier = MarkedHtml::from_trusted_bytes(&persisted[1].1, &resume_budget)
        .unwrap()
        .expect("header slot restores");

    // Clean inspection and JSON serialization stay marker-free.
    assert_eq!(slot_carrier.html().as_str(), "<b>slot</b>");
    assert_eq!(
        serde_json::to_string(&slot_carrier).unwrap(),
        r#""<b>slot</b>""#
    );

    // Restored carrier works for both slotFragments (MarkedResponse) and marked child render.
    let mut frag_resp = MarkedResponse::new(&resume_budget);
    frag_resp
        .write_marked(slot_carrier.forward_copy(&resume_budget).unwrap())
        .unwrap();
    assert_eq!(
        String::from_utf8(frag_resp.into_response().into_response_bytes()).unwrap(),
        format!("{OPEN}<b>slot</b>{CLOSE}")
    );

    let child_marked = resume_env
        .__adapter_render_marked_layers_with_top_level(
            "lazy_child",
            [],
            ValueMap::from([
                ("slot".into(), Value::marked_html(slot_carrier)),
                ("header".into(), Value::marked_html(header_carrier)),
            ]),
            &resume_req,
            None,
        )
        .unwrap();
    let mut child_resp = MarkedResponse::new(&resume_budget);
    child_resp.write_marked(child_marked).unwrap();
    assert_eq!(
        String::from_utf8(child_resp.into_response().into_response_bytes()).unwrap(),
        format!(
            "<article><header>{OPEN}<h1>H</h1>{CLOSE}</header>{OPEN}<b>slot</b>{CLOSE}</article>"
        )
    );

    // Forwarding the restored carrier into a CLEAN render emits zero markers.
    let clean_budget = RenderBudget::new(Limits::default());
    let clean_slot = MarkedHtml::from_trusted_bytes(&persisted[0].1, &clean_budget)
        .unwrap()
        .unwrap();
    let clean_header = MarkedHtml::from_trusted_bytes(&persisted[1].1, &clean_budget)
        .unwrap()
        .unwrap();
    let clean_out = resume_env
        .__adapter_render_layers_with_top_level(
            "lazy_child",
            [],
            ValueMap::from([
                ("slot".into(), Value::marked_html(clean_slot)),
                ("header".into(), Value::marked_html(clean_header)),
            ]),
            &RequestContext::default(),
            None,
        )
        .unwrap();
    assert_eq!(
        clean_out,
        "<article><header><h1>H</h1></header><b>slot</b></article>"
    );

    // Clean (marker-free) MarkedHtml also round-trips cleanly.
    let plain_env = Environment::builder(MemoryLoader::new().view("p", "<b>plain</b>")).build();
    let plain_marked = plain_env
        .render_marked_layers("p", [], &RequestContext::default(), None)
        .unwrap();
    let plain_bytes = plain_marked.to_bytes();
    let restored_plain = MarkedHtml::from_trusted_bytes(&plain_bytes, &clean_budget)
        .unwrap()
        .expect("clean marked HTML restores");
    assert_eq!(restored_plain.html().as_str(), "<b>plain</b>");
    let mut plain_resp = MarkedResponse::new(&clean_budget);
    plain_resp.write_marked(restored_plain).unwrap();
    assert_eq!(
        String::from_utf8(plain_resp.into_response().into_response_bytes()).unwrap(),
        "<b>plain</b>"
    );

    // Budget enforcement on restore: work limit and output limit both return ErrorKind::Limit.
    let tight_work = RenderBudget::new(Limits::default()).with_work_limit(10);
    let err = MarkedHtml::from_trusted_bytes(&persisted[0].1, &tight_work)
        .err()
        .expect("work limit must reject restore");
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");

    let tight_output = RenderBudget::new(Limits {
        output: 20,
        ..Limits::default()
    });
    let err = MarkedHtml::from_trusted_bytes(&persisted[0].1, &tight_output)
        .err()
        .expect("output limit must reject restore");
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
}

#[test]
fn prefix_component_options_preserve_raw_slots_adjacent_markers_and_closing_newlines() {
    use oxblade::extend::PrefixComponentOptions;

    let raw_opts = PrefixComponentOptions::new()
        .preserve_slots(true)
        .preserve_closing_newline(true);

    let loader = MemoryLoader::new()
        .view(
            "adjacent",
            "<x-probe-panel><x-slot:heading>H</x-slot:heading>@if(true)<b>S</b>@endif</x-probe-panel>",
        )
        .view(
            "namespaced_adjacent",
            "<wire:panel><x-slot:heading>H</x-slot:heading>@if(true)<b>S</b>@endif</wire:panel>\n<b>after</b>",
        )
        .view(
            "raw_slot_bytes",
            "<main><x-probe-panel><x-slot name=\"pageTitle\"> H </x-slot><b>S</b> </x-probe-panel></main>",
        )
        .view(
            "newline_close",
            "<main><x-probe-panel>child</x-probe-panel>\n<b>next</b></main>",
        )
        .view(
            "nested_stock_card",
            "<x-probe-panel><x-card><x-slot:extra>@if(true)A @endif</x-slot:extra>@if(true)X @endif</x-card><x-slot:heading>H</x-slot:heading>@if(true)<b>S</b>@endif</x-probe-panel>",
        )
        .view("components.card", "<div>{{ extra }}|{{ slot }}</div>")
        .view(
            "view_fallback",
            "<x-viewprobe-panel><x-slot name=\"pageTitle\"> @if(true)<b>H</b>@endif </x-slot> @if(true)<b>B</b>@endif </x-viewprobe-panel>",
        )
        .view("rendered_panel", "<section>{{ page_title }}|{{ slot }}</section>")
        .view(
            "whitespace_only_slot",
            "<main><x-probe-panel><x-slot name=\"blank\">   </x-slot>   </x-probe-panel></main>",
        );

    let env = Environment::builder(loader)
        .structural_instrumentation(registration())
        .unwrap()
        .tag_namespace("wire", "probe")
        .unwrap()
        .component_prefix_with_options("probe", raw_opts, |_, _, cx, out| {
            let slots = cx.slots();
            let names: Vec<_> = slots.names().collect();
            if names.contains(&"pageTitle") {
                assert_eq!(names, ["pageTitle", "slot"]);
                // text() stays backward-compatible (snake_case + trimmed).
                assert_eq!(slots.text("pageTitle"), "H");
                assert_eq!(slots.text("page_title"), "H");
                assert_eq!(slots.text("slot"), "<b>S</b>");
                // marked() preserves raw name + untrimmed bytes (with snake_case fallback).
                let by_raw = slots.marked("pageTitle")?.unwrap();
                let by_snake = slots.marked("page_title")?.unwrap();
                assert_eq!(by_raw.html().as_str(), " H ");
                assert_eq!(by_snake.html().as_str(), " H ");
                out.write_marked(by_raw)?;
                out.write_marked(slots.marked("slot")?.unwrap())?;
            } else if names.contains(&"blank") {
                assert_eq!(names, ["blank", "slot"]);
                assert_eq!(slots.text("blank"), "");
                assert_eq!(slots.text("slot"), "");
                assert_eq!(slots.marked("blank")?.unwrap().html().as_str(), "   ");
                assert_eq!(slots.marked("slot")?.unwrap().html().as_str(), "   ");
                out.write_marked(slots.marked("blank")?.unwrap())?;
                out.raw("|")?;
                out.write_marked(slots.marked("slot")?.unwrap())?;
            } else {
                out.write_marked(slots.marked("slot")?.unwrap())?;
            }
            Ok(PrefixComponentRender::Direct)
        })
        .component_prefix_with_options("viewprobe", raw_opts, |_, _, _, _| {
            Ok(PrefixComponentRender::View("rendered_panel".into()))
        })
        .build();

    let req = marked_request(RenderBudget::new(Limits::default()));

    // Item 1: closing named slot adjacent to @if retains opening marker inside preserve_slots prefix.
    assert_eq!(
        render_marked(&env, "adjacent", &req, None).unwrap(),
        format!("{OPEN}<b>S</b>{CLOSE}")
    );
    // Works identically through a tag_namespace AND preserves closing newline (Item 3).
    assert_eq!(
        render_marked(&env, "namespaced_adjacent", &req, None).unwrap(),
        format!("{OPEN}<b>S</b>{CLOSE}\n<b>after</b>")
    );
    // Item 2: raw authored slot name and untrimmed slot bodies.
    assert_eq!(
        render_marked(&env, "raw_slot_bytes", &req, None).unwrap(),
        "<main> H <b>S</b> </main>"
    );
    // All-whitespace raw slots preserve exact bytes without panicking on trim ranges.
    assert_eq!(
        render_marked(&env, "whitespace_only_slot", &req, None).unwrap(),
        "<main>   |   </main>"
    );
    // Item 3: paired closing prefix tag preserves trailing newline.
    assert_eq!(
        render_marked(&env, "newline_close", &req, None).unwrap(),
        "<main>child\n<b>next</b></main>"
    );
    // Nested stock <x-card> inside preserve_slots prefix keeps stock Blade semantics
    // (`</x-slot:extra>@if` omits opener in stock Blade), while outer preserve_slots keeps opener.
    assert_eq!(
        render_marked(&env, "nested_stock_card", &req, None).unwrap(),
        format!("<div>{OPEN}A {CLOSE}|X {CLOSE}</div>{OPEN}<b>S</b>{CLOSE}")
    );
    // PrefixComponentRender::View trims untrimmed SlotValue cleanly under budget.
    assert_eq!(
        render_marked(&env, "view_fallback", &req, None).unwrap(),
        format!("<section>{OPEN}<b>H</b>{CLOSE}|{OPEN}<b>B</b>{CLOSE}</section>")
    );
}

#[test]
fn region_render_body_marked_and_write_marked_preserve_section_parent() {
    use oxblade::{MarkedHtml, value::ValueMap};

    let loader = MemoryLoader::new()
        .view("layout", "<main>@section('body')BASE{{ '' }}@show</main>")
        .view(
            "page",
            "@extends('layout')\n@section('body')\n@probe()\n@parent{{ '' }}@if(true)<b>S</b>@endif\n@endprobe\n@endsection",
        )
        .view(
            "wrapped",
            "@extends('layout')\n@section('body')\n@wrap()\n@parent{{ '' }}@if(true)<b>S</b>@endif\n@endwrap\n@endsection",
        );

    let env = Environment::builder(loader)
        .structural_instrumentation(registration())
        .unwrap()
        .region_fn(
            "probe",
            "endprobe",
            Registration::new("probe.region.parent", "1"),
            |region| {
                let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
                region.out().write_marked(body)
            },
        )
        .unwrap()
        .region_fn(
            "wrap",
            "endwrap",
            Registration::new("probe.region.wrap", "1"),
            |region| {
                let budget = region
                    .request()
                    .budget
                    .clone()
                    .unwrap_or_else(|| RenderBudget::new(Limits::default()));
                let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
                // Inserting wrapper HTML before @parent shifts both markers and parent offsets.
                let body =
                    body.with_html_inserted(0, &oxblade::Html::new("<i>pre</i>"), &budget)?;
                // forward_copy also preserves parent positions.
                let copy = body.forward_copy(&budget)?;
                // to_bytes drops @parent (still valid v1 record with markers).
                let wire = copy.to_bytes();
                assert!(MarkedHtml::from_trusted_bytes(&wire, &budget)?.is_some());
                region.out().write_marked(body)
            },
        )
        .unwrap()
        .build();

    // Marked response preserves BOTH BASE (section @parent) and morph markers.
    let req = marked_request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render_marked(&env, "page", &req, None).unwrap(),
        format!("<main>BASE{OPEN}<b>S</b>{CLOSE}</main>")
    );
    // Markers-off render via render_body_marked + write_marked also preserves BASE.
    assert_eq!(
        render_marked(&env, "page", &RequestContext::default(), None).unwrap(),
        "<main>BASE<b>S</b></main>"
    );
    // Clean render_layers also preserves BASE.
    assert_eq!(
        env.render_layers("page", [], &RequestContext::default(), None)
            .unwrap(),
        "<main>BASE<b>S</b></main>"
    );
    // with_html_inserted shifts @parent correctly before BASE.
    assert_eq!(
        render_marked(&env, "wrapped", &req, None).unwrap(),
        format!("<main><i>pre</i>BASE{OPEN}<b>S</b>{CLOSE}</main>")
    );
}

#[test]
fn lazy_block_body_render_marked_captures_detached_markers_and_parents() {
    use oxblade::extend::MarkedResponse;

    let detached: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&detached);
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "<main>@script()@if(true)<script>window.x = 1</script>@endif @endscript<b>body</b></main>",
            )
            .view("layout", "<main>@section('body')BASE{{ '' }}@show</main>")
            .view(
                "section_page",
                "@extends('layout')\n@section('body')\n@forward()\n@parent{{ '' }}@if(true)<b>S</b>@endif\n@endforward\n@endsection",
            )
            .view(
                "loop_page",
                "@foreach(i in [1, 2])@chk()@if(i == 1)@break @endif @endchk @endforeach",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .block_directive_fn_lazy("script", "endscript", move |_, body, _, cx| {
        let marked = body.render_marked()?;
        // Second call (render or render_marked) fails cleanly.
        assert!(body.render().is_err());
        assert!(body.render_marked().is_err());
        assert!(!body.interrupted());
        assert!(!body.has_deferred_parent());
        assert_eq!(marked.html().as_str(), "<script>window.x = 1</script> ");
        let budget = cx
            .request()
            .budget
            .clone()
            .unwrap_or_else(|| RenderBudget::new(Limits::default()));
        let mut resp = MarkedResponse::new(&budget);
        resp.write_marked(marked)?;
        let wire = String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
        record.lock().unwrap().push(wire);
        Ok(())
    })
    .unwrap()
    .block_directive_fn_lazy("forward", "endforward", |_, body, out, _| {
        let marked = body.render_marked()?;
        assert!(body.has_deferred_parent());
        out.write_marked(marked)
    })
    .unwrap()
    .block_directive_fn_lazy("chk", "endchk", |_, body, out, _| {
        let marked = body.render_marked()?;
        assert!(body.interrupted());
        out.write_marked(marked)
    })
    .unwrap()
    .build();

    // 1. Marked render captures both markers inside detached effects.
    let req = marked_request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render_marked(&env, "page", &req, None).unwrap(),
        "<main><b>body</b></main>"
    );
    assert_eq!(
        *detached.lock().unwrap(),
        vec![format!("{OPEN}<script>window.x = 1</script>{CLOSE} ")]
    );

    // 2. Clean render produces marker-free detached MarkedHtml.
    detached.lock().unwrap().clear();
    assert_eq!(
        env.render_layers("page", [], &req, None).unwrap(),
        "<main><b>body</b></main>"
    );
    assert_eq!(
        *detached.lock().unwrap(),
        vec!["<script>window.x = 1</script> ".to_owned()]
    );

    // 3. Forwarding Body::render_marked into out.write_marked preserves @parent + markers.
    assert_eq!(
        render_marked(&env, "section_page", &req, None).unwrap(),
        format!("<main>BASE{OPEN}<b>S</b>{CLOSE}</main>")
    );

    // 4. Loop interruption flag is reported accurately.
    let _ = render_marked(&env, "loop_page", &req, None).unwrap();

    // 5. Plain-text render rejects Body::render_marked before executing the body.
    let plain_env = Environment::builder(MemoryLoader::new().view("p", "@script()hi @endscript"))
        .plain_text(true)
        .block_directive_fn_lazy("script", "endscript", |_, body, _, _| {
            let _ = body.render_marked()?;
            Ok(())
        })
        .unwrap()
        .build();
    let err = plain_env.render("p", Default::default()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render, "{err}");
    assert!(err.message.contains("plain-text"), "{err}");
}

#[test]
fn prefix_options_partition_caches_resist_tag_contamination_and_meter_parent_replay() {
    use oxblade::{
        compile::Program,
        extend::{MarkedResponse, PrefixComponentOptions},
        loader::{CompileConfig, Loader, Source},
        span::FileId,
        value::ValueMap,
    };
    use std::collections::HashMap;

    type ProgramCache = HashMap<(Source, CompileConfig), Arc<Program>>;

    #[derive(Clone)]
    struct SharedCacheLoader {
        inner: MemoryLoader,
        cache: Arc<Mutex<ProgramCache>>,
    }

    impl Loader for SharedCacheLoader {
        fn load(&self, name: &str) -> oxblade::error::Result<Source> {
            self.inner.load(name)
        }
        fn compile_with_config(
            &self,
            source: &Source,
            file: FileId,
            config: &CompileConfig,
            compile: &mut dyn FnMut() -> oxblade::error::Result<Program>,
        ) -> oxblade::error::Result<Arc<Program>> {
            let _ = file;
            let key = (source.clone(), config.clone());
            if let Some(hit) = self.cache.lock().unwrap().get(&key) {
                return Ok(Arc::clone(hit));
            }
            let program = Arc::new(compile()?);
            self.cache.lock().unwrap().insert(key, Arc::clone(&program));
            Ok(program)
        }
    }

    let raw_opts = PrefixComponentOptions::new()
        .preserve_slots(true)
        .preserve_closing_newline(true);

    // 1. Attribute/echo tag-like text and malformed tags cannot desync or cause quadratic
    // projection scanning when preserve_slots(true) is active.
    let contaminated = concat!(
        "<x-probe-panel>",
        "<x-slot name=\"t\" data-x=\"<x-card>\">H</x-slot>",
        "{{ '<x-card>' }}",
        "< x-probe-panel>",
        "<x-slot:k>K</x-slot:k>@if(true)<b>S</b>@endif",
        "</x-probe-panel>",
    );
    let malformed = format!(
        "{}{}{}{}{}",
        "</x-slot ".repeat(200),
        "<x-a (".repeat(200),
        "<x-a>".repeat(200),
        "</x-b>".repeat(200),
        "<x-probe-panel><x-slot:h>H</x-slot:h>@if(true)<b>ok</b>@endif</x-probe-panel>"
    );
    let env = Environment::builder(
        MemoryLoader::new()
            .view("contaminated", contaminated)
            .view("malformed", malformed)
            .view(
                "dyn_page",
                "<main><x-dynamic-component component=\"card\"><x-slot:heading>H</x-slot:heading>@if(true)<b>X</b>@endif</x-dynamic-component>\n<i>next</i></main>",
            )
            .view("components.card", "<div>{{ heading }}|{{ slot }}</div>"),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .component_prefix_with_options("probe", raw_opts, |_, _, cx, out| {
        out.write_marked(cx.slots().marked("slot")?.unwrap())?;
        Ok(PrefixComponentRender::Direct)
    })
    // Registering a literal "dynamic" prefix with raw options must NOT affect
    // built-in <x-dynamic-component>.
    .component_prefix_with_options("dynamic", raw_opts, |_, _, _, _| {
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    let req = marked_request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render_marked(&env, "contaminated", &req, None).unwrap(),
        format!("&lt;x-card&gt;< x-probe-panel>{OPEN}<b>S</b>{CLOSE}")
    );
    // Malformed tags fail cleanly with Parse (fast, linear time, no panic/hang).
    assert_eq!(
        render_marked(&env, "malformed", &req, None)
            .unwrap_err()
            .kind,
        ErrorKind::Parse
    );
    // Built-in <x-dynamic-component> keeps stock Blade semantics (`</x-slot>` drops opener,
    // closing tag eats trailing newline).
    assert_eq!(
        render_marked(&env, "dyn_page", &req, None).unwrap(),
        format!("<main><div>H|<b>X</b>{CLOSE}</div><i>next</i></main>")
    );

    // 2. Shared program cache partitions compiled programs between default and opted-in
    // prefix options (and exact component aliases shadowing a prefix).
    let cache = Arc::new(Mutex::new(HashMap::new()));
    let shared_loader = SharedCacheLoader {
        inner: MemoryLoader::new()
            .view(
                "p",
                "<main><x-probe-panel><x-slot:h> H </x-slot:h>B </x-probe-panel>\n<i>after</i></main>",
            )
            .view("exact_view", "<span>{{ h }}|{{ slot }}</span>"),
        cache: Arc::clone(&cache),
    };
    let stock_env = Environment::builder(shared_loader.clone())
        .component_prefix("probe", |_, _, cx, out| {
            out.write_marked(cx.slots().marked("h")?.unwrap())?;
            out.write_marked(cx.slots().marked("slot")?.unwrap())?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let raw_env = Environment::builder(shared_loader.clone())
        .component_prefix_with_options("probe", raw_opts, |_, _, cx, out| {
            out.write_marked(cx.slots().marked("h")?.unwrap())?;
            out.write_marked(cx.slots().marked("slot")?.unwrap())?;
            Ok(PrefixComponentRender::Direct)
        })
        .build();
    let aliased_env = Environment::builder(shared_loader)
        .component_prefix_with_options("probe", raw_opts, |_, _, cx, out| {
            out.write_marked(cx.slots().marked("slot")?.unwrap())?;
            Ok(PrefixComponentRender::Direct)
        })
        .alias_component("exact_view", "probe-panel")
        .build();

    assert_eq!(
        stock_env.render("p", Default::default()).unwrap(),
        "<main>HB<i>after</i></main>"
    );
    assert_eq!(
        raw_env.render("p", Default::default()).unwrap(),
        "<main> H B \n<i>after</i></main>"
    );
    assert_eq!(
        aliased_env.render("p", Default::default()).unwrap(),
        "<main><span>H|B</span><i>after</i></main>"
    );
    // "p" compiled under 3 distinct CompileConfigs + "exact_view" = 4 distinct cache entries.
    assert_eq!(cache.lock().unwrap().len(), 4);

    // 3. DirectiveOutput::write_marked charges output bytes for forwarded @parent positions
    // and MarkedResponse::write_marked charges work before stripping parent edits.
    let many_parents = "@parent ".repeat(16);
    let parent_env = Environment::builder(
        MemoryLoader::new()
            .view("layout", "<main>@section('b')X{{ '' }}@show</main>")
            .view(
                "p",
                format!("@extends('layout')\n@section('b')\n@probe()\n{many_parents}\n@endprobe\n@endsection"),
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .region_fn(
        "probe",
        "endprobe",
        Registration::new("probe.budget.parents", "1"),
        |region| {
            let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
            region.out().write_marked(body)
        },
    )
    .unwrap()
    .build();

    // 16 parent positions require at least 16 * size_of::<usize>() bytes on write_marked;
    // a budget that fits the 16-byte clean string (" " * 16) but not the parent offsets must fail.
    let tight_out = marked_request(RenderBudget::new(Limits {
        output: 80,
        ..Limits::default()
    }));
    let err = render_marked(&parent_env, "p", &tight_out, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");

    // MarkedResponse::write_marked charges work for parent-only ledgers before stripping them.
    let strip_env = Environment::builder(
        MemoryLoader::new()
            .view("layout", "<main>@section('b')X{{ '' }}@show</main>")
            .view(
                "p",
                format!("@extends('layout')\n@section('b')\n@sink()\n{many_parents}\n@endsink\n@endsection"),
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .region_fn(
        "sink",
        "endsink",
        Registration::new("probe.budget.strip", "1"),
        |region| {
            let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
            let tight = RenderBudget::new(Limits::default()).with_work_limit(4);
            let mut resp = MarkedResponse::new(&tight);
            let err = resp.write_marked(body).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Limit, "{err}");
            Ok(())
        },
    )
    .unwrap()
    .build();
    let _ = render_marked(&strip_env, "p", &req, None).unwrap();

    // 4. Template directives (generated token chunks) inside preserve_slots components keep
    // the enclosing component stack across segment boundaries, and @extends child views
    // ending with a preserve_closing_newline tag keep the layout separator LF.
    let gen_env = Environment::builder(
        MemoryLoader::new()
            .view(
                "directive_in_slot",
                "<x-probe-panel><x-slot:h>@badge</x-slot:h>@if(true)<b>S</b>@endif</x-probe-panel>",
            )
            .view(
                "directive_is_slot",
                "<x-probe-panel>@slot_chunk</x-probe-panel>",
            )
            .view("base_layout", "L")
            .view(
                "extends_raw",
                "@extends('base_layout')<x-probe-panel>P</x-probe-panel>",
            )
            .view(
                "extends_stock",
                "@extends('base_layout')<x-stock-panel>P</x-stock-panel>",
            ),
    )
    .structural_instrumentation(registration())
    .unwrap()
    .directive("badge", "<span>B</span>")
    .unwrap()
    .directive(
        "slot_chunk",
        "<x-slot:h>H</x-slot:h>@if(true)<b>G</b>@endif",
    )
    .unwrap()
    .component_prefix_with_options("probe", raw_opts, |_, _, cx, out| {
        out.write_marked(cx.slots().marked("slot")?.unwrap())?;
        Ok(PrefixComponentRender::Direct)
    })
    .component_prefix("stock", |_, _, cx, out| {
        out.write_marked(cx.slots().marked("slot")?.unwrap())?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();

    assert_eq!(
        render_marked(&gen_env, "directive_in_slot", &req, None).unwrap(),
        format!("{OPEN}<b>S</b>{CLOSE}")
    );
    assert_eq!(
        render_marked(&gen_env, "directive_is_slot", &req, None).unwrap(),
        format!("{OPEN}<b>G</b>{CLOSE}")
    );
    assert_eq!(
        gen_env.render("extends_raw", Default::default()).unwrap(),
        "P\nL"
    );
    assert_eq!(
        gen_env.render("extends_stock", Default::default()).unwrap(),
        "PL"
    );
}
