use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::File,
    io::{BufRead, BufReader},
    sync::{Arc, Mutex, PoisonError},
};

use serde_json::Value as Json;

use crate::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    extend::{MountSelection, StructuralInstrumentation, StructuralRender},
    lexer::ComponentFixtures,
    loader::MemoryLoader,
    region::Registration,
    value::{Value, ValueMap},
};

const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";

#[derive(serde::Deserialize, crate::Shape)]
struct Wp66Class {
    #[serde(default)]
    title: String,
    #[serde(default)]
    foo_bar: String,
}

#[crate::component("wp66-class")]
impl Wp66Class {
    fn render(
        &self,
        _cx: &crate::extend::ComponentContext<'_, '_>,
        _out: &mut crate::extend::Output,
    ) -> crate::error::Result<()> {
        let _ = (&self.title, &self.foo_bar);
        Ok(())
    }
}

struct Comparison {
    actual: crate::error::Result<String>,
    stock: crate::error::Result<String>,
    invariant: bool,
}

fn compare(source: &str) -> crate::error::Result<Comparison> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&calls);
    let limits = Limits {
        output: usize::MAX,
        iterations: usize::MAX,
        expansion: usize::MAX,
        ..Limits::default()
    };
    let mut loader = ComponentFixtures::new();
    for (name, text) in [
        ("page", source),
        ("partial", "@if(true) A @endif"),
        ("matrix-view", "P"),
        ("matrix-layout", ""),
        ("components.ab", ""),
        ("components.card", ""),
        ("components.wp66-class-view", ""),
        ("components.wp66-panel", "{{ title }}|{{ slot }}"),
    ] {
        loader.memory.insert(name, text);
    }
    let mut builder = Environment::builder(loader);
    for (prefix, directory) in ComponentFixtures::namespaces() {
        builder = builder.anonymous_component_namespace(directory, prefix);
    }
    let env = builder
        .components(
            crate::render::components::components()
                .filter(|component| component.name == "wp66-class"),
        )
        .options(Options {
            limits,
            ..Options::default()
        })
        .helper(
            "probe",
            Arc::new(move |_| {
                record
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push("probe");
                Ok(Value::string("outside"))
            }),
        )
        .condition("disk", |value: bool| value)?
        .authentication(Arc::new(|_| Ok(Value::Bool(false))))
        .authorization(Arc::new(|_| Ok(Value::Bool(false))))
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("probe", "1"))
                .markers(OPEN, CLOSE)
                .smart_keys(
                    MountSelection::default()
                        .directive("mount")
                        .observe_attribute("wire:key"),
                ),
        )?
        .build();
    let run = |markers, strip_for_conformance| {
        let data = ValueMap::from([
            ("a".into(), Value::Int(1)),
            ("b".into(), Value::Int(2)),
            ("rows".into(), Value::List(vec![Value::Int(1)])),
        ]);
        let mut flags = StructuralRender::new().markers(markers);
        if strip_for_conformance {
            flags = flags.strip_for_conformance();
        }
        let request = RequestContext {
            budget: Some(RenderBudget::new(limits).with_extension(flags)),
            environment: "production".into(),
            ..RequestContext::default()
        };
        let output = env
            .__adapter_prepare_response("page", [data], &request, None)
            .map(|response| {
                String::from_utf8(
                    crate::engine::__adapter_finalize_response(response).into_response_bytes(),
                )
                .unwrap_or_else(|error| panic!("Blade response is UTF-8: {error}"))
            });
        let trace = std::mem::take(&mut *calls.lock().unwrap_or_else(PoisonError::into_inner));
        (output, trace)
    };
    let (actual, actual_calls) = run(true, false);
    let (restored, restored_calls) = run(true, true);
    let (stock, stock_calls) = run(false, false);
    let equality = match (&restored, &stock) {
        (Ok(restored), Ok(stock)) => restored == stock,
        (Err(restored), Err(stock)) => format!("{restored:?}") == format!("{stock:?}"),
        _ => false,
    };
    let invariant = equality && actual_calls == stock_calls && restored_calls == stock_calls;
    if !invariant {
        println!(
            "INVARIANT {source:?} on={actual:?} restored={restored:?} off={stock:?} calls={actual_calls:?}/{stock_calls:?}"
        );
    }
    Ok(Comparison {
        actual,
        stock,
        invariant,
    })
}

#[test]
fn markers_strip_property() -> crate::error::Result<()> {
    for opener in ["@if(true)", "@if(false)"] {
        for body in [
            "X",
            "{{ probe() }}",
            "{{ missing }}",
            "@verbatim Z @endverbatim",
        ] {
            for suffix in ["", "\nZ", "\r\nZ", "\rZ", "@@Z (x)"] {
                for template in [
                    format!("<main>{opener}{body} @endif{suffix}</main>"),
                    format!("<main>{opener}{body}@endif| @endif{suffix}</main>"),
                    format!("<main>X{opener}{body}|{opener}Y @endif{suffix}</main>"),
                    format!(
                        "<main>@section('s'){opener}{body} @endif @endsection @yield('s'){suffix}</main>"
                    ),
                ] {
                    assert!(compare(&template)?.invariant, "{template}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn strip_preserves_authored_marker_comments() -> crate::error::Result<()> {
    for source in [
        "<p><!--oxblade-marker-lf--></p>",
        "<main>@include('partial')</main>",
        "<!--[if BLOCK]><![endif]--> <p><!--oxblade-marker-crlf--><!--[if ENDBLOCK]><![endif]--></p>",
        "@if(true) <!--[if BLOCK]><![endif]--> <!--oxblade-marker-cr--><!--[if ENDBLOCK]><![endif]--> @endif",
        "@if(true)X@endif| @endif\r{{-- --}}\nZ",
    ] {
        assert!(compare(source)?.invariant, "{source}");
    }
    Ok(())
}

#[test]
fn directive_arguments_follow_executed_boundaries() -> crate::error::Result<()> {
    for (source, expected) in [
        ("@json('@endif')", format!(r#""@endif"{CLOSE}"#)),
        (
            "@json{{-- T --}}('@endif')|",
            format!(r#""@endif"{CLOSE}|"#),
        ),
        (
            "@yield(/*{{-- @if(false) ) --}}*/'@endif', 'fallback')",
            format!("fallback{CLOSE}"),
        ),
        (
            "@yield('@verbatim @endif @endverbatim', 'ok')|",
            "ok|".to_owned(),
        ),
        (
            "@if(true)yes @endif{{-- @verbatim --}}X{{-- @endverbatim --}}|",
            format!("{OPEN}yes {CLOSE}|"),
        ),
        ("@yield('@endif','foo')", format!("foo{CLOSE}")),
        ("@once A @endonce('@if')", format!(" A {OPEN}")),
        ("@once('@endif') A @endonce", format!("{CLOSE} A ")),
        (
            "@once('k') A @endonce|@once('k') B @endonce('@if')",
            " A |".to_owned(),
        ),
        (
            "@if(false) A @elseif('@endif' == '@endif') B @endif",
            format!("{OPEN}{CLOSE} B {CLOSE}"),
        ),
        (
            "@if(true) A @elseif('@endif' == '@endif') B @endif",
            format!("{OPEN} A {CLOSE}"),
        ),
        (
            "@class(['@endif'])\nZ",
            format!(r#"class="@endif"{CLOSE}Z"#),
        ),
        (
            "@section('s') A @endsection('@endif')|@yield('s')",
            format!("{CLOSE}| A "),
        ),
    ] {
        let comparison = compare(&format!("<main>{source}</main>"))?;
        assert!(comparison.invariant, "{source}");
        assert_eq!(
            comparison.actual?,
            format!("<main>{expected}</main>"),
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn protected_blocks_preserve_native_argument_boundaries() -> crate::error::Result<()> {
    for (source, expected) in [
        (
            "@endif2@verbatim HELLO @endverbatim(x)",
            format!("@endif2{CLOSE} HELLO (x)"),
        ),
        (
            "@endif2@verbatim HELLO @endverbatim(true)x",
            format!("@endif2{CLOSE} HELLO (true)x"),
        ),
        ("@endif2{{-- HELLO --}}(x)", format!("@endif2(x){CLOSE}")),
        (
            "@endif2@code let _unused = 1; @endcode(x)",
            format!("@endif2{CLOSE}(x)"),
        ),
        (
            "@endif2{!! nl2br('HELLO') !!}(x)",
            format!("@endif2{CLOSE}HELLO(x)"),
        ),
    ] {
        let comparison = compare(&format!("<main>{source}</main>"))?;
        assert!(comparison.invariant, "{source}");
        assert_eq!(
            comparison.actual?,
            format!("<main>{expected}</main>"),
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn argument_beyond_pcre_limits_still_renders_markers() -> crate::error::Result<()> {
    let literal = format!("@unknown('{}@endif')", "x".repeat(32 * 1024));
    let comparison = compare(&format!("<main>{literal}|</main>"))?;
    assert!(comparison.invariant);
    assert_eq!(
        comparison.actual?,
        format!("<main>{literal}{CLOSE}|</main>")
    );
    Ok(())
}

#[test]
fn generated_component_head_is_an_execution_anchor() -> crate::error::Result<()> {
    for (source, expected) in [
        (r#"<x-ab title="x@if" />"#, OPEN.to_owned()),
        (r#"<x-ab title="x@if">slot</x-ab>"#, OPEN.to_owned()),
        (r#"<x-wp66-class title="x@if" />"#, OPEN.to_owned()),
        (r#"<x-wp66-class data-title="x@if" />"#, String::new()),
        (
            r#"@if(false)<x-ab title="x@if" />@endif"#,
            format!("{OPEN}{CLOSE}"),
        ),
    ] {
        let source = format!("<main>{source}</main>");
        let result = compare(&source)?;
        assert_eq!(result.stock?, "<main></main>");
        assert_eq!(
            result.actual?,
            format!("<main>{expected}</main>"),
            "{source}"
        );
        assert!(result.invariant);
    }
    Ok(())
}

#[test]
fn generated_slot_head_stays_inside_the_component_capture() -> crate::error::Result<()> {
    let source = r#"<main><x-wp66-panel><x-slot:title data-name="x@if">S</x-slot:title>|T</x-wp66-panel></main>"#;
    let result = compare(source)?;
    assert_eq!(result.stock?, "<main>S||T</main>");
    // The generated `@slot` opener sits inside `<x-wp66-panel>`'s default slot
    // capture (not hoisted before `S|`) and replays when `{{ slot }}` renders.
    assert_eq!(result.actual?, format!("<main>S|{OPEN}|T</main>"));
    assert!(result.invariant);
    Ok(())
}

#[test]
fn component_alias_uses_the_class_registry_before_aliases() -> crate::error::Result<()> {
    let source = r#"<main><x-wp66-alias data-title="x@if" /></main>"#;
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .components(
            crate::render::components::components()
                .filter(|component| component.name == "wp66-class"),
        )
        .alias_component("components.ab", "wp66-class")
        .alias_component("wp66-class", "wp66-alias")
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("probe", "1")).markers(OPEN, CLOSE),
        )?
        .build();
    let request = RequestContext {
        budget: Some(
            RenderBudget::new(Limits::default())
                .with_extension(StructuralRender::new().markers(true)),
        ),
        ..RequestContext::default()
    };
    let prepared = env.__adapter_prepare_response("page", [ValueMap::new()], &request, None)?;
    assert_eq!(
        crate::engine::__adapter_finalize_response(prepared).into_response_bytes(),
        b"<main></main>"
    );
    Ok(())
}

#[test]
#[ignore = "requires a batch recorded from Livewire 4.4.11"]
fn native_marker_batch() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::var("OXBLADE_NATIVE_MARKER_BATCH")?;
    let mut generated = 0;
    let mut compared = 0;
    let mut excluded = 0;
    let mut differences = 0;
    let mut invariant_failures = 0;
    let mut native_stock_errors = 0;
    let mut native_precompiler_errors = 0;
    let mut stock_mismatches = BTreeMap::<String, usize>::new();
    let mut eligible_stock_mismatches = BTreeMap::<String, usize>::new();
    let excluded_path = env::var("OXBLADE_NATIVE_MARKER_EXCLUSIONS")?;
    let exclusions = BufReader::new(File::open(excluded_path)?)
        .lines()
        .map(|line| -> Result<_, Box<dyn std::error::Error>> {
            let row: Json = serde_json::from_str(&line?)?;
            Ok((
                row["row"].as_u64().ok_or("row")?,
                row["rust"].as_str().ok_or("source")?.to_owned(),
            ))
        })
        .collect::<Result<HashMap<_, _>, _>>()?;
    for (index, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let row: Json = serde_json::from_str(&line?)?;
        let source = row["rust"].as_str().ok_or("source")?;
        let full = format!("<main>{source}</main>");
        let Comparison {
            actual,
            stock,
            invariant,
        } = compare(&full)?;
        generated += 1;
        invariant_failures += usize::from(!invariant);
        if row["native_precompiler_error"].is_string() {
            assert!(!exclusions.contains_key(&(index as u64)));
            native_precompiler_errors += 1;
            continue;
        }
        let family = row["class"].as_str().ok_or("family")?;
        let native_stock = row.get("stock").ok_or("missing native stock result")?;
        let full_render = row["full"].as_bool().unwrap_or(false);
        let recorded = |html: &str| {
            if full_render {
                html.to_owned()
            } else {
                format!("<main>{html}</main>")
            }
        };
        let stock_matches = native_stock
            .as_str()
            .is_some_and(|html| matches!(&stock, Ok(stock) if stock == &recorded(html)));
        // The executable argument matrix supplies portable pairs. An invalid
        // fixture or stock mismatch must not silently reduce its coverage.
        if full_render {
            assert!(
                stock_matches,
                "argument fixture {family} {source:?}: native stock={native_stock}, rust={stock:?}"
            );
        }
        if native_stock.is_null() {
            native_stock_errors += 1;
        } else if !stock_matches {
            *stock_mismatches.entry(family.into()).or_default() += 1;
        }
        if let Some(excluded_source) = exclusions.get(&(index as u64)) {
            assert_eq!(source, excluded_source, "source mismatch at row {index}");
            excluded += 1;
            continue;
        }
        assert!(
            !native_stock.is_null(),
            "eligible row {index} has no native stock bytes"
        );
        if !stock_matches {
            *eligible_stock_mismatches.entry(family.into()).or_default() += 1;
            continue;
        }
        let expected = row["native"].as_str().map(recorded);
        compared += 1;
        if !matches!((&actual, &expected), (Ok(actual), Some(expected)) if actual == expected) {
            differences += 1;
            if differences <= 40 {
                println!(
                    "DIFF {} {source:?} native={:?} rust={actual:?}",
                    row["class"], row["native"]
                );
            }
        }
    }
    assert_eq!(excluded, exclusions.len());
    let eligible = generated - excluded - native_precompiler_errors;
    println!(
        "generated={generated} eligible={eligible} compared={compared} excluded={excluded} differences={differences}"
    );
    println!("native stock errors (token-excluded): {native_stock_errors}");
    println!("native precompiler errors (outside parity): {native_precompiler_errors}");
    println!("stock mismatches: {stock_mismatches:?}");
    println!("eligible stock mismatches: {eligible_stock_mismatches:?}");
    println!("invariant_failures={invariant_failures}");
    assert_eq!(invariant_failures, 0);
    assert_eq!(differences, 0);
    Ok(())
}
