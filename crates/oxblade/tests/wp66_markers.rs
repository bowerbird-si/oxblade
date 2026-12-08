#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext, SharedBudget},
    error::{ErrorKind, Result},
    extend::{StructuralInstrumentation, StructuralRender},
    loader::{Loader, MemoryLoader},
    region::Registration,
    value::{Value, ValueMap},
};

#[path = "structural/fixtures.rs"]
mod fixtures;

const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";

fn registration() -> StructuralInstrumentation {
    StructuralInstrumentation::new(Registration::new("test.markers", "1")).markers(OPEN, CLOSE)
}

fn request(budget: RenderBudget) -> RequestContext<'static> {
    RequestContext {
        budget: Some(budget.with_extension(StructuralRender::new().markers(true))),
        ..RequestContext::default()
    }
}

fn response_text(response: oxblade::engine::PreparedResponse) -> String {
    String::from_utf8(oxblade::engine::__adapter_finalize_response(response).into_response_bytes())
        .unwrap_or_else(|error| panic!("Blade response is UTF-8: {error}"))
}

fn render<'a>(
    environment: &Environment<impl Loader>,
    context: &RequestContext<'a>,
    data: ValueMap<'a>,
) -> Result<String> {
    environment
        .__adapter_prepare_response("page", [data], context, None)
        .map(response_text)
}

#[test]
fn resolved_anonymous_view_controls_component_prefix_without_stale_cache() -> Result<()> {
    use oxblade::loader::Source;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct SwitchingPackage {
        package: Arc<AtomicBool>,
        views: MemoryLoader,
    }

    impl Loader for SwitchingPackage {
        fn load(&self, name: &str) -> Result<Source> {
            if name == "ui::components.alert" && !self.package.load(Ordering::Relaxed) {
                return self.views.load("missing");
            }
            self.views.load(name)
        }

        fn marker_view_exists(&self, name: &str) -> bool {
            (name != "ui::components.alert" || self.package.load(Ordering::Relaxed))
                && self.views.marker_view_exists(name)
        }
    }

    let package = Arc::new(AtomicBool::new(false));
    let env = Environment::builder(SwitchingPackage {
        package: Arc::clone(&package),
        views: MemoryLoader::new()
            .view("page", "<x-ui::alert />")
            .view("widgets@if.alert.index", "OK")
            .view("ui::components.alert", "OK"),
    })
    .anonymous_component_namespace("widgets@if", "ui")
    .structural_instrumentation(registration())?
    .build();

    let enabled = request(RenderBudget::new(Limits::default()));
    let stock = RequestContext::default();
    assert_eq!(render(&env, &stock, ValueMap::new())?, "OK");
    assert_eq!(
        render(&env, &enabled, ValueMap::new())?,
        format!("{OPEN}OK")
    );

    // A package view takes precedence over a registered anonymous namespace.
    // The caller source is unchanged, so a source-only cache would be stale.
    package.store(true, Ordering::Relaxed);
    assert_eq!(render(&env, &enabled, ValueMap::new())?, "OK");
    assert_eq!(render(&env, &stock, ValueMap::new())?, "OK");
    Ok(())
}

#[test]
fn native_marker_bytes_and_lexical_placement() -> Result<()> {
    let mut differences = Vec::new();
    for &(name, source, expected) in fixtures::FIXTURES {
        let environment = Environment::builder(
            MemoryLoader::new()
                .view("page", source)
                .view("child", "<textarea>"),
        )
        .structural_instrumentation(registration())?
        .build();
        let data = ValueMap::from([
            ("rows".into(), Value::List(vec![Value::Int(1)])),
            ("a".into(), Value::Int(1)),
            ("b".into(), Value::Int(2)),
            ("html".into(), Value::html("<textarea>")),
            ("closer".into(), Value::html("</li>")),
        ]);
        let actual = render(
            &environment,
            &request(RenderBudget::new(Limits::default())),
            data,
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        let actual = actual.replace(OPEN, "«").replace(CLOSE, "»");
        if actual != expected {
            differences.push(format!("{name}: actual={actual:?} expected={expected:?}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    Ok(())
}

#[test]
fn deviation_relocated_opener_does_not_execute_a_skipped_branch() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::clone(&calls);
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", "X@if(false){{ probe() }}|@if(false)Z @endif")
            .view("literal", "X@if(false){{ 'Y' }}|@if(false)Z @endif"),
    )
    .helper(
        "probe",
        Arc::new(move |_| {
            probe_calls.fetch_add(1, Ordering::Relaxed);
            Ok(Value::string("outside"))
        }),
    )
    .structural_instrumentation(registration())?
    .build();

    // Recorded in a mounted Livewire 4.4.11 component: markers off gives X
    // and 0 calls. Markers on gives X@if(false)outside|«» and 1 call.
    let enabled = request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render(&env, &enabled, ValueMap::new())?,
        format!("X{CLOSE}")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert_eq!(
        response_text(env.__adapter_prepare_response(
            "literal",
            [ValueMap::new()],
            &enabled,
            None
        )?),
        format!("X{CLOSE}")
    );
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "X"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn deviation_relocated_opener_keeps_taken_branch_callback_order() -> Result<()> {
    use std::sync::{Arc, Mutex};

    let order = Arc::new(Mutex::new(String::new()));
    let test_order = Arc::clone(&order);
    let probe_order = Arc::clone(&order);
    let env = Environment::builder(
        MemoryLoader::new().view("page", "X@if(test()){{ probe() }}|@if(test())Z @endif"),
    )
    .helper(
        "test",
        Arc::new(move |_| {
            test_order.lock().unwrap().push('T');
            Ok(Value::Bool(true))
        }),
    )
    .helper(
        "probe",
        Arc::new(move |_| {
            let mut observed = probe_order.lock().unwrap();
            observed.push('P');
            Ok(Value::string(observed.clone()))
        }),
    )
    .structural_instrumentation(registration())?
    .build();
    // Livewire 4.4.11 emits X@if($test())P|«Z » and calls the test after the probe.
    let enabled = request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render(&env, &enabled, ValueMap::new())?,
        format!("XTP|@if(test()){OPEN}Z {CLOSE}")
    );
    assert_eq!(&*order.lock().unwrap(), "TP");
    order.lock().unwrap().clear();
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "XTP|@if(test())Z "
    );
    assert_eq!(&*order.lock().unwrap(), "TP");
    Ok(())
}

#[test]
fn deviation_relocated_closer_does_not_execute_a_skipped_branch() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::clone(&calls);
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "<main>@if(false)X@endif|{{ probe() }} @endif Z</main>",
    ))
    .helper(
        "probe",
        Arc::new(move |_| {
            probe_calls.fetch_add(1, Ordering::Relaxed);
            Ok(Value::string("outside"))
        }),
    )
    .structural_instrumentation(registration())?
    .build();

    // Livewire 4.4.11 emits «|outside @endif» Z and calls the probe once.
    assert_eq!(
        render(
            &env,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new()
        )?,
        format!("<main>{OPEN}{CLOSE} Z</main>")
    );
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "<main> Z</main>"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn deviation_escaped_closer_keeps_the_markers_off_compile_error() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::clone(&calls);
    let env = Environment::builder(
        MemoryLoader::new().view("page", "@if(true){{ probe() }}@endif@@endif {{--c--}} (x)"),
    )
    .helper(
        "probe",
        Arc::new(move |_| {
            probe_calls.fetch_add(1, Ordering::Relaxed);
            Ok(Value::string("outside"))
        }),
    )
    .structural_instrumentation(registration())?
    .build();

    // Native 4.4.11 rejects the same PHP template with markers off. Markers
    // on gives «outside»@endif(x)» and calls the probe once.
    let off = render(&env, &RequestContext::default(), ValueMap::new()).unwrap_err();
    let on = render(
        &env,
        &request(RenderBudget::new(Limits::default())),
        ValueMap::new(),
    )
    .unwrap_err();
    assert_eq!(off.kind, ErrorKind::Parse);
    assert_eq!(off.to_string(), on.to_string());
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    // Stripping Blade comments before directive scanning restores Laravel's
    // markers-off compile errors for comment-adjacent directives as well.
    for source in [
        "@if(true)@endif{{-- c --}}@if(true)@endif",
        "@if(true)@endif{{--c--}}@@endif",
        "@if(true)@endif{{--c--}}@@endif (foo)",
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", source))
            .structural_instrumentation(registration())?
            .build();
        let off = render(&env, &RequestContext::default(), ValueMap::new()).unwrap_err();
        let on = render(
            &env,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new(),
        )
        .unwrap_err();
        assert_eq!(off.kind, ErrorKind::Parse, "{source}");
        assert_eq!(off.to_string(), on.to_string(), "{source}");
    }
    Ok(())
}

#[test]
fn registered_conditions_follow_native_opener_and_closer_rules() -> Result<()> {
    for (source, expected) in [
        ("@disk(true)X @enddisk", format!("{OPEN}X {CLOSE}")),
        (
            "@disk(true)X@enddisk| @enddisk",
            format!("{OPEN}X| @enddisk{CLOSE}"),
        ),
        (
            "@disk(false)X@enddisk| @enddisk{{--c--}}\nZ",
            format!("{OPEN}| @enddisk{CLOSE}Z"),
        ),
        ("@unlessdisk(false)X @enddisk", format!("X {CLOSE}")),
        (
            "@disk(false)Y @else X @enddisk",
            format!("{OPEN} X {CLOSE}"),
        ),
        (
            "@disk(false)Y @elsedisk(true)X @enddisk",
            format!("{OPEN}X {CLOSE}"),
        ),
        ("@legacy()X @endlegacy", format!("{OPEN}X {CLOSE}")),
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", source))
            .structural_instrumentation(registration())?
            .condition("disk", |value: bool| value)?
            .helper("legacy", std::sync::Arc::new(|_| Ok(Value::Bool(true))))
            .condition_helper("legacy")?
            .build();
        assert_eq!(
            render(
                &env,
                &request(RenderBudget::new(Limits::default())),
                ValueMap::new()
            )?,
            expected,
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn selected_region_captures_clean_content() -> Result<()> {
    use oxblade::region::RegionState;
    use std::sync::{Arc, Mutex};

    let selection = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&selection);
    let env = Environment::builder(
        MemoryLoader::new().view("page", "<main>@part()@if(true)X @endif @endpart</main>"),
    )
    .region_view("page")
    .structural_instrumentation(registration())?
    .region_fn(
        "part",
        "endpart",
        Registration::new("test.part", "1"),
        move |region| {
            if let Some(selected) = region.selection() {
                *saved.lock().unwrap() = Some(selected.clone());
            }
            let body = region.render_body_plain(ValueMap::new())?;
            region.out().write_body(body)
        },
    )?
    .build();
    let request = request(RenderBudget::new(Limits::default()));
    assert_eq!(render(&env, &request, ValueMap::new())?, "<main>X  </main>");
    let selected = selection.lock().unwrap().take().unwrap();
    assert_eq!(
        env.render_region(&selected, &RegionState::default(), &request)?,
        "X  "
    );
    Ok(())
}

#[test]
fn registration_requires_exactly_one_comment_for_each_marker() {
    let builder = || Environment::builder(MemoryLoader::new());
    let identity = Registration::new("test.markers", "1");
    for invalid in [
        "",
        "<!--",
        "-->",
        "<b>",
        "<!--a--b-->",
        "<!--a--!>",
        "<!--a-->b-->",
        "<!--a--><!--b-->",
        " <!--a-->",
        "<!--a-->\n",
        "<!-->a-->",
        "<!--->a-->",
        "<!--a<!--->",
    ] {
        for (open, close) in [(invalid, CLOSE), (OPEN, invalid)] {
            assert!(
                builder()
                    .structural_instrumentation(
                        StructuralInstrumentation::new(identity).markers(open, close),
                    )
                    .is_err(),
                "{invalid:?}"
            );
        }
    }
    for valid in ["<!---->", "<!--é-->", OPEN, CLOSE, "<!--<b>-->"] {
        assert!(
            builder()
                .structural_instrumentation(
                    StructuralInstrumentation::new(identity).markers(valid, valid),
                )
                .is_ok(),
            "{valid:?}"
        );
    }
    for identity in [Registration::new("", "1"), Registration::new("id", "")] {
        assert!(
            builder()
                .structural_instrumentation(
                    StructuralInstrumentation::new(identity).markers(OPEN, CLOSE),
                )
                .is_err()
        );
    }
    assert!(
        builder()
            .structural_instrumentation(StructuralInstrumentation::new(identity))
            .is_err()
    );
    assert!(
        builder()
            .structural_instrumentation(registration())
            .unwrap()
            .structural_instrumentation(registration())
            .is_err()
    );
}

#[test]
fn plain_text_and_disabled_flags_do_not_emit_markers() -> Result<()> {
    let views = MemoryLoader::new().view("page", "@if(true){{ \"X\" }}@endif");
    let registered =
        Environment::builder(views.clone()).structural_instrumentation(registration())?;
    let plain = Environment::builder(views)
        .with_registrations_from(&registered)
        .plain_text(true)
        .build();
    assert_eq!(
        render(
            &plain,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new()
        )?,
        "X"
    );
    assert_eq!(
        render(
            &registered.build(),
            &RequestContext::default(),
            ValueMap::new()
        )?,
        "X"
    );
    Ok(())
}

#[test]
fn forwarded_slots_replay_sites_while_plain_region_bodies_stay_unmarked() -> Result<()> {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", "<x-frame><x-slot:extra>@if(true)A @endif</x-slot:extra>@if(true)X @endif</x-frame>")
            .view("components.frame", "<x-print :$extra>{{ slot }}</x-print>")
            .view("components.print", "<div>{{ extra }}|{{ slot }}|{{ slot }}</div>"),
    )
    .structural_instrumentation(registration())?.build();
    let off = render(&env, &RequestContext::default(), ValueMap::new())?;
    assert_eq!(off, "<div>A|X|X</div>");
    let context = request(RenderBudget::new(Limits::default()));
    let output = render(&env, &context, ValueMap::new())?;
    // `</x-slot:extra>` compiles to `@endslot`, so `@endslot@if` skips the opener
    // marker while keeping the closer, matching Livewire 4.4.11; `extra` and both
    // repeated `{{ slot }}` echoes replay their captured sites with trailing spaces preserved.
    assert_eq!(
        output,
        format!("<div>{OPEN}A {CLOSE}|X {CLOSE}|X {CLOSE}</div>")
    );

    let env = Environment::builder(
        MemoryLoader::new().view("page", "@part()@if(true)X @finish()Y @endif Z @endpart"),
    )
    .structural_instrumentation(registration())?
    .region_fn(
        "part",
        "endpart",
        Registration::new("test.part", "1").allow_early_completion(),
        |region| {
            let body = region.render_body_plain(ValueMap::new())?;
            region.out().write_body(body)
        },
    )?
    .directive_fn("finish", |_, _, context| context.complete_region())?
    .build();
    assert_eq!(
        render(
            &env,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new()
        )?,
        "X ",
    );
    Ok(())
}

#[test]
fn writer_and_work_failures_point_at_the_individual_hook() -> Result<()> {
    for (source, spelling, output, total_markers) in [
        ("@if(false)@endif", "@if", OPEN.len() - 1, 2),
        (
            "@if(false)@endif",
            "@endif",
            OPEN.len() + CLOSE.len() - 1,
            2,
        ),
        (
            "@foreach(n in [1])@break @endforeach",
            "@break",
            OPEN.len() + CLOSE.len() - 1,
            3,
        ),
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", source))
            .options(Options::default())
            .structural_instrumentation(registration())?
            .build();
        let expected = source.find(spelling).unwrap() as u32;
        let err = render(
            &env,
            &request(RenderBudget::new(Limits {
                output,
                ..Limits::default()
            })),
            ValueMap::new(),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit);
        assert!(err.message.contains("output"), "{err}");
        assert_eq!(err.span.unwrap().start, expected);
        assert_eq!(err.chain[0].name, "page");

        // Bracket the failed debit without relying on unrelated expression/loop costs.
        let mut found = false;
        let mut minimum = None;
        for allowance in 0..256 {
            let shared = SharedBudget::new(Limits::default()).with_work_limit(allowance);
            let budget = RenderBudget::from_shared(&shared);
            match render(&env, &request(budget), ValueMap::new()) {
                Ok(_) => {
                    minimum = Some(allowance);
                    break;
                }
                Err(error)
                    if error.message.contains("work")
                        && error.span.is_some_and(|span| span.start == expected) =>
                {
                    found = true;
                }
                Err(_) => {}
            }
        }
        assert!(found, "no work failure at {spelling}");
        let mut baseline_minimum = None;
        for allowance in 0..256 {
            let budget = RenderBudget::new(Limits::default()).with_work_limit(allowance);
            let settings = RequestContext {
                budget: Some(budget),
                ..RequestContext::default()
            };
            if render(&env, &settings, ValueMap::new()).is_ok() {
                baseline_minimum = Some(allowance);
                break;
            }
        }
        assert_eq!(
            minimum.unwrap() - baseline_minimum.unwrap(),
            OPEN.len() + 1 + (total_markers - 1) * (CLOSE.len() + 1)
        );
    }
    Ok(())
}

#[test]
fn an_expansion_can_lower_distinct_occurrences_with_the_same_diagnostic_origin() -> Result<()> {
    let env = Environment::builder(MemoryLoader::new().view("page", "@twice()"))
        .structural_instrumentation(registration())?
        .directive("one", "@if(true){{ 'X' }}@endif")?
        .directive("twice", "@one()@one()")?
        .build();
    assert_eq!(
        render(
            &env,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new()
        )?,
        format!("{OPEN}X{CLOSE}{OPEN}X{CLOSE}"),
    );
    Ok(())
}

#[test]
fn marker_configuration_partitions_compilation_but_flags_reuse_it() -> Result<()> {
    use oxblade::{
        compile::Program,
        loader::{CompileConfig, Source},
        span::FileId,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

    type Cache = HashMap<(Source, FileId, CompileConfig), Arc<Program>>;

    #[derive(Clone, Default)]
    struct Cached(Rc<RefCell<Cache>>);

    impl Loader for Cached {
        fn load(&self, name: &str) -> Result<Source> {
            Ok(Source::new(name, "@if(true){{ 'X' }}@endif"))
        }

        fn compile_with_config(
            &self,
            source: &Source,
            file: FileId,
            config: &CompileConfig,
            compile: &mut dyn FnMut() -> Result<Program>,
        ) -> Result<Arc<Program>> {
            let key = (source.clone(), file, config.clone());
            if let Some(program) = self.0.borrow().get(&key) {
                return Ok(program.clone());
            }
            let program = Arc::new(compile()?);
            self.0.borrow_mut().insert(key, program.clone());
            Ok(program)
        }
    }

    let loader = Cached::default();
    let budget = || request(RenderBudget::new(Limits::default()));
    let stock = Environment::builder(loader.clone()).build();
    assert_eq!(render(&stock, &budget(), ValueMap::new())?, "X");
    let marked = Environment::builder(loader.clone())
        .structural_instrumentation(registration())?
        .build();
    assert_eq!(
        render(&marked, &budget(), ValueMap::new())?,
        format!("{OPEN}X{CLOSE}")
    );
    let disabled = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_extension(StructuralRender::new())),
        ..RequestContext::default()
    };
    assert_eq!(render(&marked, &disabled, ValueMap::new())?, "X");
    assert_eq!(loader.0.borrow().len(), 2);

    let other = Environment::builder(loader.clone())
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("test.markers", "1"))
                .markers("<!--a-->", "<!--b-->"),
        )?
        .build();
    assert_eq!(
        render(&other, &budget(), ValueMap::new())?,
        "<!--a-->X<!--b-->"
    );
    assert_eq!(loader.0.borrow().len(), 3);
    Ok(())
}

#[test]
fn captures_keep_stock_checks_strings_and_yield_defaults() -> Result<()> {
    use std::sync::Arc;

    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "<main>@section('s')@if(false)X @endif @endsection \
                 @hasSection('s')WRONG @else EMPTY @endif|\
                 @yield('missing', 'fallback')|@yield('s', 'fallback')|\
                 <x-frame>@if(false)X @endif</x-frame>|\
                 <x-frame>@if(true) X @endif</x-frame>|\
                 @push('p')@if(true)P @endif @endpush @stack('p')|\
                 @fragment('f')@if(true)F @endif @endfragment|\
                 @if(true)TAIL @endif</main>",
            )
            .view(
                "components.frame",
                "[{{ slot.is_empty() }}|{{ slot.is_not_empty() }}|\
                 {{ slot.has_actual_content() }}|{{ strlen(slot) }}|{{ trim(slot) }}]",
            ),
    )
    .helper(
        "strlen",
        Arc::new(|args| Ok(Value::Int(args[0].display()?.len() as i64))),
    )
    .helper(
        "trim",
        Arc::new(|args| Ok(Value::string(args[0].display()?.trim().to_owned()))),
    )
    .structural_instrumentation(registration())?
    .build();

    let off = render(&env, &RequestContext::default(), ValueMap::new())?;
    let request = request(RenderBudget::new(Limits::default()));
    let on = render(&env, &request, ValueMap::new())?;
    assert!(on.contains("[true|false|false|0|]"), "{on}");
    assert!(on.contains("[false|true|true|1|X]"), "{on}");
    assert!(
        on.contains("EMPTY ") && on.contains(&format!("|fallback|{OPEN}{CLOSE} ")),
        "{on}"
    );
    assert!(on.contains(&format!("{OPEN}P {CLOSE} ")), "{on}");
    assert!(on.contains(&format!("{OPEN}F {CLOSE} ")), "{on}");
    assert!(on.contains(&format!("{OPEN}TAIL {CLOSE}")), "{on}");
    assert_eq!(on.matches(OPEN).count(), 4);
    assert_eq!(on.matches(CLOSE).count(), 5);
    assert_eq!(on.replace(OPEN, "").replace(CLOSE, ""), off);
    assert_eq!(
        env.render_layers("page", [ValueMap::new()], &request, Some("f"))?,
        env.render_layers(
            "page",
            [ValueMap::new()],
            &RequestContext::default(),
            Some("f"),
        )?
    );
    Ok(())
}

#[test]
fn round_five_native_and_excluded_regressions() -> Result<()> {
    for (source, stock, marked) in [
        (
            "<main>@if(false)X@endif|@verbatim Y @endverbatim @endif Z</main>",
            "<main> Z</main>",
            "<main>«» Z</main>",
        ),
        // Native: X@if(false)|«». Blade compiles different opener occurrences.
        (
            "X@if(false)|@if(false)Y@if(false)|@if(false)A @endif @endif",
            "X",
            "X»",
        ),
        (
            "X@if(false){{ 'Y' }}|@if(false)Z @endif@@Z (x)",
            "X@@Z (x)",
            "X»@@Z (x)",
        ),
        (
            "<main>@foreach(n in [1]) @continue('a?>b' == 'b')X @endforeach</main>",
            "<main> X </main>",
            "<main>« X »</main>",
        ),
    ] {
        let env = Environment::builder(MemoryLoader::new().view("page", source))
            .structural_instrumentation(registration())?
            .build();
        assert_eq!(
            render(&env, &RequestContext::default(), ValueMap::new())?,
            stock,
            "{source}"
        );
        assert_eq!(
            render(
                &env,
                &request(RenderBudget::new(Limits::default())),
                ValueMap::new()
            )?,
            marked.replace('«', OPEN).replace('»', CLOSE),
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn round_six_captures_suppress_nested_markers_independently_of_registration() -> Result<()> {
    use oxblade::engine::RenderState;
    use std::sync::Arc;

    let leaf = Arc::new(
        Environment::builder(
            MemoryLoader::new()
                .view("page", "@if(false)X @endif")
                .view("value", "@if(true) A @endif"),
        )
        .structural_instrumentation(registration())?
        .build(),
    );

    for middle_registered in [None, Some(false), Some(true)] {
        let middle = if let Some(registered) = middle_registered {
            let middle = Environment::builder(MemoryLoader::new().view("page", "@part()"))
                .directive_fn("part", {
                    let leaf = leaf.clone();
                    move |_, out, cx| {
                        let html =
                            leaf.render_layers("page", [ValueMap::new()], cx.request(), None)?;
                        out.raw(&html)
                    }
                })?;
            let middle = if registered {
                middle.structural_instrumentation(registration())?
            } else {
                middle
            };
            Arc::new(middle.build())
        } else {
            leaf.clone()
        };

        for outer_registered in [false, true] {
            let outer = Environment::builder(
                MemoryLoader::new()
                    .view("page", "@section('s')@part()@endsection @hasSection('s')PRESENT @else EMPTY @endif")
                    .view("producer", "@section('s')@part()@endsection @section('content')@bytes()@endsection")
                    .view("reader", "@hasSection('s')PRESENT @else EMPTY @endif|@yield('s', 'fallback')|@yield('content')")
                    .view("length", "@bytes()"),
            )
            .directive_fn("part", {
                let middle = middle.clone();
                move |_, out, cx| {
                    let html = middle.render_layers("page", [ValueMap::new()], cx.request(), None)?;
                    out.raw(&html)
                }
            })?
            .directive_fn("bytes", {
                let leaf = leaf.clone();
                move |_, out, cx| {
                    let html = leaf.render_layers("value", [ValueMap::new()], cx.request(), None)?;
                    out.raw(&html.len().to_string())
                }
            })?;
            let outer = if outer_registered {
                outer.structural_instrumentation(registration())?
            } else {
                outer
            }
            .build();

            for markers in [false, true] {
                let request = RequestContext {
                    budget: Some(
                        RenderBudget::new(Limits::default())
                            .with_extension(StructuralRender::new().markers(markers)),
                    ),
                    ..Default::default()
                };
                assert_eq!(
                    outer.render_layers("length", [ValueMap::new()], &request, None)?,
                    "2"
                );
                let local = render(&outer, &request, ValueMap::new())?;
                assert_eq!(
                    local,
                    if markers && outer_registered {
                        format!("EMPTY {CLOSE}")
                    } else {
                        "EMPTY ".into()
                    }
                );
                // The independent producer and reader share only clean bytes.
                let shared = RequestContext {
                    budget: Some(
                        RenderBudget::new(Limits::default())
                            .with_render_state(RenderState::with_shared_sections())
                            .with_extension(StructuralRender::new().markers(markers)),
                    ),
                    ..Default::default()
                };
                assert_eq!(
                    outer.render_layers("producer", [ValueMap::new()], &shared, None)?,
                    ""
                );
                let reader = response_text(outer.__adapter_prepare_response(
                    "reader",
                    [ValueMap::new()],
                    &shared,
                    None,
                )?);
                assert_eq!(
                    reader,
                    if markers && outer_registered {
                        format!("EMPTY {CLOSE}||2")
                    } else {
                        "EMPTY ||2".into()
                    }
                );
            }
        }
    }

    // A standalone value stays clean even with the same flags.
    assert_eq!(
        leaf.render_layers(
            "value",
            [ValueMap::new()],
            &request(RenderBudget::new(Limits::default())),
            None
        )?,
        "A "
    );
    Ok(())
}

#[test]
fn native_include_trim_stops_at_the_first_marker() -> Result<()> {
    // Mounted Livewire 4.4.11 keeps the space behind the marker emitted by
    // the partial. With markers off, PhpEngine ltrim removes that space.
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", "<main>@include('partial')</main>")
            .view("partial", "@if(true) A @endif"),
    )
    .structural_instrumentation(registration())?
    .build();
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "<main>A </main>"
    );
    assert_eq!(
        render(
            &env,
            &request(RenderBudget::new(Limits::default())),
            ValueMap::new()
        )?,
        format!("<main>{OPEN} A {CLOSE}</main>")
    );
    Ok(())
}

#[test]
fn callback_value_renders_stay_clean_across_threads_and_async_suspension() -> Result<()> {
    use std::{
        future::poll_fn,
        sync::Arc,
        task::{Context, Poll, Waker},
        thread,
    };

    let leaf = Arc::new(
        Environment::builder(MemoryLoader::new().view("page", "@if(false)X @endif"))
            .structural_instrumentation(registration())?
            .build(),
    );
    let child = |env: &Environment<MemoryLoader>, flags: StructuralRender| {
        let request = RequestContext {
            budget: Some(RenderBudget::new(Limits::default()).with_extension(flags)),
            ..RequestContext::default()
        };
        env.render_layers("page", [ValueMap::new()], &request, None)
    };
    let outer = Environment::builder(MemoryLoader::new().view(
        "page",
        "@section('a')@spawned()@endsection @section('b')@scoped()@endsection @section('c')@deferred()@endsection @hasSection('a')PRESENT @else EMPTY @endif|@hasSection('b')PRESENT @else EMPTY @endif|@hasSection('c')PRESENT @else EMPTY @endif",
    ))
    // Independently configured value renders need no capture context.
    .directive_fn("spawned", {
        let leaf = leaf.clone();
        move |_, out, cx| {
            let flags = cx.request().extension::<StructuralRender>().unwrap().clone();
            let leaf = leaf.clone();
            let html = thread::spawn(move || child(&leaf, flags)).join().unwrap()?;
            out.raw(&html)
        }
    })?
    .directive_fn("scoped", {
        let leaf = leaf.clone();
        move |_, out, cx| {
            let flags = cx.request().extension::<StructuralRender>().unwrap();
            let html = thread::scope(|scope| {
                scope.spawn(|| child(&leaf, flags.clone())).join().unwrap()
            })?;
            out.raw(&html)
        }
    })?
    .directive_fn("deferred", {
        let leaf = leaf.clone();
        move |_, out, cx| {
            let flags = cx.request().extension::<StructuralRender>().unwrap().clone();
            let leaf = leaf.clone();
            let mut task = Box::pin(async move {
                let mut first_poll = true;
                poll_fn(|cx| {
                    if std::mem::take(&mut first_poll) {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    } else {
                        Poll::Ready(())
                    }
                })
                .await;
                child(&leaf, flags)
            });
            assert!(task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
            let Poll::Ready(html) = thread::spawn(move || {
                task.as_mut().poll(&mut Context::from_waker(Waker::noop()))
            }).join().unwrap() else {
                panic!("the task should finish on its second poll");
            };
            out.raw(&html?)
        }
    })?
    .build();

    for enabled in [false, true] {
        let flags = StructuralRender::new().markers(enabled);
        let request = RequestContext {
            budget: Some(RenderBudget::new(Limits::default()).with_extension(flags.clone())),
            ..RequestContext::default()
        };
        assert_eq!(
            render(&outer, &request, ValueMap::new())?,
            "EMPTY | EMPTY | EMPTY "
        );
        assert_eq!(child(&leaf, flags)?, "");
    }
    Ok(())
}

#[test]
fn livewire_literal_suffixes_and_mixed_case_loop_exits() -> Result<()> {
    let literal = [
        ("@if2(x)", "«@if2(x)"),
        ("@endif2(x)z", "@endif2(x)z"),
        ("@endif_foo('{{ 1 }}')", "@endif_foo('1')»"),
        ("@@if2('@if2')", "@if2('@if2')"),
        ("@endif2(nested(')'))", "@endif2(nested(')'))»"),
        ("@endif2('@if2')", "«@endif2('@if2')"),
        ("@endif2(') @if2(x)')", "«@endif2(') «@if2(x)')"),
        (r#"@endif2("{$a["x)"]}")"#, r#"@endif2("{$a["x)"]}")»"#),
        (
            "@endif2(<<<'TAG'\n)\nTAG\n)\nZ",
            "@endif2(<<<'TAG'\n)\nTAG\n)»Z",
        ),
        ("@iF_foo", "«@iF_foo"),
        ("@endif_foo\r\nZ", "@endif_foo»Z"),
        ("@EnDiF2(x)", "@EnDiF2(x)»"),
        ("@DiSk2(x) @EnDdIsK_foo", "«@DiSk2(x) @EnDdIsK_foo»"),
        ("@endif2(x)@if2(x)", "@endif2(x)»«@if2(x)"),
        ("@ifExtra(x) @endifExtra", "@ifExtra(x) @endifExtra"),
        ("@empty2(x)", "@empty2(x)"),
        ("@EnDeMpTy_foo", "@EnDeMpTy_foo»"),
        (
            "<script>@if2(x) @endif_foo</script>",
            "<script>@if2(x) @endif_foo</script>",
        ),
    ];
    let loops = [
        "Break", "BREAK", "bReAk", "bREAK", "BReAk", "brEAK", "Continue", "CONTINUE", "cOnTiNuE",
        "cONTINUE", "COnTiNuE", "coNTINUE",
    ];
    for (stock, marked) in
        literal
            .into_iter()
            .map(|(s, e)| (s.to_owned(), e))
            .chain(loops.into_iter().map(|name| {
                (
                    format!("@foreach(n in rows) A @{name} X @endforeach"),
                    "« A »",
                )
            }))
    {
        let env = Environment::builder(MemoryLoader::new().view("page", stock.as_str()))
            .condition("disk", |value: bool| value)?
            .structural_instrumentation(registration())?
            .build();
        assert_eq!(
            render(
                &env,
                &request(RenderBudget::new(Limits::default())),
                ValueMap::from([("rows".into(), Value::List(vec![Value::Int(1)]))])
            )?,
            marked.replace('«', OPEN).replace('»', CLOSE),
            "{stock}",
        );
    }
    Ok(())
}

#[test]
fn overlapping_precompiler_writes_follow_native_newline_boundaries() -> Result<()> {
    for newline in ["\n", "\r\n", "\r"] {
        let cases = [
            (
                format!("@unknown(')@endif{newline}'){newline}|"),
                "@unknown(')@endif»')»|",
            ),
            (
                format!(r#"@unknown([") @endif(x){newline}"]){newline}|"#),
                r#"@unknown([") @endif(x)»"])»|"#,
            ),
            ("@unknown(')@endif')Z".to_owned(), "@unknown(')@endif»')Z"),
            (
                format!("@class(['@endif']){newline}|"),
                r#"class="@endif"»|"#,
            ),
        ];
        for (source, expected) in cases {
            let env = Environment::builder(MemoryLoader::new().view("page", source.as_str()))
                .structural_instrumentation(registration())?
                .build();
            assert_eq!(
                render(
                    &env,
                    &request(RenderBudget::new(Limits::default())),
                    ValueMap::new()
                )?,
                expected.replace('»', CLOSE),
                "{source:?}",
            );
        }
    }
    Ok(())
}

#[test]
fn response_capture_does_not_inherit_markers_from_a_rebuilt_region_request() -> Result<()> {
    use std::sync::Arc;

    let leaf = Arc::new(
        Environment::builder(MemoryLoader::new().view("page", "@if(false)X @endif"))
            .structural_instrumentation(registration())?
            .build(),
    );
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@section('s')@part()@endpart @endsection @hasSection('s')PRESENT @else EMPTY @endif",
    ))
    .structural_instrumentation(registration())?
    .region_fn(
        "part",
        "endpart",
        Registration::new("test.rebuilt", "1"),
        move |region| {
            let rebuilt = RequestContext {
                budget: Some(
                    region
                        .budget()
                        .clone()
                        .with_extension(StructuralRender::new().markers(true)),
                ),
                ..RequestContext::default()
            };
            let html = leaf.render_layers("page", [ValueMap::new()], &rebuilt, None)?;
            region.out().raw(&html)
        },
    )?
    .build();
    let request = request(RenderBudget::new(Limits::default()));
    assert_eq!(
        env.render_layers("page", [ValueMap::new()], &request, None)?,
        "EMPTY "
    );
    assert_eq!(
        render(&env, &request, ValueMap::new())?,
        format!("EMPTY {CLOSE}")
    );
    Ok(())
}

#[derive(serde::Serialize, oxblade::Shape, oxblade::View)]
#[view("page")]
struct ValueInventoryPage {}
const VALUE_INVENTORY_SOURCE: &str = "@if(true)X @endif";
#[derive(serde::Deserialize, oxblade::Shape)]
struct ValueInventoryProbe {}
#[oxblade::component("probe")]
impl ValueInventoryProbe {
    fn render(
        &self,
        cx: &oxblade::render::components::ComponentContext<'_, '_>,
        out: &mut oxblade::render::components::Output,
    ) -> Result<()> {
        let child = Environment::builder(MemoryLoader::new().view("page", VALUE_INVENTORY_SOURCE))
            .structural_instrumentation(registration())?
            .build();
        out.raw(&child.render_layers("page", [ValueMap::new()], cx.request(), None)?)
    }
}

#[test]
fn core_value_render_inventory_is_marker_free() -> Result<()> {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", VALUE_INVENTORY_SOURCE)
            .view("callback", "<x-probe />")
            .view("components.tile", VALUE_INVENTORY_SOURCE)
            .view("sections", "@section('test')@if(true)X @endif @endsection")
            .view("fragment", "@fragment('f')@if(true)X @endif @endfragment"),
    )
    .structural_instrumentation(registration())?
    .component(ValueInventoryProbe::OXBLADE_COMPONENT)
    .build();
    let request = request(RenderBudget::new(Limits::default()));
    for (name, rendered) in [
        ("render", env.render("page", ValueMap::new())?),
        ("render_model", env.render_model(&ValueInventoryPage {})?),
        (
            "render_json",
            env.render_json("page", &serde_json::json!({}))?,
        ),
        (
            "render_layers",
            env.render_layers("page", [ValueMap::new()], &request, None)?,
        ),
        (
            "render_layers_without_bound_region_selections",
            env.render_layers_without_bound_region_selections("page", [ValueMap::new()], &request)?,
        ),
        (
            "render_when",
            env.render_when(true, "page", ValueMap::new())?,
        ),
        (
            "render_unless",
            env.render_unless(false, "page", ValueMap::new())?,
        ),
        (
            "render_each",
            env.render_each("page", Value::List(vec![Value::Int(1)]), "item", None)?,
        ),
        (
            "render_each_layers",
            env.render_each_layers(
                "page",
                Value::List(vec![Value::Int(1)]),
                "item",
                None,
                [],
                &request,
            )?,
        ),
        (
            "render_str",
            env.render_str(VALUE_INVENTORY_SOURCE, ValueMap::new())?,
        ),
        (
            "render_component",
            env.render_component("tile", ValueMap::new())?,
        ),
        (
            "render_fragments",
            env.render_fragments("fragment", ValueMap::new(), Some(&["f"]))?,
        ),
        (
            "render_fragments_if",
            env.render_fragments_if(true, "fragment", ValueMap::new(), Some(&["f"]))?,
        ),
        (
            "render_fragment_layers",
            env.render_fragment_layers("fragment", [ValueMap::new()], &request, Some(&["f"]))?,
        ),
        (
            "render_sections",
            env.render_sections("sections", ValueMap::new())?["test"].clone(),
        ),
        (
            "render_section_layers",
            env.render_section_layers("sections", [ValueMap::new()], &request)?["test"].clone(),
        ),
    ] {
        assert!(
            rendered.starts_with('X') && !rendered.contains("<!--"),
            "{name}: {rendered:?}"
        );
    }
    assert_eq!(
        env.render_layers("callback", [ValueMap::new()], &request, None)?,
        "X "
    );
    let mut nested = ValueMap::new();
    env.nest(&mut nested, "child", "page", ValueMap::new())?;
    assert_eq!(nested["child"].display()?, "X ");
    Ok(())
}

#[test]
fn spliced_sites_use_child_config_and_stop_at_capture_and_value_boundaries() -> Result<()> {
    use oxblade::{MarkedHtml, extend::PrefixComponentRender};
    use std::sync::Arc;

    fn portable<T: Send + Sync>() {}
    portable::<MarkedHtml>();

    const FOREIGN_OPEN: &str = "<!--foreign-open-->";
    const FOREIGN_CLOSE: &str = "<!--foreign-close-->";
    let child = Environment::builder(MemoryLoader::new().view("child", "@if(true)  β @endif"))
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("foreign", "2"))
                .markers(FOREIGN_OPEN, FOREIGN_CLOSE),
        )?
        .build();
    let make_child = Arc::new(move || {
        child.render_marked_layers(
            "child",
            [],
            &request(RenderBudget::new(Limits::default())),
            None,
        )
    });
    let component_child = Arc::clone(&make_child);
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "é@if(true)P @endif|@child()@verbatim\nN@endverbatim|@section('capture')@child()|<x-test-child />|@endsection|@yield('capture')",
    ))
    .structural_instrumentation(registration())?
    .component_prefix("test", move |_, _, _, out| {
        out.write_marked(component_child()?)?;
        Ok(PrefixComponentRender::Direct)
    })
    .directive_fn("child", move |_, out, _| {
        let child = make_child()?;
        assert_eq!(child.html().as_str(), "β ");
        assert_eq!(serde_json::to_value(&child).unwrap(), "β ");
        out.write_marked(child)
    })?
    .build();
    let expected_clean = "éP |β \nN||β |β |";
    let enabled = request(RenderBudget::new(Limits::default()));
    let disabled = RequestContext::default();
    assert_eq!(render(&env, &disabled, ValueMap::new())?, expected_clean);
    assert_eq!(
        env.render_layers("page", [], &enabled, None)?,
        expected_clean
    );
    assert_eq!(
        render(&env, &enabled, ValueMap::new())?,
        format!(
            "é{OPEN}P {CLOSE}|{FOREIGN_OPEN}  β {FOREIGN_CLOSE}N||{FOREIGN_OPEN}  β {FOREIGN_CLOSE}|{FOREIGN_OPEN}  β {FOREIGN_CLOSE}|"
        )
    );
    let marked = env.render_marked_layers("page", [], &enabled, None)?;
    assert_eq!(marked.html().as_str(), expected_clean);
    assert_eq!(marked.freeze().as_str(), expected_clean);

    #[cfg(feature = "conformance-markers")]
    {
        let stripped = RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default()).with_extension(
                    StructuralRender::new()
                        .markers(true)
                        .strip_for_conformance(),
                ),
            ),
            ..RequestContext::default()
        };
        assert_eq!(render(&env, &stripped, ValueMap::new())?, expected_clean);
        let mut response = oxblade::extend::MarkedResponse::new(stripped.budget.as_ref().unwrap());
        response.write_marked(env.render_marked_layers("page", [], &stripped, None)?)?;
        assert_eq!(
            response.into_response().into_response_bytes(),
            expected_clean.as_bytes()
        );
    }
    Ok(())
}

#[test]
fn typed_assembler_preserves_site_order_and_php_close_boundaries() -> Result<()> {
    use oxblade::{Html, extend::MarkedResponse};

    let env = Environment::builder(
        MemoryLoader::new()
            .view("adjacent", "@if(false)X @endif")
            .view("interrupted", "@if(false)X @endif{{ '' }}")
            // Blade strips comments before statements, so a comment cannot separate `@endif` from
            // `@endpiece`; a trailing CR separates `@endpiece` and leaves `CloseTail::Lf` for `\n`.
            .view("region", "@piece()@if(false)X @endif\r@endpiece"),
    )
    .structural_instrumentation(registration())?
    .region_fn(
        "piece",
        "endpiece",
        Registration::new("test.typed", "1"),
        |region| {
            let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
            region.out().write_marked(body)
        },
    )?
    .build();
    for (source, literal, expected) in [
        ("adjacent", "\nend", "end"),
        ("adjacent", "\r\nend", "end"),
        ("adjacent", "\rend", "end"),
        ("adjacent", "\n\nend", "\nend"),
        ("interrupted", "\nend", "\nend"),
        ("region", "\nend", "end"),
    ] {
        let request = request(RenderBudget::new(Limits::default()));
        let budget = request.budget.as_ref().unwrap();
        let mut inner = MarkedResponse::new(budget);
        inner.write_html(&Html::new("é"))?;
        let piece = env.render_marked_layers(source, [], &request, None)?;
        assert_eq!(piece.html().as_str(), "");
        inner.write_marked(piece)?;
        let mut outer = MarkedResponse::new(budget);
        outer.write_marked(inner.into_marked_html())?;
        outer.write_html(&Html::new(literal))?;
        let mounted = outer.into_response().into_response_bytes();
        assert_eq!(mounted, format!("é{OPEN}{CLOSE}{expected}").as_bytes());
    }
    let request = request(RenderBudget::new(Limits::default()));
    let budget = request.budget.as_ref().unwrap();
    let mut response = MarkedResponse::new(budget);
    response.write_html(&Html::new("é"))?;
    response.write_marked(env.render_marked_layers("adjacent", [], &request, None)?)?;
    response.write_html(&Html::new("\r"))?;
    response.write_html(&Html::new("\nend"))?;
    let piece = response.into_marked_html();
    assert_eq!(piece.html().as_str(), "é\r\nend");
    let with_prefix = piece.with_html_inserted(2, &Html::new("insertion"), budget)?;
    let mut final_response = MarkedResponse::new(budget);
    final_response.write_marked(with_prefix)?;
    assert_eq!(
        final_response.into_response().into_response_bytes(),
        format!("éinsertion{OPEN}{CLOSE}end").as_bytes()
    );
    Ok(())
}

#[test]
fn inserting_between_cr_and_lf_does_not_change_capture_behavior() -> Result<()> {
    use oxblade::{Html, extend::MarkedResponse};

    for split in [false, true] {
        let child = Environment::builder(MemoryLoader::new().view("child", "@if(true)X @endif"))
            .structural_instrumentation(registration())?
            .build();
        let env = Environment::builder(
            MemoryLoader::new()
                .view(
                    "page",
                    "|p|@section('s')@edit()@endsection\n@yield('s', 'fallback')",
                )
                .view("direct", "@edit()"),
        )
        .structural_instrumentation(registration())?
        .directive_fn("edit", move |_, out, cx| {
            let req = cx.request();
            let budget = req.budget.as_ref().unwrap();
            let mut assembled = MarkedResponse::new(budget);
            assembled.write_marked(child.render_marked_layers("child", [], req, None)?)?;
            if split {
                assembled.write_html(&Html::new("\r"))?;
                assembled.write_html(&Html::new("\nZ"))?;
            } else {
                assembled.write_html(&Html::new("\r\nZ"))?;
            }
            if let Ok(edited) =
                assembled
                    .into_marked_html()
                    .with_html_inserted(3, &Html::new("!"), budget)
            {
                out.write_marked(edited)?;
            }
            Ok(())
        })?
        .build();
        let off = RequestContext {
            budget: Some(RenderBudget::new(Limits::default())),
            ..Default::default()
        };
        let on = request(RenderBudget::new(Limits::default()));
        assert_eq!(render(&env, &off, ValueMap::new())?, "|p|X \r!\nZ");
        assert_eq!(
            render(&env, &on, ValueMap::new())?,
            format!("|p|{OPEN}X {CLOSE}\r!\nZ")
        );
        for req in [&off, &on] {
            assert_eq!(env.render_layers("page", [], req, None)?, "|p|X \r!\nZ");
        }
        let direct = env.__adapter_prepare_response("direct", [], &on, None)?;
        assert_eq!(response_text(direct), format!("{OPEN}X {CLOSE}\r!\nZ"));
    }
    Ok(())
}

#[test]
fn marked_writer_edits_match_clean_properties() -> Result<()> {
    use oxblade::{Html, MarkedHtml, extend::MarkedResponse};

    let env = Environment::builder(
        MemoryLoader::new()
            .view("end", "@if(true) β @endif")
            .view("cr", "@if(false)X @endif\r")
            .view("non-end", "@if(true) é @endif\n!")
            .view(
                "compiled",
                "<main>@if(true)X@endif| @endif\r{{-- --}}\nZ</main>",
            )
            .view("clean", "Ω"),
    )
    .structural_instrumentation(registration())?
    .build();

    fn step(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state as usize
    }

    for seed in 1..=128 {
        let mut rng = seed;
        let off = RequestContext {
            budget: Some(RenderBudget::new(Limits::default())),
            ..Default::default()
        };
        let on = request(RenderBudget::new(Limits::default()));
        let mut pair = [&off, &on].map(|req| {
            let budget = req.budget.as_ref().unwrap();
            (
                req,
                budget,
                Some(MarkedResponse::new(budget).into_marked_html()),
            )
        });

        for action in 0..64 {
            let op = step(&mut rng) % 4;
            let at = step(&mut rng) % (pair[0].2.as_ref().unwrap().html().as_str().len() + 2);
            let literal = ["\r", "\nZ", "\r\nZ", "ég", "", "!"][step(&mut rng) % 6];
            let view = ["end", "cr", "non-end", "compiled", "clean"][step(&mut rng) % 5];
            let mut outcomes = Vec::new();
            for (req, budget, slot) in &mut pair {
                let piece: MarkedHtml = slot.take().unwrap();
                let (outcome, next) = if op == 0 {
                    match piece.forward_copy(budget)?.with_html_inserted(
                        at,
                        &Html::new(literal),
                        budget,
                    ) {
                        Ok(edited) => (Ok(()), edited),
                        Err(error) => (Err(error.to_string()), piece),
                    }
                } else {
                    let mut out = MarkedResponse::new(budget);
                    out.write_marked(piece)?;
                    let outcome = if op == 1 {
                        out.write_marked(env.render_marked_layers(view, [], req, None)?)
                    } else {
                        out.write_html(&Html::new(literal))
                    };
                    (
                        outcome.map_err(|error| error.to_string()),
                        out.into_marked_html(),
                    )
                };
                outcomes.push(outcome);
                *slot = Some(next);
            }
            assert_eq!(outcomes[0], outcomes[1], "seed {seed}, action {action}");
            assert_eq!(
                pair[0].2.as_ref().unwrap().html(),
                pair[1].2.as_ref().unwrap().html(),
                "seed {seed}, action {action}",
            );
        }
        // Also replay the edited tape and exercise its ordering and bounds.
        let (_, budget, piece) = &mut pair[1];
        let mut out = MarkedResponse::new(budget);
        out.write_marked(piece.take().unwrap())?;
        let _bytes = out.into_response().into_response_bytes();
    }
    Ok(())
}

#[test]
fn source_terminal_cr_consumes_a_caller_lf_on_typed_splice() -> Result<()> {
    let child = Environment::builder(MemoryLoader::new().view("child", "@if(true)X @endif\r"))
        .structural_instrumentation(registration())?
        .build();
    let env =
        Environment::builder(MemoryLoader::new().view("page", "|@child()@verbatim\nZ@endverbatim"))
            .structural_instrumentation(registration())?
            .directive_fn("child", move |_, out, cx| {
                out.write_marked(child.render_marked_layers("child", [], cx.request(), None)?)
            })?
            .build();

    let enabled = request(RenderBudget::new(Limits::default()));
    assert_eq!(
        render(&env, &enabled, ValueMap::new())?,
        format!("|{OPEN}X {CLOSE}Z")
    );
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "|X \nZ",
    );
    Ok(())
}

#[test]
fn discarded_component_output_still_charges_scan_and_rebase() -> Result<()> {
    use oxblade::extend::PrefixComponentRender;
    use std::sync::Mutex;

    let cost = |blocks: usize| -> Result<usize> {
        let child = Environment::builder(
            MemoryLoader::new().view("child", "@if(false)X @endif|".repeat(blocks)),
        )
        .structural_instrumentation(registration())?
        .build();
        let piece = Mutex::new(Some(child.render_marked_layers(
            "child",
            [],
            &request(RenderBudget::new(Limits::default())),
            None,
        )?));
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", "<x-test-child />")
                .view("view", "V"),
        )
        .structural_instrumentation(registration())?
        .component_prefix("test", move |_, _, _, out| {
            let piece = piece.lock().unwrap().take().unwrap();
            std::thread::scope(|scope| scope.spawn(|| out.write_marked(piece)).join().unwrap())?;
            Ok(PrefixComponentRender::View("view".to_owned()))
        })
        .build();
        let req = request(RenderBudget::new(Limits::default()).with_work_limit(1_000_000));
        let budget = req.budget.as_ref().unwrap();
        let initial = budget.remaining_work();
        assert_eq!(render(&env, &req, ValueMap::new())?, "V");
        Ok(initial - budget.remaining_work())
    };
    // Two sites per block, with a scan and rebase for each site.
    assert_eq!(cost(100)? - cost(1)?, 99 * 2 * 2);
    Ok(())
}

#[test]
fn explicit_forward_copy_preserves_sites_and_charges_output() -> Result<()> {
    use oxblade::extend::MarkedResponse;

    let env = Environment::builder(MemoryLoader::new().view("child", "@if(true)X @endif"))
        .structural_instrumentation(registration())?
        .build();
    let req = request(RenderBudget::new(Limits::default()));
    let budget = req.budget.as_ref().unwrap();
    let child = env.render_marked_layers("child", [], &req, None)?;
    let expected = format!("{OPEN}X {CLOSE}");
    let before = budget.remaining_output();
    let copy = child.forward_copy(budget)?;
    assert_eq!(before - budget.remaining_output(), expected.len());

    let mut out = MarkedResponse::new(budget);
    out.write_marked(child)?;
    out.write_marked(copy)?;
    assert_eq!(before - budget.remaining_output(), 3 * expected.len());
    assert_eq!(
        out.into_response().into_response_bytes(),
        expected.repeat(2).as_bytes()
    );
    Ok(())
}

#[test]
fn parse_time_consumed_newline_is_not_consumed_again_at_splice_boundary() -> Result<()> {
    use oxblade::{extend::PrefixComponentRender, region::Registration};
    use std::sync::Arc;

    let child_env = Arc::new(
        Environment::builder(
            MemoryLoader::new()
                .view("child", "@if(true)<span>hi</span>@endif")
                .view("cr_child", "@if(true)tail @endif\r"),
        )
        .structural_instrumentation(registration())?
        .build(),
    );

    let c1 = Arc::clone(&child_env);
    let c2 = Arc::clone(&child_env);
    let c3 = child_env;
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "comp_self",
                "<div>\n<x-test-child />\n\n<p>next</p>\n</div>",
            )
            .view(
                "comp_paired",
                "<div>\n<x-test-child></x-test-child>\n\n<p>next</p>\n</div>",
            )
            .view("dir_blank", "<div>\n@child()\n\n<p>next</p>\n</div>")
            .view(
                "dir_verbatim",
                "<div>\n@child()\n@verbatim\nZ@endverbatim</div>",
            )
            .view("dir_crlf", "<div>\n@cr_child()\r\n\n<p>next</p>\n</div>")
            .view(
                "island_blank",
                "<div>\n@island()@if(true)tail @endif @endisland\n\n<p>next</p>\n</div>",
            ),
    )
    .structural_instrumentation(registration())?
    .component_prefix("test", move |_, _, cx, out| {
        out.write_marked(c1.render_marked_layers("child", [], cx.request(), None)?)?;
        Ok(PrefixComponentRender::Direct)
    })
    .directive_fn("child", move |_, out, cx| {
        out.write_marked(c2.render_marked_layers("child", [], cx.request(), None)?)
    })?
    .directive_fn("cr_child", move |_, out, cx| {
        out.write_marked(c3.render_marked_layers("cr_child", [], cx.request(), None)?)
    })?
    .region_fn(
        "island",
        "endisland",
        Registration::new("test.island", "1"),
        |region| {
            let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
            region.out().write_marked(body)
        },
    )?
    .build();

    let enabled = request(RenderBudget::new(Limits::default()));
    let off = RequestContext::default();
    let expected_cases = [
        (
            "comp_self",
            format!("<div>\n{OPEN}<span>hi</span>{CLOSE}\n<p>next</p>\n</div>"),
            "<div>\n<span>hi</span>\n<p>next</p>\n</div>",
        ),
        (
            "comp_paired",
            format!("<div>\n{OPEN}<span>hi</span>{CLOSE}\n<p>next</p>\n</div>"),
            "<div>\n<span>hi</span>\n<p>next</p>\n</div>",
        ),
        (
            "dir_blank",
            format!("<div>\n{OPEN}<span>hi</span>{CLOSE}\n<p>next</p>\n</div>"),
            "<div>\n<span>hi</span>\n<p>next</p>\n</div>",
        ),
        (
            "dir_verbatim",
            format!("<div>\n{OPEN}<span>hi</span>{CLOSE}\nZ</div>"),
            "<div>\n<span>hi</span>\nZ</div>",
        ),
        (
            "dir_crlf",
            format!("<div>\n{OPEN}tail {CLOSE}\n<p>next</p>\n</div>"),
            "<div>\ntail \n<p>next</p>\n</div>",
        ),
        (
            "island_blank",
            format!("<div>\n{OPEN}tail {CLOSE} \n<p>next</p>\n</div>"),
            "<div>\ntail  \n<p>next</p>\n</div>",
        ),
    ];
    for (view, expected_on, expected_off) in expected_cases {
        let on_out = env.render_marked_layers(view, [ValueMap::new()], &enabled, None)?;
        let off_out = env.render_layers(view, [ValueMap::new()], &off, None)?;
        assert_eq!(off_out, expected_off, "markers-off mismatch for {view}");
        assert_eq!(
            on_out.html().as_str(),
            expected_off,
            "clean HTML mismatch for {view}"
        );
        let mut resp = oxblade::extend::MarkedResponse::new(enabled.budget.as_ref().unwrap());
        resp.write_marked(on_out)?;
        assert_eq!(
            String::from_utf8(resp.into_response().into_response_bytes()).unwrap(),
            expected_on,
            "markers-on mismatch for {view}"
        );
    }
    Ok(())
}

#[test]
fn extends_whitespace_only_layout_does_not_keep_stale_splice_boundary() -> Result<()> {
    use oxblade::extend::MarkedResponse;

    let env = Environment::builder(
        MemoryLoader::new()
            .view("layout", "   ")
            .view("child", "@extends('layout')@if(false)X @endif"),
    )
    .structural_instrumentation(registration())?
    .build();
    let enabled = request(RenderBudget::new(Limits::default()));
    let budget = enabled.budget.as_ref().unwrap();
    let child = env.render_marked_layers("child", [], &enabled, None)?;
    let mut out = MarkedResponse::new(budget);
    out.write_marked(child)?;
    out.write_html(&oxblade::Html::new("\nZ"))?;
    let rendered = String::from_utf8(out.into_response().into_response_bytes()).unwrap();
    assert_eq!(rendered, format!("{OPEN}{CLOSE}\nZ"));
    Ok(())
}

#[test]
fn splice_boundaries_do_not_leak_across_loops_switch_once_or_template_directives() -> Result<()> {
    use oxblade::extend::{MarkedResponse, PrefixComponentRender};
    use std::sync::Arc;

    let child_env = Arc::new(
        Environment::builder(MemoryLoader::new().view("child", "@if(true)<span>hi</span>@endif"))
            .structural_instrumentation(registration())?
            .build(),
    );
    let c1 = Arc::clone(&child_env);
    let c2 = child_env;
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "loop_backedge",
                "<div>@foreach(i in [1, 2])\n\n<p>row</p><x-test-child />@endforeach</div>",
            )
            .view(
                "switch_fallthrough",
                "<div>@switch(1)\n@case(1)\nA @child()@case(2)\n\nB @endswitch</div>",
            )
            .view(
                "once_verbatim",
                "<div>@once @child()@endonce@verbatim\nZ@endverbatim</div>",
            )
            .view("directive_blank", "<div>\n@wrap()\n\n<p>next</p>\n</div>")
            .view(
                "directive_verbatim",
                "<div>\n@wrap()\n@verbatim\nZ@endverbatim</div>",
            )
            .view("directive_if", "@wrap_if()\n\n<p>next</p>"),
    )
    .structural_instrumentation(registration())?
    .component_prefix("test", move |_, _, cx, out| {
        out.write_marked(c1.render_marked_layers("child", [], cx.request(), None)?)?;
        Ok(PrefixComponentRender::Direct)
    })
    .directive_fn("child", move |_, out, cx| {
        out.write_marked(c2.render_marked_layers("child", [], cx.request(), None)?)
    })?
    .directive("wrap", "@child()")?
    .directive("wrap_if", "@if(true)X @endif")?
    .build();

    let enabled = request(RenderBudget::new(Limits::default()));
    let off = RequestContext::default();
    for view in [
        "loop_backedge",
        "switch_fallthrough",
        "once_verbatim",
        "directive_blank",
        "directive_verbatim",
        "directive_if",
    ] {
        let off_out = env.render_layers(view, [ValueMap::new()], &off, None)?;
        let marked = env.render_marked_layers(view, [ValueMap::new()], &enabled, None)?;
        assert_eq!(
            marked.html().as_str(),
            off_out,
            "clean HTML mismatch for {view}"
        );
        let mut resp = MarkedResponse::new(enabled.budget.as_ref().unwrap());
        resp.write_marked(marked)?;
        let rendered = String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
        let stripped = rendered.replace(OPEN, "").replace(CLOSE, "");
        assert_eq!(stripped, off_out, "boundary leak for {view}: {rendered:?}");
    }
    Ok(())
}

#[test]
fn property_parse_consumed_newline_never_reconsumed_across_random_splices() -> Result<()> {
    use oxblade::{
        extend::{MarkedResponse, PrefixComponentRender},
        region::Registration,
    };
    use std::sync::Arc;

    let child_env = Arc::new(
        Environment::builder(
            MemoryLoader::new()
                .view("child", "@if(true)C @endif")
                .view("cr", "@if(true)R @endif\r"),
        )
        .structural_instrumentation(registration())?
        .build(),
    );

    let tokens = [
        "<x-test-child />",
        "<x-test-child></x-test-child>",
        "@child()",
        "@cr()",
        "@island()@if(true)I @endif @endisland",
    ];
    let tails = [
        "\n\nX ",
        "\r\n\nX ",
        "\n\r\nX ",
        "\n@verbatim\nV @endverbatim|",
        "\r\n@verbatim\nV @endverbatim|",
        "\n",
        "\r\n",
        " ",
        "|",
    ];

    for seed in 0u64..64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        };
        let mut template = String::from("<div>");
        for _ in 0..8 {
            template.push_str(tokens[next() % tokens.len()]);
            template.push_str(tails[next() % tails.len()]);
        }
        template.push_str("</div>");

        let c1 = Arc::clone(&child_env);
        let c2 = Arc::clone(&child_env);
        let c3 = Arc::clone(&child_env);
        let env = Environment::builder(MemoryLoader::new().view("page", template.as_str()))
            .structural_instrumentation(registration())?
            .component_prefix("test", move |_, _, cx, out| {
                out.write_marked(c1.render_marked_layers("child", [], cx.request(), None)?)?;
                Ok(PrefixComponentRender::Direct)
            })
            .directive_fn("child", move |_, out, cx| {
                out.write_marked(c2.render_marked_layers("child", [], cx.request(), None)?)
            })?
            .directive_fn("cr", move |_, out, cx| {
                out.write_marked(c3.render_marked_layers("cr", [], cx.request(), None)?)
            })?
            .region_fn(
                "island",
                "endisland",
                Registration::new("test.island", "1"),
                |region| {
                    let body = region.render_body_marked(ValueMap::new(), |_| Ok(()))?;
                    region.out().write_marked(body)
                },
            )?
            .build();

        let off = env.render_layers("page", [ValueMap::new()], &RequestContext::default(), None)?;
        let enabled = request(RenderBudget::new(Limits::default()));
        let marked = env.render_marked_layers("page", [ValueMap::new()], &enabled, None)?;
        assert_eq!(
            marked.html().as_str(),
            off,
            "clean HTML mismatch seed={seed}"
        );

        let mut resp = MarkedResponse::new(enabled.budget.as_ref().unwrap());
        resp.write_marked(marked)?;
        let bytes = String::from_utf8(resp.into_response().into_response_bytes()).unwrap();
        let stripped = bytes.replace(OPEN, "").replace(CLOSE, "");
        // Every parse-time newline was already consumed once; marker stripping must match markers-off
        // (except at non-newline splices where CR+LF could fuse, none of our tails begin with LF without
        // a preceding consumed newline).
        assert_eq!(
            stripped, off,
            "double newline consumption seed={seed} template={template:?}"
        );
    }
    Ok(())
}

#[test]
fn shared_prefix_anonymous_component_paths_project_the_winning_candidate_view() -> Result<()> {
    use oxblade::loader::FilesystemLoader;

    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir_all(first.join("panel")).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(root.path().join("page.blade.html"), "<x-ui::panel />").unwrap();
    std::fs::write(first.join("panel/index.blade.html"), "FIRST-INDEX").unwrap();
    std::fs::write(second.join("panel.blade.html"), "SECOND-DIRECT").unwrap();

    // Laravel puts both directories in the same xxh128("ui") view namespace, so candidate
    // `panel` in `second` wins over `panel.index` in `first` for both rendering and projection.
    let loader = FilesystemLoader::new(root.path())
        .namespace("ui", &first)
        .namespace("ui", &second);
    let env = Environment::builder(loader)
        .structural_instrumentation(registration())?
        .build();
    let enabled = request(RenderBudget::new(Limits::default()));
    assert_eq!(render(&env, &enabled, ValueMap::new())?, "SECOND-DIRECT");
    assert_eq!(
        render(&env, &RequestContext::default(), ValueMap::new())?,
        "SECOND-DIRECT"
    );
    Ok(())
}

#[test]
fn slots_default_and_named_names_separate_authored_slot_named_slot_from_implicit_body() -> Result<()>
{
    use oxblade::extend::{PrefixComponentOptions, PrefixComponentRender};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default, PartialEq, Eq)]
    struct Seen {
        names: Vec<String>,
        named_names: Vec<String>,
        named_marked: Vec<(String, String)>,
        default_marked: String,
        default_text: String,
        slot_marked: Option<String>,
        slot_text: String,
    }

    let cases = [
        (
            "authored_slot_and_body",
            "<x-probe-c><x-slot name=\"slot\"> named </x-slot> body </x-probe-c>",
            true,
            Seen {
                names: vec!["slot".into()],
                named_names: vec!["slot".into()],
                named_marked: vec![("slot".into(), " named ".into())],
                default_marked: " body ".into(),
                default_text: "body".into(),
                slot_marked: Some(" named ".into()),
                slot_text: "named".into(),
            },
        ),
        (
            "authored_slot_and_markers",
            "<x-probe-c><x-slot name=\"slot\">@if(true)N @endif</x-slot>@if(true)B @endif</x-probe-c>",
            true,
            Seen {
                names: vec!["slot".into()],
                named_names: vec!["slot".into()],
                named_marked: vec![("slot".into(), format!("{OPEN}N {CLOSE}"))],
                default_marked: format!("{OPEN}B {CLOSE}"),
                default_text: "B".into(),
                slot_marked: Some(format!("{OPEN}N {CLOSE}")),
                slot_text: "N".into(),
            },
        ),
        (
            "only_default_body",
            "<x-probe-c> body </x-probe-c>",
            true,
            Seen {
                names: vec!["slot".into()],
                named_names: vec![],
                named_marked: vec![],
                default_marked: " body ".into(),
                default_text: "body".into(),
                slot_marked: Some(" body ".into()),
                slot_text: "body".into(),
            },
        ),
        (
            "capitalized_slot_and_body",
            "<x-probe-c><x-slot name=\"Slot\"> cap </x-slot> body </x-probe-c>",
            true,
            Seen {
                names: vec!["Slot".into(), "slot".into()],
                named_names: vec!["Slot".into()],
                named_marked: vec![("Slot".into(), " cap ".into())],
                default_marked: " body ".into(),
                default_text: "body".into(),
                slot_marked: Some(" body ".into()),
                slot_text: "cap".into(),
            },
        ),
        (
            "both_capitalized_and_lowercase_slot_plus_body",
            "<x-probe-c><x-slot name=\"Slot\"> cap </x-slot><x-slot name=\"slot\"> low </x-slot> body </x-probe-c>",
            true,
            Seen {
                names: vec!["Slot".into(), "slot".into()],
                named_names: vec!["Slot".into(), "slot".into()],
                named_marked: vec![
                    ("Slot".into(), " cap ".into()),
                    ("slot".into(), " low ".into()),
                ],
                default_marked: " body ".into(),
                default_text: "body".into(),
                slot_marked: Some(" low ".into()),
                slot_text: "low".into(),
            },
        ),
        (
            "authored_slot_and_empty_body",
            "<x-probe-c><x-slot name=\"slot\">named</x-slot></x-probe-c>",
            true,
            Seen {
                names: vec!["slot".into()],
                named_names: vec!["slot".into()],
                named_marked: vec![("slot".into(), "named".into())],
                default_marked: String::new(),
                default_text: String::new(),
                slot_marked: Some("named".into()),
                slot_text: "named".into(),
            },
        ),
        (
            "stock_prefix_authored_slot_and_body",
            "<x-probe-c><x-slot name=\"slot\"> named </x-slot> body </x-probe-c>",
            false,
            Seen {
                names: vec!["slot".into()],
                named_names: vec!["slot".into()],
                named_marked: vec![("slot".into(), "named".into())],
                default_marked: "body".into(),
                default_text: "body".into(),
                slot_marked: Some("named".into()),
                slot_text: "named".into(),
            },
        ),
    ];

    for (label, template, preserve, expected) in cases {
        let recorded = Arc::new(Mutex::new(Seen::default()));
        let recorded_cb = Arc::clone(&recorded);
        let options = PrefixComponentOptions::new().preserve_slots(preserve);
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .structural_instrumentation(registration())?
            .component_prefix_with_options("probe", options, move |_, _, cx, _| {
                let slots = cx.slots();
                let budget = cx.request().budget.as_ref().unwrap();
                let to_bytes = |html| -> Result<String> {
                    let mut resp = oxblade::extend::MarkedResponse::new(budget);
                    resp.write_marked(html)?;
                    Ok(String::from_utf8(resp.into_response().into_response_bytes()).unwrap())
                };
                let named_names: Vec<String> = slots.named_names().map(str::to_owned).collect();
                let mut named_marked = Vec::new();
                for name in &named_names {
                    let html = slots.marked(name)?.expect("authored named slot");
                    named_marked.push((name.clone(), to_bytes(html)?));
                }
                let slot_marked = match slots.marked("slot")? {
                    Some(html) => Some(to_bytes(html)?),
                    None => None,
                };
                *recorded_cb.lock().unwrap() = Seen {
                    names: slots.names().map(str::to_owned).collect(),
                    named_names,
                    named_marked,
                    default_marked: to_bytes(slots.default_marked()?)?,
                    default_text: slots.default_text(),
                    slot_marked,
                    slot_text: slots.text("slot"),
                };
                Ok(PrefixComponentRender::Direct)
            })
            .build();
        let req = request(RenderBudget::new(Limits::default()));
        let _ = env.render_marked_layers("page", [], &req, None)?;
        assert_eq!(*recorded.lock().unwrap(), expected, "{label}");
    }

    // Plain-text render rejects default_marked() with the same error as marked().
    let plain_env =
        Environment::builder(MemoryLoader::new().view("page", "<x-probe-c>plain body</x-probe-c>"))
            .plain_text(true)
            .component_prefix_with_options(
                "probe",
                PrefixComponentOptions::new().preserve_slots(true),
                |_, _, cx, out| {
                    assert_eq!(cx.slots().default_text(), "plain body");
                    let err = cx.slots().default_marked().err().expect("plain-text error");
                    assert_eq!(err.kind, ErrorKind::Render);
                    assert!(
                        err.message.contains("plain-text slot is not trusted HTML"),
                        "{err}"
                    );
                    out.raw("ok")?;
                    Ok(PrefixComponentRender::Direct)
                },
            )
            .build();
    assert_eq!(plain_env.render("page", ValueMap::new())?, "ok");

    // Tight output/work budget rejects default_marked() before copying.
    let big_body = "x".repeat(4_096);
    let budget_env = Environment::builder(MemoryLoader::new().view(
        "page",
        format!("<x-probe-c><x-slot name=\"slot\">s</x-slot>{big_body}</x-probe-c>"),
    ))
    .component_prefix_with_options(
        "probe",
        PrefixComponentOptions::new().preserve_slots(true),
        |_, _, cx, _| {
            let _ = cx.slots().default_marked()?;
            Ok(PrefixComponentRender::Direct)
        },
    )
    .build();
    let tight_work = RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_work_limit(512)),
        ..RequestContext::default()
    };
    let err = budget_env
        .render_layers("page", [], &tight_work, None)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    Ok(())
}
