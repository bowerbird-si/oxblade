#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use oxblade::{
    attributes::AttributeValue,
    compile::Program,
    engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
    error::{ErrorKind, Result},
    extend::{
        AttributeQuote, LoopLeave, LoopPhase, MountSelection, ObservedAttribute, StructuralEvent,
        StructuralFrameState, StructuralFrames, StructuralInstrumentation, StructuralRender,
    },
    loader::{CompileConfig, Loader, MemoryLoader, Source},
    region::Registration,
    render::components::PrefixComponentRender,
    span::FileId,
    value::{Value, ValueMap},
};

fn registration() -> StructuralInstrumentation {
    StructuralInstrumentation::new(Registration::new("test.keys", "1")).smart_keys(
        MountSelection::default()
            .directive("mount")
            .prefix("wire")
            .observe_attribute("wire:key"),
    )
}

fn flags() -> StructuralRender {
    StructuralRender::new()
        .frames(true)
        .frame_state(StructuralFrameState::new())
}

trait ResponseRender {
    fn response_layers<'a>(
        &self,
        name: &str,
        data: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<String>;
}

impl<L: Loader> ResponseRender for Environment<L> {
    fn response_layers<'a>(
        &self,
        name: &str,
        data: impl IntoIterator<Item = ValueMap<'a>>,
        request: &RequestContext<'a>,
        fragment: Option<&str>,
    ) -> Result<String> {
        let prepared = self.__adapter_prepare_response(name, data, request, fragment)?;
        Ok(String::from_utf8(
            oxblade::engine::__adapter_finalize_response(prepared).into_response_bytes(),
        )
        .unwrap())
    }
}

fn request(flags: StructuralRender) -> RequestContext<'static> {
    RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_extension(flags)),
        ..Default::default()
    }
}

fn describe(frames: StructuralFrames<'_>) -> String {
    if frames.current_is_null() {
        return "null".into();
    }
    frames
        .root_to_current()
        .iter()
        .map(|frame| {
            let key = match frame.attribute() {
                Some(ObservedAttribute::Text {
                    value,
                    quote: AttributeQuote::Double,
                    ..
                }) => format!("D:{value}"),
                Some(ObservedAttribute::Text {
                    value,
                    quote: AttributeQuote::Single,
                    ..
                }) => format!("S:{value}"),
                Some(ObservedAttribute::Bag(AttributeValue::Text(text))) => format!("B:{text}"),
                None => "-".into(),
                _ => "?".into(),
            };
            format!(
                "{:?}:{:?}:{key}",
                frame.nested_loop_ordinal(),
                frame.iteration_index()
            )
        })
        .collect::<Vec<_>>()
        .join("/")
}

type Cache = HashMap<(Source, FileId, CompileConfig), Arc<Program>>;

#[derive(Clone, Default)]
struct Cached(MemoryLoader, Rc<RefCell<Cache>>);

impl Loader for Cached {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .load(name)
            .map(|source| Source::new("diagnostic", source.text))
    }

    fn compile_with_config(
        &self,
        source: &Source,
        file: FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        let key = (source.clone(), file, config.clone());
        if let Some(program) = self.1.borrow().get(&key) {
            return Ok(program.clone());
        }
        let program = Arc::new(compile()?);
        self.1.borrow_mut().insert(key, program.clone());
        Ok(program)
    }
}

#[test]
fn rejected_quoted_spelling_does_not_hide_nested_wire_key() -> Result<()> {
    let source = r#"<main wire:key="prior" data-wire:key=" wire:key='inner' ">@mount</main>"#;
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", |_, _, context| {
            assert_eq!(
                describe(context.structural_frames().unwrap()),
                "None:None:S:"
            );
            Ok(())
        })?
        .build();
    assert_eq!(
        env.response_layers("page", [], &request(flags()), None)?,
        source.replace("@mount", "")
    );
    Ok(())
}

#[test]
fn recorded_loop_and_key_order_with_cached_sites() -> Result<()> {
    let source = concat!(
        "<main>@foreach(row in rows)<div wire:key=\"row-{{ row }}\">",
        "@mount('row')</div>@endforeach ",
        "wire:key='{{ probe() }}' @mount('single') ",
        "<x-wire-mount wire:key=\"{{ probe() }}\">@mount('slot')</x-wire-mount>",
        "@include('child')",
    );
    let loader = Cached(
        MemoryLoader::new()
            .view("page", source)
            .view("child", "@mount('child')"),
        Default::default(),
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let record = |label: &str, ordinal: u32, name: &str, frames: Option<StructuralFrames<'_>>| {
        format!(
            "{label} {name}#{ordinal} {}",
            frames.map_or_else(|| "off".into(), describe)
        )
    };
    let env = Environment::builder(loader.clone())
        .structural_instrumentation(registration())?
        .helper("probe", Arc::new(|_| Ok(Value::string("P"))))
        .directive_fn("mount", {
            let log = log.clone();
            move |args, _, cx| {
                let label = args.string(0)?;
                if label == "slot" {
                    assert!(cx.mount_site().is_none());
                    assert!(cx.structural_frames().is_none());
                    log.lock().unwrap().push("slot capture".into());
                    return Ok(());
                }
                let mount = cx.mount_site().unwrap();
                log.lock().unwrap().push(record(
                    label,
                    mount.ordinal(),
                    mount.source_identity(),
                    cx.structural_frames(),
                ));
                Ok(())
            }
        })?
        .component_prefix("wire", {
            let log = log.clone();
            move |_, _, cx, _| {
                let mount = cx.mount_site().unwrap();
                log.lock().unwrap().push(record(
                    "prefix",
                    mount.ordinal(),
                    mount.source_identity(),
                    cx.structural_frames(),
                ));
                Ok(PrefixComponentRender::Direct)
            }
        })
        .build();
    let data = || {
        ValueMap::from([(
            "rows".into(),
            Value::List(vec![Value::string("a&b"), Value::string("c")]),
        )])
    };
    let phases = Arc::new(Mutex::new(Vec::new()));
    let frames = flags().observe({
        let phases = phases.clone();
        move |event| {
            let phase = match event {
                StructuralEvent::Loop {
                    phase,
                    source_identity,
                    ..
                } => {
                    assert_eq!(source_identity, "page");
                    format!("{phase:?}")
                }
                StructuralEvent::Attribute {
                    value: ObservedAttribute::Text { value, .. },
                    ..
                } => value.into(),
                _ => panic!("a selected prefix's own key must not reach the observer"),
            };
            phases.lock().unwrap().push(phase);
        }
    });
    let enabled = env.response_layers("page", [data()], &request(frames), None)?;
    assert_eq!(
        *phases.lock().unwrap(),
        [
            "Enter",
            "IterationStart",
            "row-a&amp;b",
            "NormalTail",
            "IterationStart",
            "row-c",
            "NormalTail",
            "Leave(Exhausted)",
            "",
        ]
    );
    assert_eq!(
        *log.lock().unwrap(),
        [
            "row page#0 Some(0):None:-/None:Some(0):D:row-a&amp;b",
            "row page#0 Some(0):None:-/None:Some(1):D:row-c",
            "single page#1 Some(0):None:S:",
            "slot capture",
            "prefix page#3 Some(0):None:S:",
            "child child#0 Some(0):None:S:",
        ]
    );
    log.lock().unwrap().clear();
    let disabled = request(StructuralRender::new().observe(|_| panic!("disabled sink")));
    assert_eq!(
        env.response_layers("page", [data()], &disabled, None)?,
        enabled
    );
    assert_eq!(loader.1.borrow().len(), 2);
    assert_eq!(
        *log.lock().unwrap(),
        [
            "row page#0 off",
            "row page#0 off",
            "single page#1 off",
            "slot capture",
            "prefix page#3 off",
            "child child#0 off",
        ]
    );
    Ok(())
}

#[test]
fn repeated_spelling_and_component_bag_before_slots() -> Result<()> {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                concat!(
                    "<script> wire:key=\"{{ probe() }}\" wire:key=\"{{ probe() }}\"</script>",
                    "<x-shell :wire:key=\"'bag text'\">@in_slot</x-shell>@mount",
                ),
            )
            .view("components.shell", "discarded"),
    )
    .structural_instrumentation(registration())?
    .helper("probe", {
        let calls = Arc::new(AtomicUsize::new(0));
        Arc::new(move |_| Ok(Value::Int(calls.fetch_add(1, Ordering::Relaxed) as i64)))
    })
    .directive_fn("in_slot", |_, _, cx| {
        assert!(cx.structural_frames().is_none());
        Ok(())
    })?
    .directive_fn("mount", |_, _, cx| {
        assert_eq!(
            describe(cx.structural_frames().unwrap()),
            "None:None:B:bag text"
        );
        Ok(())
    })?
    .build();
    let trace = Arc::new(Mutex::new(Vec::new()));
    let instrumented = flags().observe({
        let trace = trace.clone();
        move |event| {
            if let StructuralEvent::Attribute { frames, .. } = event {
                trace.lock().unwrap().push(describe(frames));
            }
        }
    });
    assert_eq!(
        env.response_layers("page", [], &request(instrumented), None)?,
        "<script> wire:key=\"2\" wire:key=\"5\"</script>discarded"
    );
    assert_eq!(
        *trace.lock().unwrap(),
        [
            "None:None:D:0",
            "None:None:D:1",
            "None:None:D:3",
            "None:None:D:4",
            "None:None:B:bag text",
        ]
    );
    Ok(())
}

#[test]
fn native_flow_skips_tails_and_preserves_a_populated_forelse_frame() -> Result<()> {
    let source = concat!(
        "@foreach(n in [1,2]) @continue(n == 1) @break @endforeach ",
        "@forelse(n in []) body @empty empty @endforelse ",
        "@forelse(n in [1]) body @empty empty @endforelse @mount",
    );
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", |_, _, cx| {
            assert_eq!(
                describe(cx.structural_frames().unwrap()),
                "Some(2):None:-/None:Some(0):-"
            );
            Ok(())
        })?
        .build();
    let phases = Arc::new(Mutex::new(Vec::new()));
    let trace = flags().observe({
        let phases = phases.clone();
        move |event| {
            if let StructuralEvent::Loop { phase, .. } = event {
                phases.lock().unwrap().push(phase);
            }
        }
    });
    env.response_layers("page", [], &request(trace), None)?;
    assert_eq!(
        *phases.lock().unwrap(),
        [
            LoopPhase::Enter,
            LoopPhase::IterationStart,
            LoopPhase::IterationStart,
            LoopPhase::Leave(LoopLeave::Break),
            LoopPhase::Enter,
            LoopPhase::Leave(LoopLeave::ForelseTransition),
            LoopPhase::Enter,
            LoopPhase::IterationStart,
            LoopPhase::NormalTail,
        ]
    );
    Ok(())
}

#[test]
fn nested_synchronous_render_shares_live_facts_but_not_sections_or_snapshots() -> Result<()> {
    let child = Environment::builder(MemoryLoader::new().view(
        "child",
        concat!(
            "@yield('letter', 'missing')@section('letter', 'child')",
            " wire:key=\"child\" @yield('letter')",
        ),
    ))
    .structural_instrumentation(registration())?
    .build();
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "@section('letter', 'parent') wire:key=\"parent\" ",
            "@mount @after @yield('letter')",
        ),
    ))
    .structural_instrumentation(registration())?
    .directive_fn("mount", move |_, _, cx| {
        let original = cx.structural_frames().unwrap();
        assert_eq!(
            describe(cx.structural_frames().unwrap()),
            "None:None:D:parent"
        );
        assert_eq!(
            child.response_layers("child", [], cx.request(), None)?,
            "missing wire:key=\"child\" child"
        );
        assert_eq!(describe(original), "None:None:D:parent");
        Ok(())
    })?
    .directive_fn("after", |_, _, cx| {
        assert!(cx.mount_site().is_none());
        assert_eq!(
            describe(cx.structural_frames().unwrap()),
            "None:None:D:child"
        );
        Ok(())
    })?
    .build();
    let context = RequestContext {
        budget: Some(
            RenderBudget::new(Limits::default())
                .with_render_state(RenderState::new())
                .with_extension(flags()),
        ),
        ..Default::default()
    };
    let output = env.response_layers("page", [], &context, None)?;
    assert!(output.ends_with("parent"));
    assert!(!output.contains("child"));
    Ok(())
}

#[test]
fn hook_failure_stops_before_observer_and_missing_handle_is_an_error() -> Result<()> {
    let env = Environment::builder(MemoryLoader::new().view("page", "@while(false) @endwhile"))
        .structural_instrumentation(registration())?
        .build();
    let budget = RenderBudget::new(Limits::default())
        .with_work_limit(1)
        .with_extension(flags().observe(|_| panic!("an unaffordable hook executed")));
    let context = RequestContext {
        budget: Some(budget),
        ..Default::default()
    };
    let error = env.response_layers("page", [], &context, None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    let span = error.span.unwrap();
    assert_eq!((span.start, span.end), (0, 13));
    let no_handle = request(StructuralRender::new().frames(true));
    assert!(
        env.response_layers("page", [], &no_handle, None)
            .unwrap_err()
            .to_string()
            .contains("frame state")
    );
    Ok(())
}

#[test]
fn meter_probes_a_missing_bag_entry_at_the_same_boundary_as_a_hit() -> Result<()> {
    use oxblade::engine::SharedBudget;

    let selector = "wire:very-long-observed-key";
    let env = Environment::builder(
        MemoryLoader::new()
            .view("miss", "<x-shell />")
            .view("hit", "<x-shell wire:very-long-observed-key=\"x\" />")
            .view("components.shell", ""),
    )
    .structural_instrumentation(
        StructuralInstrumentation::new(Registration::new("probe", "1")).smart_keys(
            MountSelection::default()
                .directive("mount")
                .observe_attribute(selector),
        ),
    )?
    .build();
    let budget = |work, flag| {
        RenderBudget::from_shared(&SharedBudget::new(Limits::default()).with_work_limit(work))
            .with_extension(flag)
    };
    let context = |budget| RequestContext {
        budget: Some(budget),
        ..Default::default()
    };
    for name in ["miss", "hit"] {
        let baseline = budget(1000, StructuralRender::new());
        env.response_layers(name, [], &context(baseline.clone()), None)?;
        let base_work = 1000 - baseline.remaining_work();
        // Empty component body. Immediately below the probe cost, both sites
        // fail at the opener and have not delivered an event or spent the probe.
        let threshold = base_work + selector.len();
        let short = budget(
            threshold,
            flags().observe(|_| panic!("lookup succeeded before its debit")),
        );
        let error = env
            .response_layers(name, [], &context(short.clone()), None)
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.span.unwrap().start, 0);
        // A hit pays one assignment unit, one retained value unit, and
        // one byte for "x" after the probe. None may publish early.
        let probe_paid = threshold + 1;
        if name == "hit" {
            for work in probe_paid..probe_paid + 3 {
                let short = budget(
                    work,
                    flags().observe(|_| panic!("assignment delivered before its debit")),
                );
                let error = env
                    .response_layers(name, [], &context(short.clone()), None)
                    .unwrap_err();
                assert_eq!(error.kind, ErrorKind::Limit);
                let span = error.span.unwrap();
                assert_eq!((span.start, span.end), (0, 43));
                assert_eq!(short.remaining_work(), 0);
            }
        }
        let exact = budget(probe_paid + if name == "hit" { 3 } else { 0 }, flags());
        assert_eq!(
            env.response_layers(name, [], &context(exact.clone()), None)?,
            ""
        );
        assert_eq!(exact.remaining_work(), 0);
    }
    Ok(())
}

#[test]
fn observing_a_hook_cannot_mutate_the_same_frames_in_a_reentrant_render() -> Result<()> {
    thread_local! {
        static PENDING: RefCell<Option<RequestContext<'static>>> = const { RefCell::new(None) };
    }
    let child = || {
        Environment::builder(MemoryLoader::new().view("child", " wire:key=\"nested\""))
            .structural_instrumentation(registration())
            .unwrap()
            .build()
    };
    let env = Environment::builder(MemoryLoader::new().view("page", " wire:key=\"parent\""))
        .structural_instrumentation(registration())?
        .build();
    let handle = StructuralFrameState::new();
    let instrumented = StructuralRender::new()
        .frames(true)
        .frame_state(handle.clone())
        .observe(move |event| {
            let StructuralEvent::Attribute { frames, .. } = event else {
                panic!("expected attribute");
            };
            assert_eq!(describe(frames), "None:None:D:parent");
            PENDING.with(|slot| {
                let context = slot.borrow_mut().take().unwrap();
                let error = child()
                    .response_layers("child", [], &context, None)
                    .unwrap_err();
                assert!(error.to_string().contains("during observer delivery"));
            });
        });
    let parent = request(instrumented);
    PENDING.with(|slot| {
        slot.replace(Some(request(
            StructuralRender::new().frames(true).frame_state(handle),
        )));
    });
    env.response_layers("page", [], &parent, None)?;
    PENDING.with(|slot| assert!(slot.borrow().is_none()));
    Ok(())
}

#[test]
fn independently_eligible_closer_pops_to_null() -> Result<()> {
    let source = "<div @foreach(n in [])> @endforeach @mount wire:key=\"restore\" @mount";
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", |_, _, cx| {
            let mount = cx.mount_site().unwrap();
            let frames = cx.structural_frames().unwrap();
            if mount.ordinal() == 0 {
                assert!(frames.current_is_null());
                assert!(frames.root_to_current().is_empty());
            } else {
                assert_eq!(describe(frames), "None:None:D:restore");
            }
            Ok(())
        })?
        .build();
    let trace = flags().observe(|event| {
        if let StructuralEvent::Loop { phase, frames, .. } = event {
            assert_eq!(phase, LoopPhase::Leave(LoopLeave::Exhausted));
            assert!(frames.current_is_null());
        }
    });
    env.response_layers("page", [], &request(trace), None)?;
    Ok(())
}

#[test]
fn a_present_null_bag_fact_replaces_the_key_but_a_miss_does_not() -> Result<()> {
    let source = concat!(
        " wire:key=\"before\" ",
        "<x-shell></x-shell>@mount('missing') ",
        "<x-shell :wire:key=\"None\"></x-shell>@mount('null')",
    );
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", source)
            .view("components.shell", ""),
    )
    .structural_instrumentation(registration())?
    .directive_fn("mount", |args, _, cx| {
        let frames = cx.structural_frames().unwrap();
        let fact = frames.root_to_current().last().unwrap().attribute();
        match args.string(0)? {
            "missing" => assert!(matches!(
                fact,
                Some(ObservedAttribute::Text {
                    value: "before",
                    ..
                })
            )),
            "null" => assert!(matches!(
                fact,
                Some(ObservedAttribute::Bag(AttributeValue::Null))
            )),
            label => panic!("unexpected mount {label}"),
        }
        Ok(())
    })?
    .build();
    env.response_layers("page", [], &request(flags()), None)?;
    Ok(())
}

#[test]
fn blade_comments_do_not_interrupt_a_key_recipe() -> Result<()> {
    let source = "<b wire:key=\"a{{-- not a key byte --}}b\"></b>@mount";
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", |_, _, cx| {
            assert_eq!(describe(cx.structural_frames().unwrap()), "None:None:D:ab");
            Ok(())
        })?
        .build();
    let trace = flags().observe(move |event| {
        if let StructuralEvent::Attribute { span, .. } = event {
            assert_eq!(
                span.slice(source),
                Some("wire:key=\"a{{-- not a key byte --}}b\"")
            );
        }
    });
    assert_eq!(
        env.response_layers("page", [], &request(trace), None)?,
        "<b wire:key=\"ab\"></b>"
    );
    Ok(())
}

#[test]
fn lexical_recipe_preserves_native_echo_newlines() -> Result<()> {
    for (recipe, expected) in [
        ("{{ 'v' }}\n", "v\n\n"),
        ("{{ 'v' }}\r\n", "v\r\n\r\n"),
        ("{!! trusted() !!}\nrest", "v\n\nrest"),
        ("{{{ 'v' }}}\n", "v\n\n"),
        ("@{{ 'v' }}\n", "{{ 'v' }}\n"),
        ("{{ 'v' }} \n", "v \n"),
    ] {
        let source = format!(r#"<b wire:key="{recipe}"></b>"#);
        let env = Environment::builder(MemoryLoader::new().view("page", source.clone()))
            .structural_instrumentation(registration())?
            .helper("trusted", Arc::new(|_| Ok(Value::html("v"))))
            .build();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let flag = flags().observe(move |event| {
            if let StructuralEvent::Attribute {
                value: ObservedAttribute::Text { value, .. },
                ..
            } = event
            {
                log.lock().unwrap().push(value.to_owned());
            }
        });
        let actual = env.response_layers("page", [], &request(flag), None)?;
        assert_eq!(
            actual,
            env.response_layers("page", [], &Default::default(), None)?
        );
        assert_eq!(*seen.lock().unwrap(), [expected], "{source:?}");
    }
    Ok(())
}

#[test]
fn trace_native_control_flow() -> Result<()> {
    use LoopLeave::{Break, Exhausted};
    use LoopPhase::{Enter, IterationStart as Iter, Leave, NormalTail as Tail};
    use oxblade::extend::StructuralLoop::{For, Foreach, Forelse, While};

    for (source, expected, final_frames) in [
        (
            "@foreach(a in [1, 2]) @foreach(b in [1]) @break(2) @endforeach @endforeach",
            &[
                (Foreach, Enter),
                (Foreach, Iter),
                (Foreach, Enter),
                (Foreach, Iter),
                (Foreach, Leave(Break)),
            ][..],
            "Some(0):None:-/Some(0):Some(0):-",
        ),
        (
            "@foreach(a in [1, 2]) @foreach(b in [1]) @continue(2) @endforeach @endforeach",
            &[
                (Foreach, Enter),
                (Foreach, Iter),
                (Foreach, Enter),
                (Foreach, Iter),
                (Foreach, Iter),
                (Foreach, Enter),
                (Foreach, Iter),
                (Foreach, Leave(Exhausted)),
            ][..],
            "Some(0):None:-/Some(0):Some(0):-/Some(0):Some(1):-",
        ),
        (
            "@forelse(a in [1]) @foreach(b in [1]) @break(2) @endforeach @empty X @endforelse",
            &[
                (Forelse, Enter),
                (Forelse, Iter),
                (Foreach, Enter),
                (Foreach, Iter),
            ][..],
            "Some(0):None:-/Some(0):Some(0):-/None:Some(0):-",
        ),
        (
            "@for(i in 0..2) {{ i }} @endfor",
            &[
                (For, Enter),
                (For, Iter),
                (For, Tail),
                (For, Iter),
                (For, Tail),
                (For, Leave(Exhausted)),
            ][..],
            "Some(0):None:-",
        ),
        (
            "@while(true) @break @endwhile",
            &[(While, Enter), (While, Iter), (While, Leave(Break))][..],
            "Some(0):None:-",
        ),
    ] {
        let env =
            Environment::builder(MemoryLoader::new().view("page", format!("{source} @mount")))
                .structural_instrumentation(registration())?
                .directive_fn("mount", move |_, _, cx| {
                    assert_eq!(describe(cx.structural_frames().unwrap()), final_frames);
                    Ok(())
                })?
                .build();
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        env.response_layers(
            "page",
            [],
            &request(flags().observe(move |event| {
                if let StructuralEvent::Loop { kind, phase, .. } = event {
                    log.lock().unwrap().push((kind, phase));
                }
            })),
            None,
        )?;
        assert_eq!(*events.lock().unwrap(), expected, "{source}");
    }
    Ok(())
}

#[test]
fn opening_a_loop_on_a_null_frame_fails_before_delivering_enter() -> Result<()> {
    let prefix = "<div @foreach(n in [])> @endforeach ";
    let env = Environment::builder(
        MemoryLoader::new().view("page", format!("{prefix}@foreach(n in []) @endforeach")),
    )
    .structural_instrumentation(registration())?
    .build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let context = request(flags().observe(move |event| {
        if let StructuralEvent::Loop { phase, .. } = event {
            log.lock().unwrap().push(phase);
        }
    }));
    let error = env.response_layers("page", [], &context, None).unwrap_err();
    assert!(error.to_string().contains("null structural loop frame"));
    assert_eq!(error.span.unwrap().start as usize, prefix.len());
    assert_eq!(
        *seen.lock().unwrap(),
        [LoopPhase::Leave(LoopLeave::Exhausted)]
    );
    Ok(())
}

#[test]
fn hook_exhaustion_boundaries() -> Result<()> {
    let source = "@foreach(a in [1]) <i wire:key=\"k{{ a }}\"></i> @endforeach @mount('m')";
    let calls = Arc::new(AtomicUsize::new(0));
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", {
            let calls = calls.clone();
            move |_, _, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        })?
        .build();
    // Each budget reaches the named debit but cannot pay it. Full spans
    // distinguish the loop node (0..58) from its opener (0..18).
    for (site, work, expected_span, events, remaining) in [
        ("loop node dispatch", 0, (0, 58), 0, 0),
        ("enter", 1, (0, 18), 0, 0),
        ("iteration start", 10, (0, 18), 1, 0),
        ("literal accumulator byte", 11, (22, 41), 2, 0),
        ("echo accumulator byte", 15, (36, 37), 2, 0),
        ("text assignment", 16, (22, 41), 2, 0),
        ("retained key copy", 19, (22, 41), 2, 2),
        ("normal tail", 24, (47, 58), 3, 0),
        ("leave", 25, (47, 58), 4, 0),
        ("mount node dispatch", 26, (59, 70), 5, 0),
        ("callback snapshot", 29, (59, 70), 5, 0),
    ] {
        let seen = Arc::new(AtomicUsize::new(0));
        let log = seen.clone();
        let budget = RenderBudget::new(Limits::default())
            .with_work_limit(work)
            .with_extension(flags().observe(move |_| {
                log.fetch_add(1, Ordering::Relaxed);
            }));
        let context = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let error = env.response_layers("page", [], &context, None).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{site}: {error}");
        let span = error.span.unwrap();
        assert_eq!((span.start, span.end), expected_span, "{site}");
        assert_eq!(budget.remaining_work(), remaining, "{site}");
        assert_eq!(seen.load(Ordering::Relaxed), events, "{site}");
        assert_eq!(calls.load(Ordering::Relaxed), 0, "{site}");
    }
    let budget = RenderBudget::new(Limits::default())
        .with_work_limit(30)
        .with_extension(flags());
    let context = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    env.response_layers("page", [], &context, None)?;
    assert_eq!(budget.remaining_work(), 0);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn literal_marker_and_key_recipes_share_one_text_node() -> Result<()> {
    let source = r#"@if(true)X@endif| wire:key="before" @endif| wire:key="after""#;
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration().markers("<!--open-->", "<!--close-->"))?
        .build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let trace = flags().markers(true).observe(move |event| {
        if let StructuralEvent::Attribute {
            value: ObservedAttribute::Text { value, .. },
            ..
        } = event
        {
            log.lock().unwrap().push(value.to_owned());
        }
    });
    let html = env.response_layers("page", [], &request(trace), None)?;
    assert_eq!(
        html,
        r#"<!--open-->X| wire:key="before" @endif<!--close-->| wire:key="after""#
    );
    assert_eq!(*seen.lock().unwrap(), ["before", "after"]);
    Ok(())
}

fn native_round_two() -> serde_json::Value {
    serde_json::from_str(include_str!("structural/wp66_keys.json")).unwrap()
}

fn native_frame_shape(frames: StructuralFrames<'_>) -> serde_json::Value {
    serde_json::Value::Array(
        frames
            .root_to_current()
            .iter()
            .map(|frame| {
                let key = match frame.attribute() {
                    Some(ObservedAttribute::Text { value, .. }) => Some(value),
                    Some(ObservedAttribute::Bag(AttributeValue::Text(value))) => {
                        Some(value.as_str())
                    }
                    None => None,
                    _ => panic!("unexpected attribute"),
                };
                serde_json::json!({
                    "count": frame.nested_loop_ordinal(),
                    "index": frame.iteration_index(),
                    "key": key,
                })
            })
            .collect(),
    )
}

#[test]
fn relocated_closer_runs_the_whole_native_loop_body() -> Result<()> {
    use LoopPhase::{Enter, IterationStart, Leave, NormalTail};
    let native = native_round_two();
    for (n, case, rows, middle, off) in [
        (0, "loop-zero", "[]", "", "| @endforeach|"),
        (1, "loop-one", "[1]", "", "X| @endforeach|"),
        (2, "loop-two", "[1,2]", "", "XX| @endforeach|"),
        (2, "loop-echo", "[1,2]", "{{ 'Y' }} ", "XX| Y @endforeach|"),
    ] {
        let source = format!("@foreach(i in {rows})X@endforeach| {middle}@endforeach|@mount");
        let later = source.rfind("@endforeach").unwrap() as u32;
        let final_frames = native[case]["frames"][0].clone();
        let env = Environment::builder(MemoryLoader::new().view("page", source.clone()))
            .structural_instrumentation(registration().markers(
                "<!--[if BLOCK]><![endif]-->",
                "<!--[if ENDBLOCK]><![endif]-->",
            ))?
            .directive_fn("mount", move |_, _, cx| {
                if let Some(frames) = cx.structural_frames() {
                    assert_eq!(native_frame_shape(frames), final_frames);
                }
                Ok(())
            })?
            .build();
        assert_eq!(env.render("page", Default::default())?, off, "{case}");
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        let flags = flags().markers(true).observe(move |event| {
            if let StructuralEvent::Loop { phase, span, .. } = event {
                if matches!(phase, NormalTail | Leave(_)) {
                    assert_eq!((span.start, span.end), (later, later + 11));
                }
                log.lock().unwrap().push(phase);
            }
        });
        let html = env.response_layers("page", [], &request(flags), None)?;
        assert_eq!(Some(html.as_str()), native[case]["marked_html"].as_str());
        let mut phases = vec![Enter];
        for _ in 0..n {
            phases.extend([IterationStart, NormalTail]);
        }
        phases.push(Leave(LoopLeave::Exhausted));
        assert_eq!(*events.lock().unwrap(), phases);
    }
    Ok(())
}

#[test]
fn relocated_opener_uses_the_marker_planners_occurrence() -> Result<()> {
    let source = "X@while(true)| @while(true)Y @break @endwhile|@mount";
    let at = source.rfind("@while").unwrap() as u32;
    let native = native_round_two();
    let expected_frames = native["loop-opener"]["frames"][0].clone();
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .structural_instrumentation(registration())?
        .directive_fn("mount", move |_, _, cx| {
            assert_eq!(
                native_frame_shape(cx.structural_frames().unwrap()),
                expected_frames
            );
            Ok(())
        })?
        .build();
    let phases = Arc::new(Mutex::new(Vec::new()));
    let log = phases.clone();
    let flags = flags().observe(move |event| {
        if let StructuralEvent::Loop { phase, span, .. } = event {
            if matches!(phase, LoopPhase::Enter | LoopPhase::IterationStart) {
                assert_eq!((span.start, span.end), (at, at + 12));
            }
            log.lock().unwrap().push(phase);
        }
    });
    let html = env.response_layers("page", [], &request(flags), None)?;
    assert_eq!(Some(html.as_str()), native["loop-opener"]["html"].as_str());
    assert_eq!(
        *phases.lock().unwrap(),
        [
            LoopPhase::Enter,
            LoopPhase::IterationStart,
            LoopPhase::Leave(LoopLeave::Break)
        ]
    );
    Ok(())
}

#[test]
fn native_key_recipe_bytes_leave_ordinary_html_alone() -> Result<()> {
    let native = native_round_two();
    for (case, recipe, stock) in [
        ("verbatim", "@verbatim{{ foo }}@endverbatim", "{{ foo }}"),
        ("true", "{{ true }}", "true"),
        ("false", "{{ false }}", "false"),
        ("null", "{{ None }}", ""),
        ("int", "{{ -42 }}", "-42"),
        ("float", "{{ 1.234567890123456 }}", "1.234567890123456"),
        ("float-exp-large", "{{ 1e14 }}", "100000000000000"),
        ("float-exp-small", "{{ 1e-5 }}", "0.00001"),
        ("float-negative-zero", "{{ -0.0 }}", "-0"),
        ("backslashes", r"a\\b", r"a\\b"),
        ("comment-echo", "{{{--c--}}{ 'v' }}", "v"),
    ] {
        let source = format!(r#"<i wire:key="{recipe}"></i>@mount"#);
        let final_frames = native[case]["frames"][0].clone();
        let env = Environment::builder(MemoryLoader::new().view("page", source.clone()))
            .structural_instrumentation(registration())?
            .directive_fn("mount", move |_, _, cx| {
                if let Some(frames) = cx.structural_frames() {
                    assert_eq!(native_frame_shape(frames), final_frames, "{case}");
                }
                Ok(())
            })?
            .build();
        let assignments = Arc::new(AtomicUsize::new(0));
        let seen = assignments.clone();
        let authored = format!("wire:key=\"{recipe}\"");
        let flags = flags().observe(move |event| {
            if let StructuralEvent::Attribute { span, .. } = event {
                assert_eq!(span.slice(&source), Some(authored.as_str()));
                seen.fetch_add(1, Ordering::Relaxed);
            }
        });
        let html = env.response_layers("page", [], &request(flags), None)?;
        assert_eq!(html, env.render("page", Default::default())?, "{case}");
        assert_eq!(html, format!(r#"<i wire:key="{stock}"></i>"#), "{case}");
        if matches!(
            case,
            "backslashes" | "verbatim" | "null" | "int" | "comment-echo"
        ) {
            assert_eq!(Some(html.as_str()), native[case]["html"].as_str());
        }
        assert_eq!(assignments.load(Ordering::Relaxed), 1, "{case}");
    }
    Ok(())
}

#[test]
fn legacy_components_never_probe_the_caller_bag() -> Result<()> {
    let native = native_round_two();
    for (case, source, published) in [
        (
            "legacy",
            r#"<i wire:key="prior"></i>@component('components.shell', {attributes: {'wire:key': 'legacy'}}) @endcomponent|@mount"#,
            1,
        ),
        (
            "legacy-first",
            r#"<i wire:key="prior"></i>@componentFirst(['components.shell'], {attributes: {'wire:key': 'legacy'}}) @endcomponent|@mount"#,
            1,
        ),
        (
            "legacy-miss",
            "@component('components.shell') @endcomponent|@mount",
            0,
        ),
    ] {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let log = frames.clone();
        let assignments = Arc::new(AtomicUsize::new(0));
        let seen = assignments.clone();
        let loader = MemoryLoader::new()
            .view("page", source)
            .view("components.shell", "@mount");
        let env = Environment::builder(loader.clone())
            .structural_instrumentation(registration())?
            .directive_fn("mount", move |_, _, cx| {
                log.lock()
                    .unwrap()
                    .push(native_frame_shape(cx.structural_frames().unwrap()));
                Ok(())
            })?
            .build();
        let flags = flags().observe(move |event| {
            if matches!(event, StructuralEvent::Attribute { .. }) {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        });
        let budget = RenderBudget::new(Limits::default()).with_extension(flags);
        let req = RequestContext {
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let html = env.response_layers("page", [], &req, None)?;
        assert_eq!(Some(html.as_str()), native[case]["html"].as_str());
        assert_eq!(
            frames.lock().unwrap().as_slice(),
            native[case]["frames"].as_array().unwrap().as_slice()
        );
        assert_eq!(assignments.load(Ordering::Relaxed), published);
        if case == "legacy-miss" {
            let without_selector = Environment::builder(loader)
                .structural_instrumentation(
                    StructuralInstrumentation::new(Registration::new("test.no-selector", "1"))
                        .smart_keys(MountSelection::default().directive("mount")),
                )?
                .directive_fn("mount", |_, _, _| Ok(()))?
                .build();
            let req = request(self::flags());
            without_selector.response_layers("page", [], &req, None)?;
            assert_eq!(
                budget.remaining_work(),
                req.budget.unwrap().remaining_work()
            );
        }
    }
    Ok(())
}

const SNAPSHOT_WORK: usize = 100;
type SnapshotLog = Mutex<Vec<(&'static str, usize, bool)>>;

fn snapshot_entry(
    log: &SnapshotLog,
    label: &'static str,
    request: &RequestContext<'_>,
    frames: Option<StructuralFrames<'_>>,
) {
    if let Some(frames) = frames {
        assert_eq!(frames.root_to_current().len(), 1);
    }
    let remaining = request.budget.as_ref().unwrap().remaining_work();
    log.lock()
        .unwrap()
        .push((label, SNAPSHOT_WORK - remaining, frames.is_some()));
}

static CLASS_SNAPSHOTS: SnapshotLog = Mutex::new(Vec::new());

#[derive(serde::Deserialize, oxblade::Shape)]
struct SnapshotClass {
    #[serde(default)]
    present: bool,
}

#[derive(serde::Serialize)]
struct SnapshotData {}

#[oxblade::component("snapshot")]
impl SnapshotClass {
    fn view(&self, cx: &oxblade::extend::ComponentContext<'_, '_>) -> SnapshotData {
        snapshot_entry(
            &CLASS_SNAPSHOTS,
            "view data",
            cx.request(),
            cx.structural_frames(),
        );
        SnapshotData {}
    }

    fn render(
        &self,
        cx: &oxblade::extend::ComponentContext<'_, '_>,
        _: &mut oxblade::extend::Output,
    ) {
        snapshot_entry(
            &CLASS_SNAPSHOTS,
            "render",
            cx.request(),
            cx.structural_frames(),
        );
    }
}

#[test]
fn separate_snapshot_calls_fail_before_their_callbacks() -> Result<()> {
    let native = native_round_two();
    for (case, source, sites) in [
        (
            "snapshot-class",
            "<x-snapshot/>",
            &["view data", "render"][..],
        ),
        ("snapshot-prefix", "<x-wire-item/>", &["prefix"][..]),
        ("snapshot-eager", "@eager @body |@endeager", &["block"][..]),
        ("snapshot-lazy", "@lazy @body |@endlazy", &["block"][..]),
    ] {
        let calls = Arc::new(SnapshotLog::default());
        let env = Environment::builder(MemoryLoader::new().view("page", source))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("test.snapshots", "1"))
                    .smart_keys(MountSelection::default().prefix("wire")),
            )?
            .component(SnapshotClass::OXBLADE_COMPONENT)
            .component_prefix("wire", {
                let calls = calls.clone();
                move |_, _, cx, _| {
                    snapshot_entry(&calls, "prefix", cx.request(), cx.structural_frames());
                    Ok(PrefixComponentRender::Direct)
                }
            })
            .directive_fn("body", {
                let calls = calls.clone();
                move |_, _, cx| {
                    snapshot_entry(&calls, "body", cx.request(), cx.structural_frames());
                    Ok(())
                }
            })?
            .block_directive_fn("eager", "endeager", {
                let calls = calls.clone();
                move |_, _, _, cx| {
                    snapshot_entry(&calls, "block", cx.request(), cx.structural_frames());
                    Ok(())
                }
            })?
            .block_directive_fn_lazy("lazy", "endlazy", {
                let calls = calls.clone();
                move |_, body, _, cx| {
                    snapshot_entry(&calls, "block", cx.request(), cx.structural_frames());
                    body.render()?;
                    Ok(())
                }
            })?
            .build();
        let log = if case == "snapshot-class" {
            &CLASS_SNAPSHOTS
        } else {
            &calls
        };
        let measure = |work, framed| {
            let budget = RenderBudget::new(Limits::default())
                .with_work_limit(work)
                .with_extension(flags().frames(framed));
            let req = RequestContext {
                budget: Some(budget.clone()),
                ..Default::default()
            };
            let rendered = env.response_layers("page", [], &req, None);
            let trace = std::mem::take(&mut *log.lock().unwrap());
            (rendered, trace, budget.remaining_work())
        };
        let (rendered, trace, _) = measure(SNAPSHOT_WORK, true);
        rendered?;
        let labels = trace.iter().map(|(label, _, _)| *label).collect::<Vec<_>>();
        let mut native_labels = native[case]["callbacks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect::<Vec<_>>();
        if case == "snapshot-class" {
            // Oxblade's view-data callback precedes its render callback.
            // Laravel's class component resolves the view before collecting data.
            native_labels.reverse();
        }
        assert_eq!(labels, native_labels, "{case}");
        let (stock, baseline, _) = measure(SNAPSHOT_WORK, false);
        stock?;
        assert_eq!(trace.len(), baseline.len(), "{case}");
        let mut snapshots = 0;
        for ((label, work, frames), (stock_label, stock_work, stock_frames)) in
            trace.iter().zip(&baseline)
        {
            assert_eq!(label, stock_label, "{case}");
            assert_eq!(*frames, *label != "body", "{case}/{label}");
            assert!(!*stock_frames, "{case}/{label}");
            snapshots += usize::from(*frames);
            assert_eq!(*work, *stock_work + snapshots, "{case}/{label}");
        }
        for site in sites {
            let index = labels.iter().position(|label| label == site).unwrap();
            let step = trace[index].1;
            let (rendered, prior, remaining) = measure(step - 1, true);
            let error = rendered.unwrap_err();
            assert_eq!(error.kind, ErrorKind::Limit, "{case}/{site}: {error}");
            let span = error.span.unwrap();
            assert_eq!(
                (span.start, span.end),
                (0, source.len() as u32),
                "{case}/{site}"
            );
            assert_eq!(remaining, 0, "{case}/{site}");
            assert_eq!(
                prior.iter().map(|(label, _, _)| *label).collect::<Vec<_>>(),
                labels[..index],
                "{case}/{site}"
            );
        }
    }
    Ok(())
}

#[test]
fn response_keys_do_not_change_value_renders_or_captured_loop_boundaries() -> Result<()> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "@section('row')@foreach(i in [1,2])X@endforeach| @endforeach|",
            " wire:key=\"captured\" @mount('captured')@endsection",
            "@yield('row')| wire:key=\"response\" @mount('outer')",
        ),
    ))
    .structural_instrumentation(registration())?
    .directive_fn("mount", {
        let calls = calls.clone();
        move |args, _, cx| {
            calls.lock().unwrap().push((
                args.string(0)?.to_owned(),
                cx.mount_site().map(|mount| mount.ordinal()),
                cx.structural_frames().map(describe),
            ));
            Ok(())
        }
    })?
    .build();

    let value = env.render_layers(
        "page",
        [],
        &request(StructuralRender::new().frames(true)),
        None,
    )?;
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ("captured".into(), None, None),
            ("outer".into(), None, None)
        ],
    );

    calls.lock().unwrap().clear();
    let response = env.response_layers("page", [], &request(flags()), None)?;
    assert_eq!(response, value);
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ("captured".into(), None, None),
            ("outer".into(), Some(1), Some("None:None:D:response".into())),
        ],
    );
    Ok(())
}

#[test]
fn response_keys_reuse_the_same_transformed_echo_as_the_stock_program() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        r#"@foreach(i in [1]) <b wire:key="{{ rewritten }}">X</b>X@endforeach| @endforeach|@mount"#,
    ))
    .echo_source(Registration::new("test.echo", "1"), {
        let calls = calls.clone();
        move |text| {
            assert_eq!(text.trim(), "rewritten");
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(Some("'key'".into()))
        }
    })
    .structural_instrumentation(registration())?
    .directive_fn("mount", |_, _, _| Ok(()))?
    .build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let response = env.response_layers(
        "page",
        [],
        &request(flags().observe({
            let seen = seen.clone();
            move |event| {
                if let StructuralEvent::Attribute {
                    value: ObservedAttribute::Text { value, .. },
                    ..
                } = event
                {
                    seen.lock().unwrap().push(value.to_owned());
                }
            }
        })),
        None,
    )?;
    assert!(response.contains("<b wire:key=\"key\">X</b>X@endforeach"));
    assert_eq!(*seen.lock().unwrap(), ["key"]);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn relocated_loop_directives_consume_at_most_one_newline_and_keep_clean_spans() -> Result<()> {
    let cases = [
        (
            "@foreach(i in [1])X@endforeach| @endforeach\n\nZ",
            "X@endforeach| \nZ",
            "@endforeach",
        ),
        (
            "@foreach(i in [1])X@endforeach| @endforeach\r\n\r\nZ",
            "X@endforeach| \r\nZ",
            "@endforeach",
        ),
        (
            "X@while(true)| @while(true)\n\nY @break @endwhile",
            "X@while(true)| \nY ",
            "@while(true)",
        ),
        (
            "<div>@forelse(i in [])X@empty| @empty\n\nZ @endforelse</div>",
            "<div>\nZ </div>",
            "@empty",
        ),
    ];
    for (template, expected, expected_slice) in cases {
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .structural_instrumentation(registration())?
            .build();
        let spans = Arc::new(Mutex::new(Vec::new()));
        let out = env.response_layers(
            "page",
            [],
            &request(flags().observe({
                let spans = spans.clone();
                move |event| {
                    if let StructuralEvent::Loop { span, .. } = event {
                        spans.lock().unwrap().push(span);
                    }
                }
            })),
            None,
        )?;
        assert_eq!(out, expected, "output mismatch for {template:?}");
        let observed = spans.lock().unwrap();
        assert!(
            !observed.is_empty(),
            "expected loop events for {template:?}"
        );
        for span in observed.iter() {
            let text = &template[span.start as usize..span.end as usize];
            assert!(
                !text.ends_with('\n') && !text.ends_with('\r'),
                "loop event span included trailing newline: {text:?} for {template:?}"
            );
        }
        assert!(
            observed
                .iter()
                .any(|span| &template[span.start as usize..span.end as usize] == expected_slice),
            "expected relocated span {expected_slice:?} in {observed:?}"
        );
    }
    Ok(())
}

#[test]
fn relocated_loop_opener_with_comment_bearing_prior_does_not_overshoot_destination() -> Result<()> {
    let long_a = "a".repeat(120);
    let long_b = "b".repeat(120);
    let false_cases = [
        format!(
            "X@while('{{{{--{long_a}--}}}}' == 'x') X@while('' == 'x') <script>@while('{{{{--{long_b}--}}}}' == 'x')</script> @while('' == 'x')Y @break @endwhile @endwhile"
        ),
        "X@while('{{--a--}}' == 'x') X@while('' == 'x') <script>@while('{{--b--}}' == 'x')</script> @while('' == 'x')Y @break @endwhile @endwhile".to_owned(),
    ];
    for template in false_cases {
        let env = Environment::builder(MemoryLoader::new().view("page", template.as_str()))
            .structural_instrumentation(registration())?
            .build();
        let on = env.response_layers("page", [], &request(flags()), None)?;
        assert!(
            on.contains("X@while("),
            "frames-on failed for {template:?}: {on:?}"
        );
    }
    let true_case = format!(
        "X@while('{{{{--{long_a}--}}}}' == '') X@while('' == '') <script>@while('{{{{--{long_b}--}}}}' == '')</script> @while('' == '')Y @break(2) @endwhile @endwhile"
    );
    let env = Environment::builder(MemoryLoader::new().view("page", true_case.as_str()))
        .structural_instrumentation(registration())?
        .build();
    let on = env.response_layers("page", [], &request(flags()), None)?;
    assert!(on.ends_with("Y "), "unexpected true-case output: {on:?}");
    Ok(())
}

#[test]
fn smart_keys_trim_unicode_echo_whitespace_and_relocated_loops_skip_comment_parens() -> Result<()> {
    let mut data = ValueMap::new();
    data.insert("id".into(), Value::string("k1"));
    data.insert(
        "items".into(),
        Value::List(vec![Value::Int(1), Value::Int(2)]),
    );

    // U+200B and U+FEFF inside wire:key echoes must parse just like parse_echo_expression.
    let key_template = "<div><span wire:key=\"{{\u{200b}id\u{200b}}}\">a</span><span wire:key=\"{{\u{feff}id\u{feff}}}\">b</span></div>";
    let env = Environment::builder(MemoryLoader::new().view("page", key_template))
        .structural_instrumentation(registration())?
        .build();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let out = env.response_layers(
        "page",
        [data.clone()],
        &request(flags().observe({
            let observed = observed.clone();
            move |event| {
                if let StructuralEvent::Attribute {
                    value: ObservedAttribute::Text { value, .. },
                    ..
                } = event
                {
                    observed.lock().unwrap().push(value.to_owned());
                }
            }
        })),
        None,
    )?;
    assert_eq!(
        out,
        "<div><span wire:key=\"k1\">a</span><span wire:key=\"k1\">b</span></div>"
    );
    assert_eq!(*observed.lock().unwrap(), ["k1", "k1"]);

    // Relocated loop opener with a comment containing `(` inside the directive name must not
    // mis-slice the argument span in compile/structural.rs.
    let relocated =
        "X@fore{{-- ( --}}ach(i in items) @fore{{-- ( --}}ach(i in items){{ i }}@endforeach";
    let env = Environment::builder(MemoryLoader::new().view("page", relocated))
        .structural_instrumentation(registration())?
        .build();
    let on = env.response_layers("page", [data], &request(flags()), None)?;
    assert_eq!(on, "X @foreach(i in items)1 @foreach(i in items)2");
    Ok(())
}
