#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use oxblade::{
    Shape,
    compile::Program,
    engine::{Environment, Limits, RenderBudget, RenderState, RequestContext},
    error::{ErrorKind, Result},
    loader::{CompileConfig, Loader, MemoryLoader, Source, missing_view},
    region::{Region, RegionEntry, RegionMode, RegionSelection, RegionState, Registration},
    span::{FileId, SourceMap},
    value::{Value, ValueMap},
};
use serde::Serialize;

const REG: Registration = Registration::new("fixture.part", "1");

#[test]
fn region_names_cannot_collide_with_other_directives_in_either_order() {
    let builder = || Environment::builder(MemoryLoader::new());
    let region = |name, on_open| {
        if on_open {
            (name, "endpart")
        } else {
            ("part", name)
        }
    };
    for on_open in [false, true] {
        for name in ["visible", "unlessvisible", "elsevisible", "endvisible"] {
            let (open, close) = region(name, on_open);
            assert_eq!(
                builder()
                    .condition("visible", || true)
                    .unwrap()
                    .region_fn(open, close, REG, passthrough)
                    .err()
                    .unwrap()
                    .kind,
                ErrorKind::Compile,
            );
            assert_eq!(
                builder()
                    .region_fn(open, close, REG, passthrough)
                    .unwrap()
                    .condition_helper("visible")
                    .err()
                    .unwrap()
                    .kind,
                ErrorKind::Compile,
            );
        }
        for name in ["opener", "closer"] {
            let (open, close) = region(name, on_open);
            assert!(
                builder()
                    .block_directive_fn("opener", "closer", |_, _, _, _| Ok(()))
                    .unwrap()
                    .region_fn(open, close, REG, passthrough)
                    .is_err()
            );
            assert!(
                builder()
                    .region_fn(open, close, REG, passthrough)
                    .unwrap()
                    .block_directive_fn("opener", "closer", |_, _, _, _| Ok(()))
                    .is_err()
            );
        }
        let (open, close) = region("badge", on_open);
        assert!(
            builder()
                .directive_helper("badge", true)
                .unwrap()
                .region_fn(open, close, REG, passthrough)
                .is_err()
        );
        assert!(
            builder()
                .region_fn(open, close, REG, passthrough)
                .unwrap()
                .directive_helper("badge", true)
                .is_err()
        );
    }
    assert!(
        builder()
            .region_fn("part", "part", REG, passthrough)
            .is_err()
    );
    assert!(
        builder()
            .region_fn("part", "ENDIF", REG, passthrough)
            .is_err()
    );
}

#[test]
fn lazy_block_and_region_names_collide_in_both_registration_orders() {
    let builder = || Environment::builder(MemoryLoader::new());
    for block_name in ["lazy", "endlazy"] {
        for (open, close) in [(block_name, "endpart"), ("part", block_name)] {
            let block_first = builder()
                .block_directive_fn_lazy("lazy", "endlazy", |_, _, _, _| Ok(()))
                .unwrap()
                .region_fn(open, close, REG, passthrough);
            let region_first = builder()
                .region_fn(open, close, REG, passthrough)
                .unwrap()
                .block_directive_fn_lazy("lazy", "endlazy", |_, _, _, _| Ok(()));
            for result in [block_first, region_first] {
                let error = result.err().unwrap();
                assert_eq!(error.kind, ErrorKind::Compile);
                assert!(error.message.contains(&format!("@{block_name}")), "{error}");
            }
        }
    }
}

#[test]
fn lazy_block_renders_in_a_standalone_region() {
    let selection = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&selection);
    let source = "<main>@part()@lazy(value){{ value }}@endlazy
@endpart</main>";
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .region_view("page")
        .region_fn("part", "endpart", REG, move |region| {
            let value = if region.mode() == RegionMode::Inline {
                *saved.lock().unwrap() = region.selection().cloned();
                "inline"
            } else {
                "standalone"
            };
            let capture = region.render_body(scope("value", value), |body| {
                body.set_body_state(RegionState::new(value));
                Ok(())
            })?;
            region.out().write_body(capture)
        })
        .unwrap()
        .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, cx| {
            assert!(cx.request().budget.is_some());
            assert_eq!(
                cx.region_state()
                    .and_then(RegionState::get::<&str>)
                    .copied(),
                Some(args.string(0)?)
            );
            out.raw("[")?;
            out.raw(body.render()?.as_str())?;
            out.raw("]")
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "<main>[inline]</main>"
    );
    let selection = selection.lock().unwrap().take().unwrap();
    assert_eq!(
        env.render_region(
            &selection,
            &RegionState::default(),
            &RequestContext::default(),
        )
        .unwrap(),
        "[standalone]"
    );
}

#[test]
fn skipping_a_lazy_body_skips_nested_region_entry_and_opener() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let entries = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&entries);
    let openers = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&openers);
    let source = "@lazy(show)@part(probe())<inner/>@endpart
@endlazy";
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .helper(
            "probe",
            Arc::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Value::Int(42))
            }),
        )
        .region_fn("part", "endpart", REG, move |region| {
            count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(region.eval_caller_args()?.args().integer(0)?, 42);
            passthrough(region)
        })
        .unwrap()
        .block_directive_fn_lazy("lazy", "endlazy", |args, body, out, cx| {
            assert!(cx.request().budget.is_some());
            if matches!(args.get(0)?, Value::Bool(true)) {
                out.raw(body.render()?.as_str())
            } else {
                out.raw("hit")
            }
        })
        .unwrap()
        .build();
    let data = |show| [("show".into(), Value::Bool(show))].into_iter().collect();
    assert_eq!(env.render("page", data(false)).unwrap(), "hit");
    assert_eq!(entries.load(Ordering::SeqCst), 0);
    assert_eq!(openers.load(Ordering::SeqCst), 0);
    assert_eq!(env.render("page", data(true)).unwrap(), "<inner/>");
    assert_eq!(entries.load(Ordering::SeqCst), 1);
    assert_eq!(openers.load(Ordering::SeqCst), 1);
}

fn passthrough(region: &mut Region<'_, '_>) -> Result<()> {
    let capture = region.render_body_plain(ValueMap::new())?;
    region.out().write_body(capture)
}

fn scope<'a>(name: &str, value: &'a str) -> ValueMap<'a> {
    [(name.into(), Value::string(value))].into_iter().collect()
}

#[derive(Clone, Debug)]
struct PackageRequest(&'static str);

#[derive(Shape, Serialize)]
struct HookData {}

#[test]
fn cold_entry_uses_only_the_body_scope_and_host_request() {
    const PAGE: &str = concat!(
        "@use(package::greet as welcome)\n",
        "@let(caller_only = 'private')\n",
        "[{{ welcome(arg) }}:@part(arg)\r\n",
        "  {{ caller_only ?? 'missing' }}|@isset(caller_only){{ 'bad' }}@endisset\n",
        "{{ shared }}|{{ welcome(arg) }}|@context('id'){{ value }}@endcontext|",
        "@include('child')\n@endpart]",
    );
    let build = |text| {
        let selection = Arc::new(Mutex::new(None));
        let saved = Arc::clone(&selection);
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", text)
                .view("child", "@packageInfo"),
        )
        .region_view("page")
        .helper(
            "package::greet",
            Arc::new(|values| Ok(Value::string(format!("hello {}", values[0].display()?)))),
        )
        .creator(["child"], |view| {
            assert_eq!(
                view.request().extension::<PackageRequest>().unwrap().0,
                "request"
            );
            HookData {}
        })
        .directive_fn("packageInfo", |_, out, cx| {
            assert_eq!(
                cx.request().extension::<PackageRequest>().unwrap().0,
                "request"
            );
            out.raw(
                cx.region_state()
                    .and_then(RegionState::get::<String>)
                    .unwrap(),
            )
        })
        .unwrap()
        .region_fn("part", "endpart", REG, move |region| {
            assert_eq!(
                region.request().extension::<PackageRequest>().unwrap().0,
                "request"
            );
            match region.mode() {
                RegionMode::Inline => {
                    assert_eq!(region.eval_caller_args()?.args().string(0)?, "outer");
                    *saved.lock().unwrap() = region.selection().cloned();
                }
                RegionMode::Standalone => {
                    assert!(region.eval_caller_args().is_err());
                    assert_eq!(region.state().get::<String>().unwrap(), "mounted");
                }
                _ => unreachable!(),
            }
            let mut data = scope("arg", "inner");
            data.extend(scope("shared", "shared"));
            let capture = region.render_body(data, |body| {
                assert!(body.get("caller_only").is_none());
                assert_eq!(body.eval_opener()?.args().string(0)?, "inner");
                body.overlay(scope("arg", "overlay"))?;
                body.set_body_state(RegionState::new("effective".to_owned()));
                Ok(())
            })?;
            region.out().write_body(capture)
        })
        .unwrap()
        .build();
        (env, selection)
    };
    let request = RequestContext {
        context: scope("id", "42"),
        budget: Some(
            RenderBudget::new(Limits::default()).with_extension(PackageRequest("request")),
        ),
        ..Default::default()
    };
    let (warm, selected) = build(PAGE);
    assert_eq!(
        warm.render_layers("page", [scope("arg", "outer")], &request, None)
            .unwrap(),
        "[hello outer:missing|shared|hello overlay|42|effective]",
    );
    let selected = selected.lock().unwrap().take().unwrap();
    assert_eq!(selected.kind(), "part");
    assert_eq!(selected.entry(), 1);
    let mounted = RegionState::new("mounted".to_owned());
    let (cold, _) = build(PAGE);
    assert_eq!(
        cold.render_region(&selected, &mounted, &request).unwrap(),
        "missing|shared|hello overlay|42|effective",
    );
    let (edited, _) = build("@part(){{ 'different' }}@endpart");
    assert_eq!(
        edited
            .render_region(&selected, &mounted, &request)
            .unwrap_err()
            .kind,
        ErrorKind::Load
    );
    let updated = Environment::builder(MemoryLoader::new().view("page", PAGE))
        .region_view("page")
        .region_fn(
            "part",
            "endpart",
            Registration::new(REG.id(), "2"),
            passthrough,
        )
        .unwrap()
        .build();
    assert_eq!(
        updated
            .render_region(&selected, &mounted, &request)
            .unwrap_err()
            .kind,
        ErrorKind::Load,
    );
}

#[test]
fn lexes_only_registered_pairs_and_rejects_malformed_or_cross_region_flow() {
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .build();
    let source = "{{-- @part() --}}@verbatim @part() @endpart @endverbatim @@part() @part(){{ 'ok' }}@endpart";
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "@part() @endpart  @part() ok"
    );
    assert_eq!(
        Environment::builder(MemoryLoader::new())
            .build()
            .render_str("@part(){{ 'ok' }}@endpart", ValueMap::new())
            .unwrap(),
        "@part()ok@endpart"
    );
    for template in [
        "@part()open",
        "@endpart",
        "@part(){{ 'closed' }}@endpart('bad')",
        "@part()@if(true){{ 'x' }}@endpart @endif",
    ] {
        assert_eq!(
            env.render_str(template, ValueMap::new()).unwrap_err().kind,
            ErrorKind::Parse,
            "{template}"
        );
    }
    for template in [
        "@foreach(n in [1])@part()@break()@endpart @endforeach",
        "@part()@foreach(n in [1])@continue(2) @endforeach @endpart",
        "@part()@code break; @endcode @endpart",
    ] {
        assert_eq!(
            env.render_str(template, ValueMap::new()).unwrap_err().kind,
            ErrorKind::Compile,
            "{template}"
        );
    }
    assert_eq!(
        env.render_str(
            "@part()@foreach(n in [1, 2]){{ n }}@break @endforeach @endpart",
            ValueMap::new()
        )
        .unwrap()
        .trim_end(),
        "1",
    );
}

#[test]
fn nested_entries_share_once_stacks_and_state_and_keep_the_slot_defining_view() {
    let selections = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&selections);
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                concat!(
                    "@push('scripts'){{ 'P' }}@endpush\n",
                    "@once('outer'){{ 'O' }}@endonce\n",
                    "<x-card><x-slot:title>@part('outer')",
                    "@once('outer'){{ 'C' }}@endonce\n",
                    "@push('scripts'){{ 'S' }}@endpush\n",
                    "@part('inner')@paint()@endpart\n",
                    "@endpart</x-slot:title></x-card>",
                    "[@stack('scripts')]",
                ),
            )
            .view("components.card", "<h1>{{ title }}</h1>"),
    )
    .region_view("page")
    .directive_fn("paint", |_, out, cx| {
        out.raw(
            cx.region_state()
                .and_then(RegionState::get::<&str>)
                .copied()
                .unwrap_or("empty"),
        )
    })
    .unwrap()
    .region_fn("part", "endpart", REG, move |region| {
        if region.mode() == RegionMode::Inline {
            record
                .lock()
                .unwrap()
                .push(region.selection().unwrap().clone());
        }
        let capture = region.render_body(ValueMap::new(), |body| {
            if body.eval_opener()?.args().string(0)? == "outer" {
                body.set_body_state(RegionState::new("nested"));
            }
            Ok(())
        })?;
        region.out().write_body(capture)
    })
    .unwrap()
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "O<h1>nested</h1>[PS]"
    );
    let saved = selections.lock().unwrap().clone();
    assert_eq!(
        saved.iter().map(RegionSelection::entry).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(saved[0].view(), saved[1].view());
    for _ in 0..2 {
        assert_eq!(
            env.render_region(
                &saved[0],
                &RegionState::new("external"),
                &RequestContext::default()
            )
            .unwrap()
            .trim_end(),
            "Cnested",
        );
        assert_eq!(
            env.render_region(
                &saved[1],
                &RegionState::new("target"),
                &RequestContext::default()
            )
            .unwrap()
            .trim_end(),
            "target",
        );
    }
}

#[test]
fn generated_and_anonymous_sources_need_real_catalogue_keys() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("<inline>", "@part(){{ 'loader' }}@endpart")
            .view("page", "<x-card />")
            .view("components.card", "@part(){{ 'card' }}@endpart"),
    )
    .region_view("<inline>")
    .region_view("components.card")
    .alias_component("components.card", "card")
    .region_fn("part", "endpart", REG, |region| {
        if region.selection().is_none() {
            region.out().raw("unkeyed:")?;
        }
        passthrough(region)
    })
    .unwrap()
    .build();
    assert_eq!(
        env.render_str("@part(){{ 'string' }}@endpart", ValueMap::new())
            .unwrap(),
        "unkeyed:string"
    );
    assert_eq!(env.render("<inline>", ValueMap::new()).unwrap(), "loader");
    assert_eq!(env.render("page", ValueMap::new()).unwrap(), "card");
}

#[test]
fn captures_unwind_errors_and_charge_skips_writes_and_rewrites() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@part('try')@part('fail'){{ missing }}@endpart @endpart",
            )
            .view("output", "@part('repeat'){{ '123' }}@endpart")
            .view("skip", "@skipPart(){{ missing }}@endSkipPart")
            .view("after", "ok"),
    )
    .region_fn("part", "endpart", REG, |region| {
        let mode = region.eval_caller_args()?.args().string(0)?.to_owned();
        match mode.as_str() {
            "try" => {
                let err = match region.render_body_plain(ValueMap::new()) {
                    Ok(_) => panic!("missing binding should fail"),
                    Err(err) => err,
                };
                assert_eq!(
                    err.chain
                        .iter()
                        .map(|frame| frame.name.as_str())
                        .collect::<Vec<_>>(),
                    ["page", "@part", "@part"]
                );
                region.out().raw("caught")
            }
            "skip" => Ok(()),
            "repeat" => {
                let body = region.render_body_plain(ValueMap::new())?;
                region.out().raw(body.html().as_str())?;
                region.out().write_body(body)
            }
            _ => passthrough(region),
        }
    })
    .unwrap()
    .region_fn("skipPart", "endSkipPart", REG, |_| Ok(()))
    .unwrap()
    .build();
    let request = |output, depth| RequestContext {
        budget: Some(RenderBudget::new(Limits {
            output,
            depth,
            ..Limits::default()
        })),
        ..Default::default()
    };
    let budget = request(8, 3);
    assert_eq!(
        env.render_layers("page", [], &budget, None).unwrap(),
        "caught"
    );
    assert_eq!(env.render_layers("after", [], &budget, None).unwrap(), "ok");
    assert_eq!(budget.budget.unwrap().remaining_output(), 0);
    assert_eq!(
        env.render_layers("output", [], &request(6, 2), None)
            .unwrap(),
        "123123"
    );
    assert_eq!(
        env.render_layers("output", [], &request(5, 2), None)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    assert_eq!(
        env.render_layers("skip", [], &request(0, 1), None)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    assert_eq!(
        env.render_layers("skip", [], &request(0, 2), None).unwrap(),
        ""
    );
}

type CacheKey = (String, Arc<str>, FileId, CompileConfig);

#[derive(Clone, Default)]
struct CachedLoader {
    views: Rc<RefCell<HashMap<String, &'static str>>>,
    opens: Rc<Cell<usize>>,
    legacy: Rc<RefCell<Vec<(String, FileId)>>>,
    compiled: Rc<RefCell<HashMap<CacheKey, Arc<Program>>>>,
}

impl Loader for CachedLoader {
    fn load(&self, name: &str) -> Result<Source> {
        self.opens.set(self.opens.get() + 1);
        self.views
            .borrow()
            .get(name)
            .map(|&text| Source::new("diagnostic.blade.html", text))
            .ok_or_else(|| missing_view(name))
    }

    fn compile(
        &self,
        source: &Source,
        file: FileId,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        self.legacy.borrow_mut().push((source.name.clone(), file));
        compile().map(Arc::new)
    }
    fn compile_with_config(
        &self,
        source: &Source,
        file: FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        if config.is_default() {
            return self.compile(source, file, compile);
        }
        let key = (
            source.name.clone(),
            Arc::clone(&source.text),
            file,
            config.clone(),
        );
        if let Some(program) = self.compiled.borrow().get(&key) {
            return Ok(Arc::clone(program));
        }
        let program = Arc::new(compile()?);
        self.compiled.borrow_mut().insert(key, Arc::clone(&program));
        Ok(program)
    }
}

#[test]
fn region_cache_is_shared_across_environments_and_the_precompile_path() {
    let loader = CachedLoader::default();
    loader
        .views
        .borrow_mut()
        .insert("test".into(), "@part(){{ 'ok' }}@endpart");
    let plain = Environment::builder(loader.clone()).build();
    assert!(plain.compile_views(["test"]).is_empty());
    assert_eq!(
        plain.render("test", ValueMap::new()).unwrap(),
        "@part()ok@endpart"
    );
    let legacy_calls = [
        ("diagnostic.blade.html".into(), FileId(0)),
        ("diagnostic.blade.html".into(), FileId(0)),
    ];
    assert_eq!(*loader.legacy.borrow(), legacy_calls);

    let source = loader.load("test").unwrap();
    let precompile = Environment::builder(loader.clone())
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .build();
    assert!(precompile.compile_views(["test"]).is_empty());
    let compiled = precompile
        .compile_source(&source, &mut SourceMap::new())
        .unwrap();

    let render = Environment::builder(loader.clone())
        .region_fn("part", "endpart", REG, |region| {
            region.out().raw("new callback:")?;
            passthrough(region)
        })
        .unwrap()
        .build();
    assert_eq!(
        render.render("test", ValueMap::new()).unwrap(),
        "new callback:ok"
    );
    let reused = render
        .compile_source(&source, &mut SourceMap::new())
        .unwrap();
    assert!(Arc::ptr_eq(&compiled, &reused));
    assert_eq!(loader.compiled.borrow().len(), 1);
    assert_eq!(*loader.legacy.borrow(), legacy_calls);

    let mut second_file = SourceMap::new();
    second_file.add("preceding", "file");
    let other = render.compile_source(&source, &mut second_file).unwrap();
    assert_eq!(other.template().span.file, FileId(1));
    assert!(!Arc::ptr_eq(&compiled, &other));
}

#[test]
fn shared_cache_key_includes_each_registration_field_and_only_effective_pairs() {
    let loader = CachedLoader::default();
    loader
        .views
        .borrow_mut()
        .insert("test".into(), "<p>Same bytes</p>");
    for (open, close, reg) in [
        ("part", "endpart", REG),
        ("part", "endpart", REG.allow_early_completion()),
        (
            "part",
            "endpart",
            Registration::new("fixture.other", REG.version()),
        ),
        ("part", "endpart", Registration::new(REG.id(), "2")),
        ("other", "endpart", REG),
        ("part", "endother", REG),
    ] {
        let env = Environment::builder(loader.clone())
            .region_fn(open, close, reg, passthrough)
            .unwrap()
            .build();
        assert!(env.compile_views(["test"]).is_empty());
        assert_eq!(
            env.render("test", ValueMap::new()).unwrap(),
            "<p>Same bytes</p>"
        );
    }
    assert_eq!(loader.compiled.borrow().len(), 6);
    let replaced = Environment::builder(loader.clone())
        .region_fn("part", "endother", REG, passthrough)
        .unwrap()
        .region_fn("other", "endpart", REG, passthrough)
        .unwrap()
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .build();
    assert_eq!(
        replaced.render("test", ValueMap::new()).unwrap(),
        "<p>Same bytes</p>"
    );
    assert_eq!(loader.compiled.borrow().len(), 6);
}

#[test]
fn transformed_programs_have_distinct_revisions_for_identical_text_with_different_maps() {
    let loader = CachedLoader::default();
    loader
        .views
        .borrow_mut()
        .insert("test".into(), "@first|@second");
    let selections = Arc::new(Mutex::new(Vec::new()));
    let identity = oxblade::region::RegionIdentity::new();
    let build = |first, second| {
        let saved = Arc::clone(&selections);
        Environment::builder(loader.clone())
            .region_identity(identity)
            .directive("first", first)
            .unwrap()
            .directive("second", second)
            .unwrap()
            .region_view("test")
            .region_fn("part", "endpart", REG, move |region| {
                if region.mode() == RegionMode::Inline {
                    saved
                        .lock()
                        .unwrap()
                        .push(region.selection().unwrap().clone());
                }
                passthrough(region)
            })
            .unwrap()
            .build()
    };
    let left = build("\n@part(){{ 'X' }}@endpart", "");
    let right = build("", "@part(){{ 'X' }}@endpart\n");
    let source = loader.load("test").unwrap();
    let mut left_map = SourceMap::new();
    let mut right_map = SourceMap::new();
    let compiled = left.compile_source(&source, &mut left_map).unwrap();
    right.compile_source(&source, &mut right_map).unwrap();
    assert_eq!(left_map.source(FileId(0)), right_map.source(FileId(0)));
    assert_eq!(left.render("test", ValueMap::new()).unwrap(), "X|");
    assert_eq!(right.render("test", ValueMap::new()).unwrap(), "|X");
    let reused = left.compile_source(&source, &mut SourceMap::new()).unwrap();
    assert!(Arc::ptr_eq(&compiled, &reused));

    let selected = selections.lock().unwrap();
    assert_ne!(selected[0], selected[1]);
    assert_eq!(
        right
            .render_region(
                &selected[0],
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap_err()
            .kind,
        ErrorKind::Load,
    );
    assert!(loader.legacy.borrow().is_empty());
}

#[test]
fn standalone_precharges_before_open_and_finalizes_its_own_layout() {
    let loader = CachedLoader::default();
    loader.views.borrow_mut().extend([
        (
            "page".into(),
            "@part()\n @section('main', 'B')@extends('layout')@endpart",
        ),
        ("layout".into(), "<main>@yield('main')</main>"),
    ]);
    let saved = Arc::new(Mutex::new(None));
    let out = Arc::clone(&saved);
    let env = Environment::builder(loader.clone())
        .region_view("page")
        .region_fn("part", "endpart", REG, move |region| {
            if region.mode() == RegionMode::Inline {
                *out.lock().unwrap() = region.selection().cloned();
            }
            passthrough(region)
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "<main>B</main>"
    );
    let selection = saved.lock().unwrap().clone().unwrap();
    let before = loader.opens.get();
    let request = RequestContext {
        budget: Some(RenderBudget::new(Limits {
            expansion: 0,
            ..Limits::default()
        })),
        ..Default::default()
    };
    assert_eq!(
        env.render_region(&selection, &RegionState::default(), &request)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    assert_eq!(loader.opens.get(), before);
    let exactly_two = RequestContext {
        budget: Some(RenderBudget::new(Limits {
            depth: 2,
            ..Limits::default()
        })),
        ..Default::default()
    };
    assert_eq!(
        env.render_region(&selection, &RegionState::default(), &exactly_two)
            .unwrap(),
        "<main>B</main>"
    );
}

#[test]
fn generated_region_errors_point_to_the_transform_call_and_keep_region_frames() {
    let env = Environment::builder(MemoryLoader::new().view("page", "first\n @generate"))
        .directive("generate", "@part()\n{{ missing }}@endpart")
        .unwrap()
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .build();
    let err = env.render("page", ValueMap::new()).unwrap_err();
    assert!(err.message.contains("page:2:2"), "{err:?}");
    assert_eq!(err.chain.last().unwrap().name, "@part");
}

#[test]
fn saved_selection_rejects_changed_closer_and_compile_config() {
    const TEXT: &str = "@part()<b>first</b>@endpart\n<b>second</b>@finish";
    let saved = Arc::new(Mutex::new(None));
    let record = Arc::clone(&saved);
    let identity = oxblade::region::RegionIdentity::new();
    let build = || {
        Environment::builder(MemoryLoader::new().view("page", TEXT))
            .region_identity(identity)
            .region_view("page")
    };
    let warm = build()
        .region_fn("part", "endpart", REG, move |region| {
            *record.lock().unwrap() = region.selection().cloned();
            passthrough(region)
        })
        .unwrap()
        .build();
    warm.render("page", ValueMap::new()).unwrap();
    let selection = saved.lock().unwrap().take().unwrap();
    let moved = build()
        .region_fn("part", "finish", REG, passthrough)
        .unwrap()
        .build();
    assert_eq!(
        moved.render("page", ValueMap::new()).unwrap(),
        "<b>first</b>@endpart\n<b>second</b>"
    );
    let unrelated = build()
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .condition("unused_condition", || true)
        .unwrap()
        .build();
    let completable = build()
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .build();
    for env in [moved, unrelated, completable] {
        assert_eq!(
            env.render_region(
                &selection,
                &RegionState::default(),
                &RequestContext::default()
            )
            .unwrap_err()
            .kind,
            ErrorKind::Load
        );
    }
}

#[test]
fn opaque_anonymous_lookup_cannot_relabel_an_equal_catalogued_source() {
    let loader = CachedLoader::default();
    loader.views.borrow_mut().extend([
        ("page".into(), "<x-card />"),
        ("components.card".into(), "@part()<b>same</b>@endpart"),
        ("components.card.index".into(), "@part()<b>same</b>@endpart"),
    ]);
    let build = || {
        Environment::builder(loader.clone())
            .region_view("components.card.index")
            .region_fn("part", "endpart", REG, |region| {
                let prefix = if region.selection().is_some() {
                    "selected:"
                } else {
                    "opaque:"
                };
                region.out().raw(prefix)?;
                passthrough(region)
            })
            .unwrap()
    };
    assert_eq!(
        build().build().render("page", ValueMap::new()).unwrap(),
        "opaque:<b>same</b>"
    );
    assert_eq!(
        build()
            .alias_component("components.card.index", "card")
            .build()
            .render("page", ValueMap::new())
            .unwrap(),
        "selected:<b>same</b>"
    );
}

#[test]
fn region_cache_distinguishes_ordinary_directives_newlines_and_conditions() {
    let loader = CachedLoader::default();
    loader
        .views
        .borrow_mut()
        .insert("test".into(), "[@badge()\n@visible()<b>yes</b>@endvisible]");
    let build = || {
        Environment::builder(loader.clone())
            .region_fn("part", "endpart", REG, passthrough)
            .unwrap()
    };
    assert_eq!(
        build().build().render("test", ValueMap::new()).unwrap(),
        "[@badge()\n@visible()<b>yes</b>@endvisible]"
    );
    assert_eq!(
        build()
            .directive_fn("badge", |_, out, _| out.raw("A"))
            .unwrap()
            .build()
            .render("test", ValueMap::new())
            .unwrap(),
        "[A@visible()<b>yes</b>@endvisible]"
    );
    assert_eq!(
        build()
            .directive_helper("badge", false)
            .unwrap()
            .helper("badge", Arc::new(|_| Ok(Value::string("A"))))
            .build()
            .render("test", ValueMap::new())
            .unwrap(),
        "[A\n@visible()<b>yes</b>@endvisible]"
    );
    assert_eq!(
        build()
            .condition("visible", || true)
            .unwrap()
            .build()
            .render("test", ValueMap::new())
            .unwrap(),
        "[@badge()\n<b>yes</b>]"
    );
    assert_eq!(loader.compiled.borrow().len(), 4);
}

#[test]
fn empty_repeated_bodies_charge_before_running_the_prologue() {
    let prologues = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&prologues);
    let env = Environment::builder(MemoryLoader::new().view("page", "@part()@endpart"))
        .region_fn("part", "endpart", REG, move |region| {
            for _ in 0..3 {
                region.render_body(ValueMap::new(), |_| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                })?;
            }
            Ok(())
        })
        .unwrap()
        .build();
    let request = RequestContext {
        budget: Some(RenderBudget::new(Limits {
            expansion: 2,
            output: 0,
            ..Limits::default()
        })),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request, None)
            .unwrap_err()
            .kind,
        ErrorKind::Limit
    );
    assert_eq!(prologues.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[test]
fn checker_defers_region_opener_scope_but_checks_the_declared_body() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, Resolver, Scope},
        shape::{TypeDesc, TypeRegistry},
    };
    struct PackageScope(Scope);
    impl Resolver for PackageScope {
        fn include(&self, _: &str) -> Option<&Template> {
            None
        }
        fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
            None
        }
        fn region_scope(&self, _: &str) -> Option<&Scope> {
            Some(&self.0)
        }
    }
    let packages = PackageScope(Scope::from([("title".into(), TypeDesc::String)]));
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG, |region| {
            let captured = region.render_body(scope("title", "body title"), |prologue| {
                assert_eq!(prologue.eval_opener()?.args().string(0)?, "body title");
                Ok(())
            })?;
            region.out().write_body(captured)
        })
        .unwrap()
        .build();
    let text = "@part(title: title){{ title }}@endpart";
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("page", text), &mut sources)
        .unwrap();
    assert!(parsed.errors.is_empty());
    let types = TypeRegistry::default();
    let report = Checker::new(&types, &sources, &packages).check(&parsed.template, &Scope::new());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|issue| issue.code == "region-opener")
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|issue| issue.kind == oxblade::check::DiagnosticKind::Error)
    );
    assert_eq!(env.render_str(text, ValueMap::new()).unwrap(), "body title");
}

#[test]
fn optimized_layout_counts_entry_depth_with_or_without_unused_region() {
    for (depth, expected) in [
        (1, Err(ErrorKind::Limit)),
        (2, Ok("fallback")),
        (3, Ok("leaf")),
    ] {
        let render = |page, register_region| {
            let leaf = Environment::builder(MemoryLoader::new().view("leaf", "leaf")).build();
            let builder = Environment::builder(
                MemoryLoader::new()
                    .view("page", page)
                    .view("layout", "@widget()@endwidget"),
            )
            .options(oxblade::engine::Options {
                limits: Limits {
                    depth,
                    ..Limits::default()
                },
                ..Default::default()
            })
            // A lazy callback inherits the budget even on the optimized entry path.
            .block_directive_fn_lazy("widget", "endwidget", move |_, _, out, cx| {
                match leaf.render_layers("leaf", [], cx.request(), None) {
                    Ok(html) => out.raw(&html),
                    Err(error) if error.kind == ErrorKind::Limit => out.raw("fallback"),
                    Err(error) => Err(error),
                }
            })
            .unwrap();
            let builder = if register_region {
                builder
                    .region_fn("unused", "endunused", REG, |_| {
                        panic!("unused region invoked")
                    })
                    .unwrap()
            } else {
                builder
            };
            builder
                .build()
                .render("page", ValueMap::new())
                .map_err(|error| error.kind)
        };
        for (path, page) in [
            ("optimized", "@extends('layout')"),
            // A local binding forces the general renderer without changing the output.
            ("general", "@let(unused = true)@extends('layout')"),
        ] {
            for register_region in [false, true] {
                let result = render(page, register_region);
                assert_eq!(
                    result.as_deref().map_err(Clone::clone),
                    expected,
                    "{path} path at depth {depth}, region registered: {register_region}",
                );
            }
        }
    }
}

#[test]
fn default_callback_requests_share_limits_with_nested_standalone_entry() {
    let saved = Arc::new(Mutex::new(None));
    let record = Arc::clone(&saved);
    let inner =
        Environment::builder(MemoryLoader::new().view("inner", "@part()<b>inner</b>@endpart"))
            .region_view("inner")
            .region_fn("part", "endpart", REG, move |region| {
                if region.mode() == RegionMode::Inline {
                    *record.lock().unwrap() = region.selection().cloned();
                }
                passthrough(region)
            })
            .unwrap()
            .build();
    inner.render("inner", ValueMap::new()).unwrap();
    let selection = saved.lock().unwrap().take().unwrap();
    let outer =
        Environment::builder(MemoryLoader::new().view("page", "@part()@check_budget()@endpart"))
            .options(oxblade::engine::Options {
                limits: Limits {
                    depth: 2,
                    ..Limits::default()
                },
                ..Default::default()
            })
            .creator(["page"], |view| {
                assert!(view.request().budget.is_some());
                HookData {}
            })
            .directive_fn("check_budget", |_, _, cx| {
                assert_eq!(
                    cx.request().budget.as_ref().unwrap().remaining_expansion(),
                    Limits::default().expansion - 2
                );
                Ok(())
            })
            .unwrap()
            .region_fn("part", "endpart", REG, move |region| {
                let error = inner
                    .render_region(&selection, &RegionState::default(), region.request())
                    .unwrap_err();
                assert_eq!(error.kind, ErrorKind::Limit);
                passthrough(region)
            })
            .unwrap()
            .build();
    // The failed nested selection precharges one entry before failing on depth.
    assert_eq!(outer.render("page", ValueMap::new()).unwrap(), "");
}

#[test]
fn region_openers_expose_phase_two_labels_and_spans_at_both_eval_sites() {
    const TEXT: &str = "@part(label: title, 7, label: title){{ title }}@endpart";
    fn check(args: oxblade::extend::DirectiveArgs<'_, '_>, title: &str) {
        assert_eq!(
            args.iter_labeled()
                .map(|(label, _)| label)
                .collect::<Vec<_>>(),
            [Some("label"), None, Some("label")]
        );
        assert_eq!(
            args.iter_spanned()
                .map(|(_, _, span)| span.slice(TEXT))
                .collect::<Vec<_>>(),
            [Some("label: title"), Some("7"), Some("label: title")]
        );
        assert_eq!(args.string(0).unwrap(), title);
        assert_eq!(args.integer(1).unwrap(), 7);
        assert_eq!(args.string(2).unwrap(), title);
    }
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG, |region| {
            check(region.eval_caller_args()?.args(), "caller");
            let body = region.render_body(scope("title", "body"), |prologue| {
                check(prologue.eval_opener()?.args(), "body");
                Ok(())
            })?;
            region.out().write_body(body)
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(TEXT, scope("title", "caller")).unwrap(),
        "body"
    );
}

#[test]
fn isolated_children_keep_request_facts_without_inheriting_package_data() {
    let child = "{{ package_only ?? '-' }}:{{ overlay_only ?? '-' }}:{{ user }}";
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@part()@include('child')|@includeIsolated('child')|<x-probe />@endpart",
            )
            .view("child", child)
            .view("components.probe", child),
    )
    .shared_layers(3)
    .region_fn("part", "endpart", REG, |region| {
        let body = region.render_body(scope("package_only", "package"), |prologue| {
            prologue.overlay(scope("overlay_only", "overlay"))
        })?;
        region.out().write_body(body)
    })
    .unwrap()
    .build();

    let request = RequestContext {
        user: Some(Value::string("request-user")),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request, None).unwrap(),
        "package:overlay:request-user|-:-:request-user|-:-:request-user",
    );
}

#[test]
fn checker_does_not_inherit_the_application_shared_scope_inside_isolated_region_children() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, Resolver, Scope},
        shape::{TypeDesc, TypeRegistry},
    };

    struct Child(Template);
    impl Resolver for Child {
        fn include(&self, name: &str) -> Option<&Template> {
            (name == "child").then_some(&self.0)
        }

        fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
            None
        }
    }

    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .build();
    let mut sources = SourceMap::new();
    let root = env
        .parse_source(
            &Source::new("root", "@part()@includeIsolated('child')@endpart"),
            &mut sources,
        )
        .unwrap();
    let child = env
        .parse_source(&Source::new("child", "{{ app_only }}"), &mut sources)
        .unwrap();
    assert!(root.errors.is_empty() && child.errors.is_empty());
    let resolver = Child(child.template);
    let types = TypeRegistry::default();
    let mut checker = Checker::new(&types, &sources, &resolver);
    checker.shared.insert("app_only".into(), TypeDesc::String);
    let report = checker.check(&root.template, &Scope::new());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|issue| issue.code == "unknown-name")
    );
}

#[test]
fn default_region_body_charges_loop_expansion_to_the_callback_budget() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@part()@foreach(item in items){{ item }}@endforeach\n@remaining()@endpart",
    ))
    .options(oxblade::engine::Options {
        limits: Limits {
            expansion: 4,
            ..Limits::default()
        },
        ..Default::default()
    })
    .directive_fn("remaining", |_, out, context| {
        let available = context
            .request()
            .budget
            .as_ref()
            .unwrap()
            .remaining_expansion();
        out.raw(&format!(":{available}"))
    })
    .unwrap()
    .region_fn("part", "endpart", REG, |region| {
        let items = Value::List(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);
        let body = region.render_body_plain(ValueMap::from([("items".into(), items)]))?;
        assert_eq!(region.budget().remaining_expansion(), 0);
        region.out().write_body(body)
    })
    .unwrap()
    .build();

    assert_eq!(env.render("page", ValueMap::new()).unwrap(), "123:0");
}

#[test]
fn precompile_rejects_code_transfers_in_expression_blocks_without_a_loop() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("break", "@part()@code if true { break; } @endcode @endpart")
            .view(
                "continue",
                "@part()@code let x = if false { continue; } else { 1 }; @endcode @endpart",
            )
            .view(
                "valid",
                "@part()@code for item in [1] { if true { break; } } @endcode @endpart",
            ),
    )
    .region_fn("part", "endpart", REG, passthrough)
    .unwrap()
    .build();

    assert!(env.compile_views(["valid"]).is_empty());
    for name in ["break", "continue"] {
        let errors = env.compile_views([name]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].kind, ErrorKind::Compile, "{name}: {errors:?}");
        let source = if name == "break" {
            "@part()@code if true { break; } @endcode @endpart"
        } else {
            "@part()@code let x = if false { continue; } else { 1 }; @endcode @endpart"
        };
        assert_eq!(
            errors[0].span.unwrap().start as usize,
            source.find(name).unwrap()
        );
    }
}

#[test]
fn same_named_sources_render_in_order_with_or_without_regions() {
    struct AliasedSources {
        generated: bool,
    }

    impl Loader for AliasedSources {
        fn load(&self, name: &str) -> Result<Source> {
            match name {
                "page" => Ok(Source::new(
                    "page",
                    "@include('a')@include('b')@include('a')",
                )),
                "region" => Ok(Source::new(
                    "region",
                    "@part()@include('a')@include('b')@include('a')@endpart",
                )),
                "a" => Ok(Source::new(
                    "aliased",
                    if self.generated {
                        "@stamp()"
                    } else {
                        "@once()<b>A</b>@endonce"
                    },
                )),
                "b" => Ok(Source::new("aliased", "<b>B</b>")),
                _ => Err(missing_view(name)),
            }
        }
    }

    for generated in [false, true] {
        let build = || {
            let builder = Environment::builder(AliasedSources { generated });
            if generated {
                builder
                    .directive("stamp", "@once()<b>A</b>@endonce")
                    .unwrap()
            } else {
                builder
            }
        };
        let legacy = build().build().render("page", ValueMap::new()).unwrap();
        let registered = build()
            .region_fn("part", "endpart", REG, passthrough)
            .unwrap()
            .build();
        assert_eq!(legacy, "<b>A</b><b>B</b>");
        for page in ["page", "region"] {
            assert_eq!(
                registered.render(page, ValueMap::new()).unwrap(),
                legacy,
                "{page}, generated: {generated}"
            );
        }
    }
}

#[test]
fn isolated_region_checker_distinguishes_absent_request_user_from_definite_bindings() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, DiagnosticKind, Resolver, Scope},
        shape::{TypeDesc, TypeRegistry},
    };

    struct Child {
        template: Template,
        package_scope: Scope,
    }

    impl Resolver for Child {
        fn include(&self, name: &str) -> Option<&Template> {
            (name == "child").then_some(&self.template)
        }

        fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
            None
        }

        fn region_scope(&self, _: &str) -> Option<&Scope> {
            Some(&self.package_scope)
        }
    }

    let types = TypeRegistry::default();
    let request = RequestContext {
        user: Some(Value::string("Ada")),
        ..Default::default()
    };
    for (body, child, package_user, expected) in [
        (
            "@includeIsolated('child')",
            "{{ user ?? 'guest' }}",
            None,
            Some(("Ada", "guest")),
        ),
        ("@includeIsolated('child')", "{{ user }}", None, None),
        (
            "@includeIsolated('child', { user: 'explicit' })",
            "{{ user }}",
            None,
            Some(("explicit", "explicit")),
        ),
        (
            "{{ user }}",
            "",
            Some("package"),
            Some(("package", "package")),
        ),
    ] {
        let page = format!("@part(){body}@endpart");
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", page.as_str())
                .view("child", child),
        )
        .region_fn("part", "endpart", REG, move |region| {
            let capture = region.render_body_plain(
                package_user.map_or_else(ValueMap::new, |user| scope("user", user)),
            )?;
            region.out().write_body(capture)
        })
        .unwrap()
        .build();
        let mut sources = SourceMap::new();
        let page = env
            .parse_source(&Source::new("page", page), &mut sources)
            .unwrap();
        let child = env
            .parse_source(&Source::new("child", child), &mut sources)
            .unwrap();
        assert!(page.errors.is_empty() && child.errors.is_empty());
        let resolver = Child {
            template: child.template,
            package_scope: package_user.map_or_else(Scope::new, |_| {
                Scope::from([("user".into(), TypeDesc::String)])
            }),
        };
        let mut checker = Checker::new(&types, &sources, &resolver);
        checker.shared.insert("user".into(), TypeDesc::String);
        let report = checker.check(&page.template, &Scope::new());
        let errors = report
            .diagnostics
            .iter()
            .filter(|issue| issue.kind == DiagnosticKind::Error)
            .map(|issue| issue.code)
            .collect::<Vec<&str>>();
        if let Some((authenticated, guest)) = expected {
            assert!(errors.is_empty(), "{body}: {report:?}");
            assert_eq!(
                env.render_layers("page", [], &request, None).unwrap(),
                authenticated
            );
            assert_eq!(env.render("page", ValueMap::new()).unwrap(), guest);
        } else {
            assert_eq!(errors, ["absent-access"], "{report:?}");
            assert_eq!(
                env.render_layers("page", [], &request, None).unwrap(),
                "Ada"
            );
            assert_eq!(
                env.render("page", ValueMap::new()).unwrap_err().kind,
                ErrorKind::Render
            );
        }
    }
}

#[test]
fn default_request_charges_both_region_opener_evaluation_sites() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "@part(items: [1, 2])@endpart\n@let(after = [3])"),
    )
    .options(oxblade::engine::Options {
        limits: Limits {
            expansion: 5,
            ..Limits::default()
        },
        ..Default::default()
    })
    .region_fn("part", "endpart", REG, |region| {
        let before = region.budget().remaining_expansion();
        let caller = region.eval_caller_args()?;
        assert_eq!(
            caller.args().iter_labeled().next().unwrap().0,
            Some("items")
        );
        let after_caller = region.budget().remaining_expansion();
        assert_eq!(before - after_caller, 2);
        let capture = region.render_body(ValueMap::new(), |prologue| {
            let body = prologue.eval_opener()?;
            assert!(matches!(
                body.args().values(),
                [Value::List(items)] if matches!(items.as_slice(), [Value::Int(1), Value::Int(2)])
            ));
            Ok(())
        })?;
        assert_eq!(after_caller - region.budget().remaining_expansion(), 3);
        region.out().write_body(capture)
    })
    .unwrap()
    .build();
    assert_eq!(env.render("page", ValueMap::new()).unwrap(), "");
}

#[test]
fn placeholder_completes_inline_and_standalone_with_labels_and_a_shared_budget() {
    const SOURCE: &str = concat!(
        "<main>@part()  <before/>",
        "@let(title = 'local')",
        "@extends('not_loaded')",
        "@foreach(n in [1, 2])@switch(n)@case(1)",
        "@placeholder(render: true, 'unused'){{ title }}{{ n }}@endplaceholder\n",
        "@endswitch<after-loop-item/>@endforeach",
        "<after-part/>@endpart</main>",
    );
    let selection = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&selection);
    let env = Environment::builder(MemoryLoader::new().view("page", SOURCE))
        .region_view("page")
        .region_fn(
            "part",
            "endpart",
            REG.allow_early_completion(),
            move |region| {
                if region.mode() == RegionMode::Inline {
                    *saved.lock().unwrap() = region.selection().cloned();
                }
                passthrough(region)
            },
        )
        .unwrap()
        .block_directive_fn_lazy("placeholder", "endplaceholder", |args, body, out, cx| {
            assert_eq!(
                args.iter_labeled()
                    .map(|(label, _)| label)
                    .collect::<Vec<_>>(),
                [Some("render"), None]
            );
            assert_eq!(args.string(1)?, "unused");
            if matches!(args.get(0)?, Value::Bool(true)) {
                let html = body.render()?;
                out.raw(html.as_str())?;
            }
            cx.complete_region()
        })
        .unwrap()
        .build();
    let request = |output| RequestContext {
        budget: Some(RenderBudget::new(Limits {
            output,
            iterations: 1,
            ..Limits::default()
        })),
        ..RequestContext::default()
    };
    let inline = request("  <main><before/>local1</main>".len());
    assert_eq!(
        env.render_layers("page", [], &inline, None).unwrap(),
        "<main><before/>local1</main>"
    );
    assert_eq!(inline.budget.unwrap().remaining_output(), 0);
    let selection = selection.lock().unwrap().take().unwrap();
    let standalone = request("  <before/>local1".len());
    assert_eq!(
        env.render_region(&selection, &RegionState::default(), &standalone)
            .unwrap(),
        "<before/>local1"
    );
    assert_eq!(standalone.budget.unwrap().remaining_output(), 0);
}

#[test]
fn completing_an_inner_region_does_not_complete_or_enable_its_caller() {
    let source = concat!(
        "@outerPart()<outer-before/>",
        "@innerPart()<inner-before/>@finishHere()<ignored/>@endfinishHere\n",
        "<inner-after/>@endinnerPart\n",
        "@disabledPart()@checkDenied()@enddisabledPart\n",
        "<outer-after/>@endouterPart",
    );
    let env = Environment::builder(MemoryLoader::new())
        .region_fn(
            "outerPart",
            "endouterPart",
            REG.allow_early_completion(),
            passthrough,
        )
        .unwrap()
        .region_fn(
            "innerPart",
            "endinnerPart",
            REG.allow_early_completion(),
            passthrough,
        )
        .unwrap()
        .region_fn("disabledPart", "enddisabledPart", REG, passthrough)
        .unwrap()
        .block_directive_fn_lazy("finishHere", "endfinishHere", |_, _, out, cx| {
            cx.complete_region()?;
            out.raw("<finished/>")
        })
        .unwrap()
        .directive_fn("checkDenied", |_, out, cx| {
            assert!(
                cx.complete_region()
                    .unwrap_err()
                    .message
                    .contains("does not allow")
            );
            out.raw("<denied/>")
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<outer-before/><inner-before/><finished/><denied/><outer-after/>"
    );
}

#[test]
fn caught_capture_error_keeps_completed_effects_without_completing_the_region() {
    let source = concat!(
        "@part()<prefix/>@recover()",
        "@push('items')<stack/>@endpush\n",
        "@once('seen')<discarded/>@endonce\n",
        "@finishHere()@endfinishHere\n<unreachable/>@endrecover\n",
        "<region-tail/>@endpart\n",
        "@stack('items')@once('seen')<duplicate/>@endonce",
    );
    let env = Environment::builder(MemoryLoader::new().view("page", source))
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .block_directive_fn_lazy("finishHere", "endfinishHere", |_, _, out, cx| {
            cx.complete_region()?;
            out.raw("<unexpected/>")
        })
        .unwrap()
        .block_directive_fn_lazy("recover", "endrecover", |_, body, out, cx| {
            let error = body.render().unwrap_err();
            assert_eq!(error.kind, ErrorKind::Render);
            assert!(error.message.contains("inside a capture"), "{error}");
            assert!(error.span.is_some());
            assert_eq!(
                cx.request().budget.as_ref().unwrap().remaining_output(),
                "<fallback/><region-tail/><stack/>".len()
            );
            out.raw("<fallback/>")
        })
        .unwrap()
        .build();
    let budget = RenderBudget::new(Limits {
        output: "<prefix/>items<stack/>seen<discarded/><fallback/><region-tail/><stack/>".len(),
        ..Limits::default()
    });
    let request = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request, None).unwrap(),
        "<prefix/><fallback/><region-tail/><stack/>"
    );
    assert_eq!(budget.remaining_output(), 0);
}

#[test]
fn completion_requires_an_active_opted_in_region_and_reports_the_block_span() {
    const BLOCK: &str = "@finishHere()@endfinishHere";
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG, passthrough)
        .unwrap()
        .block_directive_fn_lazy("finishHere", "endfinishHere", |_, _, _, cx| {
            cx.complete_region()
        })
        .unwrap()
        .build();
    for (source, message) in [
        (BLOCK.to_owned(), "outside a region body"),
        (
            format!("@part(){BLOCK}\n@endpart"),
            "does not allow early completion",
        ),
    ] {
        let error = env.render_str(&source, ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render);
        assert!(error.message.contains(message), "{error}");
        assert!(
            error
                .span
                .unwrap()
                .slice(&source)
                .unwrap()
                .starts_with("@finishHere")
        );
    }
}

#[test]
fn opting_in_to_completion_does_not_allow_plain_text_region_bodies() {
    let env = Environment::builder(MemoryLoader::new())
        .plain_text(true)
        .region_fn("part", "endpart", REG.allow_early_completion(), |region| {
            if matches!(region.eval_caller_args()?.args().get(0)?, Value::Bool(true)) {
                passthrough(region)
            } else {
                region.out().raw("skipped")
            }
        })
        .unwrap()
        .block_directive_fn_lazy("placeholder", "endplaceholder", |_, _, _, _| {
            panic!("a plain-text region must reject the body before invoking its directives")
        })
        .unwrap()
        .build();
    let text = |render| format!("@part({render})@placeholder()@endplaceholder\n@endpart");
    assert_eq!(
        env.render_str(&text(false), ValueMap::new()).unwrap(),
        "skipped"
    );
    let error = env.render_str(&text(true), ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(
        error
            .message
            .contains("a region cannot capture HTML in a plain-text render"),
        "{error}"
    );
}

#[test]
fn checker_checks_arguments_and_body_even_for_completing_callbacks() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, Resolver, Scope, Signature},
        shape::{TypeDesc, TypeRegistry},
    };
    struct Checks(Signature);
    impl Resolver for Checks {
        fn include(&self, _: &str) -> Option<&Template> {
            None
        }
        fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
            None
        }
        fn function_directive_signature(&self, name: &str) -> Option<&Signature> {
            (name == "placeholder").then_some(&self.0)
        }
    }
    let signature = Signature::new(vec![TypeDesc::String], TypeDesc::Null);
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .block_directive_fn_lazy_with_signature(
            "placeholder",
            "endplaceholder",
            |_, _, _, cx| cx.complete_region(),
            signature.clone(),
        )
        .unwrap()
        .build();
    let types = TypeRegistry::default();
    let checks = Checks(signature);
    for text in [
        "@placeholder(label: 7){{ missing_body }}@endplaceholder",
        "@part()@placeholder(label: 7){{ missing_body }}@endplaceholder\n@endpart",
    ] {
        let mut sources = SourceMap::new();
        let parsed = env
            .parse_source(&Source::new("page", text), &mut sources)
            .unwrap();
        assert!(parsed.errors.is_empty());
        let report = Checker::new(&types, &sources, &checks).check(&parsed.template, &Scope::new());
        assert!(
            report
                .diagnostics
                .iter()
                .any(|issue| issue.code == "argument-type"),
            "{:?}",
            report.diagnostics
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|issue| issue.message.contains("missing_body")),
            "{:?}",
            report.diagnostics
        );
    }
}

#[test]
fn included_views_do_not_write_directly_to_the_region_output() {
    let child = "<child/>@finishHere()@endfinishHere\n<child-tail/>";
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "<main>@part()@include('child')<region-tail/>@endpart</main>",
            )
            .view("child", child),
    )
    .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
    .unwrap()
    .block_directive_fn_lazy("finishHere", "endfinishHere", |_, _, out, cx| {
        cx.complete_region()?;
        out.raw("<finished/>")
    })
    .unwrap()
    .build();
    let error = env.render("page", ValueMap::new()).unwrap_err();
    assert_capture_completion_error(&error, child);
}

#[test]
fn catching_a_late_body_error_does_not_undo_top_level_completion() {
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .block_directive_fn_lazy("finishHere", "endfinishHere", |_, body, out, cx| {
            cx.complete_region()?;
            let error = body.render().unwrap_err();
            assert!(
                error.message.contains("after requesting region completion"),
                "{error}"
            );
            out.raw("<finished/>")
        })
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(
            "@part()<prefix/>@finishHere(){{ not_run() }}@endfinishHere\n<tail/>@endpart",
            ValueMap::new()
        )
        .unwrap(),
        "<prefix/><finished/>"
    );
}

#[test]
fn early_completion_preserves_only_completed_effects_on_the_shared_handle() {
    use oxblade::engine::RenderState;

    let producer = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "@part()@once('claimed')@push('scripts')<before/>@endpush\n@endonce\n",
            "@placeholder()@endplaceholder\n",
            "@once('later')@push('scripts')<after/>@endpush\n@endonce\n",
            "{{ not_run() }}@endpart"
        ),
    ))
    .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
    .unwrap()
    .block_directive_fn_lazy("placeholder", "endplaceholder", |_, _, _, cx| {
        cx.stacks()
            .push("scripts", |capture| capture.raw("<placeholder/>"))?;
        cx.complete_region()
    })
    .unwrap()
    .build();
    let consumer = Environment::builder(MemoryLoader::new().view(
        "layout",
        "@stack('scripts')@once('claimed')<duplicate/>@endonce\n@once('later')<fresh/>@endonce",
    ))
    .build();
    let shared = RenderState::new();
    let request = || RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(shared.clone())),
        ..Default::default()
    };
    assert_eq!(
        producer
            .render_layers("page", [], &request(), None)
            .unwrap(),
        ""
    );
    assert_eq!(
        consumer
            .render_layers("layout", [], &request(), None)
            .unwrap(),
        "<before/><placeholder/><fresh/>"
    );
}

fn assert_capture_completion_error(error: &oxblade::error::Error, source: &str) {
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(error.message.contains("inside a capture"), "{error}");
    assert!(
        error
            .span
            .unwrap()
            .slice(source)
            .unwrap()
            .starts_with("@finishHere"),
        "{error}"
    );
}

#[test]
fn rejected_completion_does_not_run_post_capture_callbacks_or_rewrite_the_prefix() {
    for wrapper in [
        "@eager()<inside/>@finishHere()<tail/>@endeager",
        "@lang({})<inside/>@finishHere()<tail/>@endlang",
    ] {
        let template =
            format!("@part()<prefix/>@recover(){wrapper}\n@endrecover\n<after/>@endpart<caller/>");
        let source = template.clone();
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
            .unwrap()
            .directive_fn("finishHere", |_, out, cx| {
                cx.complete_region()?;
                out.raw("<unexpected/>")
            })
            .unwrap()
            .block_directive_fn("eager", "endeager", |_, _, _, _| {
                panic!("an interrupted eager block must not invoke its callback")
            })
            .unwrap()
            .helper(
                "__",
                Arc::new(|_| panic!("an interrupted lang block must not translate")),
            )
            .block_directive_fn_lazy("recover", "endrecover", move |_, body, out, _| {
                assert_capture_completion_error(&body.render().unwrap_err(), &source);
                out.raw("<recovered/>")
            })
            .unwrap()
            .build();
        assert_eq!(
            env.render("page", ValueMap::new()).unwrap(),
            "<prefix/><recovered/><after/><caller/>"
        );
    }
}

#[test]
fn rejected_completion_never_publishes_partial_pushes_sections_or_fragments() {
    use oxblade::engine::RenderState;

    for capture in [
        "@push('s')<inside/>@finishHere()<tail/>@endpush",
        "@prepend('s')<inside/>@finishHere()<tail/>@endprepend",
        "@pushOnce('s')<inside/>@finishHere()<tail/>@endpushOnce",
        "@section('s')<inside/>@finishHere()<tail/>@append",
        "@fragment('f')<inside/>@finishHere()<tail/>@endfragment",
    ] {
        let template = format!(
            "@section('s')<original-section/>@stop\n@fragment('f')<original-fragment/>@endfragment\n\
             @part()<prefix/>@recover(){capture}\n@endrecover\n@endpart<caller/>@stack('s')@yield('s')"
        );
        let source = template.clone();
        let env = Environment::builder(MemoryLoader::new().view("page", template))
            .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
            .unwrap()
            .directive_fn("finishHere", |_, out, cx| {
                cx.complete_region()?;
                out.raw("<unexpected/>")
            })
            .unwrap()
            .block_directive_fn_lazy("recover", "endrecover", move |_, body, _, _| {
                assert_capture_completion_error(&body.render().unwrap_err(), &source);
                Ok(())
            })
            .unwrap()
            .build();
        let request = || RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default()).with_render_state(RenderState::new()),
            ),
            ..Default::default()
        };
        assert_eq!(
            env.render_layers("page", [], &request(), None).unwrap(),
            "<original-fragment/><prefix/><caller/><original-section/>"
        );
        assert_eq!(
            env.render_layers("page", [], &request(), Some("f"))
                .unwrap(),
            "<original-fragment/>"
        );
    }
}

#[test]
fn rejected_completion_does_not_publish_named_or_default_component_slots() {
    for component in [
        "<x-card><body/><x-slot:heading><inside/>@finishHere()<tail/></x-slot:heading></x-card>",
        "<x-card><inside/>@finishHere()<tail/></x-card>",
        "@component('components.card')<body/>@slot('heading')<inside/>@finishHere()<tail/>@endslot\n@endcomponent",
    ] {
        let template =
            format!("@part()<prefix/>@recover(){component}\n@endrecover\n@endpart<caller/>");
        let source = template.clone();
        let env = Environment::builder(MemoryLoader::new().view("page", template).view(
            "components.card",
            "<wrapper>{{ never_render_component() }}</wrapper>",
        ))
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .directive_fn("finishHere", |_, out, cx| {
            cx.complete_region()?;
            out.raw("<unexpected/>")
        })
        .unwrap()
        .block_directive_fn_lazy("recover", "endrecover", move |_, body, out, _| {
            assert_capture_completion_error(&body.render().unwrap_err(), &source);
            out.raw("<recovered/>")
        })
        .unwrap()
        .build();
        assert_eq!(
            env.render("page", ValueMap::new()).unwrap(),
            "<prefix/><recovered/><caller/>"
        );
    }
}

#[test]
fn top_level_completion_inside_if_and_foreach_keeps_exactly_the_prefix() {
    let env = Environment::builder(MemoryLoader::new())
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .directive_fn("finishHere", |_, out, cx| {
            cx.complete_region()?;
            out.raw("<finished/>")
        })
        .unwrap()
        .directive_fn("neverInline", |_, _, _| {
            panic!("inline callback ran after completion")
        })
        .unwrap()
        .block_directive_fn("neverEager", "endneverEager", |_, _, _, _| {
            panic!("eager callback ran after completion")
        })
        .unwrap()
        .block_directive_fn_lazy("neverLazy", "endneverLazy", |_, _, _, _| {
            panic!("lazy callback ran after completion")
        })
        .unwrap()
        .helper(
            "__",
            Arc::new(|_| panic!("translation ran after completion")),
        )
        .helper(
            "neverExpr",
            Arc::new(|_| panic!("expression ran after completion")),
        )
        .build();
    let tail = concat!(
        "@neverEager()<bad/>@endneverEager\n",
        "@neverLazy()<bad/>@endneverLazy\n",
        "@lang({})<bad/>@endlang\n",
        "@neverInline(){{ neverExpr() }}"
    );
    for (body, prefix) in [
        (format!("@if(true)<if/>@finishHere(){tail}@endif"), "<if/>"),
        (
            format!(
                "@foreach(n in [1, 2, 3])<i>{{{{ n }}}}</i>@if(n == 2)@finishHere(){tail}@endif\n@endforeach"
            ),
            "<i>1</i><i>2</i>",
        ),
    ] {
        let source = format!("@part()<prefix/>{body}\n{tail}@endpart<caller/>");
        assert_eq!(
            env.render_str(&source, ValueMap::new()).unwrap(),
            format!("<prefix/>{prefix}<finished/><caller/>")
        );
    }
}

#[test]
fn completion_composes_with_explicit_request_inheritance_and_nest() {
    let child = Environment::builder(MemoryLoader::new().view("child", "<child/>")).build();
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@part(){{ label }}@finishHere(){{ never_run() }}@endpart",
            )
            .view("parent", "<main>{{ embedded }}</main>"),
    )
    .region_fn("part", "endpart", REG.allow_early_completion(), |region| {
        let captured = region.render_body_plain(scope("label", "<a>&"))?;
        region.out().write_body(captured)
    })
    .unwrap()
    .directive_fn("finishHere", move |_, out, cx| {
        out.raw(&child.render_layers("child", [], cx.request(), None)?)?;
        cx.complete_region()
    })
    .unwrap()
    .build();

    let prefix = "&lt;a&gt;&amp;";
    let child_bytes = "<child/>";
    let budget = RenderBudget::new(Limits {
        output: prefix.len() + 2 * child_bytes.len(),
        ..Limits::default()
    });
    let request = RequestContext {
        budget: Some(budget.clone()),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request, None).unwrap(),
        format!("{prefix}{child_bytes}")
    );
    assert_eq!(budget.remaining_output(), 0);

    let mut parent = ValueMap::new();
    env.nest(&mut parent, "embedded", "page", ValueMap::new())
        .unwrap();
    assert_eq!(
        env.render("parent", parent).unwrap(),
        format!("<main>{prefix}{child_bytes}</main>")
    );
}

#[test]
fn rust_stack_writers_reject_completion_without_publishing_or_poisoning_the_context() {
    use oxblade::engine::RenderState;

    const PAGE: &str = "@part()<prefix/>@probe(false)<tail/>@endpart<caller/>";
    const FINISH: &str = "@part()<prefix/>@probe(true)<tail/>@endpart<caller/>";
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", PAGE)
            .view("finish", FINISH)
            .view("consumer", "@stack('s')"),
    )
    .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
    .unwrap()
    .directive_fn("probe", |args, out, cx| {
        let rejected = |sink: &mut oxblade::extend::DirectiveOutput<'_>| {
            sink.raw("<unpublished/>")?;
            cx.complete_region()?;
            sink.raw("<unreachable/>")
        };
        let finishing = matches!(args.get(0)?, Value::Bool(true));
        let template = if finishing { FINISH } else { PAGE };
        let stacks = cx.stacks();
        for error in [
            stacks.push("s", rejected).unwrap_err(),
            stacks.prepend("s", rejected).unwrap_err(),
        ] {
            assert_eq!(error.kind, ErrorKind::Render);
            assert!(error.message.contains("inside a capture"), "{error}");
            assert!(
                error
                    .span
                    .unwrap()
                    .slice(template)
                    .unwrap()
                    .starts_with("@probe")
            );
        }
        // Exiting an inner writer must restore the outer capture's restriction.
        let error = stacks
            .push("s", |_| {
                assert!(stacks.prepend("s", rejected).is_err());
                cx.complete_region()
            })
            .unwrap_err();
        assert!(error.message.contains("inside a capture"), "{error}");

        if finishing {
            stacks.push("s", |sink| sink.raw("<published/>"))?;
            cx.complete_region()?;
        }
        out.raw("<rejected/>")
    })
    .unwrap()
    .build();

    let shared = RenderState::new();
    let request = || RequestContext {
        budget: Some(RenderBudget::new(Limits::default()).with_render_state(shared.clone())),
        ..Default::default()
    };
    assert_eq!(
        env.render_layers("page", [], &request(), None).unwrap(),
        "<prefix/><rejected/><tail/><caller/>"
    );
    assert_eq!(
        env.render_layers("consumer", [], &request(), None).unwrap(),
        ""
    );
    assert_eq!(
        env.render_layers("finish", [], &request(), None).unwrap(),
        "<prefix/><rejected/><caller/>"
    );
    assert_eq!(
        env.render_layers("consumer", [], &request(), None).unwrap(),
        "<published/>"
    );
}

#[test]
fn rejected_completion_in_nested_lang_preserves_outer_replacements() {
    let source = concat!(
        "@part()@lang({name: 'outer'})<O/>",
        "@recover()@lang({name: 'inner'})<I/>@finishHere()@endlang\n",
        "@endrecover\n@endlang\n@endpart<caller/>"
    );
    let env = rejected_completion_recovery(MemoryLoader::new())
        .helper("__", Arc::new(translate_with_name))
        .build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<O/>F:outer<caller/>"
    );
}

#[test]
fn caught_helper_error_without_regions_keeps_inner_lang_replacements() {
    let source = concat!(
        "@lang({name: 'outer'})<O/>",
        "@recover()@lang({name: 'inner'})<I/>{{ undefined_helper() }}@endlang\n",
        "@endrecover\n@endlang"
    );
    let env = helper_error_recovery(MemoryLoader::new())
        .helper("__", Arc::new(translate_with_name))
        .build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<O/>F:inner"
    );
}

#[test]
fn caught_helper_error_with_completion_message_is_not_a_rejected_completion() {
    let source = concat!(
        "@lang({name: 'outer'})<O/>",
        "@recover()@lang({name: 'inner'})<I/>{{ unavailable() }}@endlang\n",
        "@endrecover\n@endlang"
    );
    let env = completion_message_helper_recovery()
        .helper("__", Arc::new(translate_with_name))
        .build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<O/>F:inner"
    );
}

#[test]
fn matching_helper_message_inside_a_region_keeps_pending_layout_and_imports() {
    let source = concat!(
        "@part()@use(package::outer as msg)",
        "@recover()@use(package::inner as msg)@extends('frame')",
        "{{ unavailable() }}@endrecover\n",
        "{{ msg() }}@endpart"
    );
    let env = completion_message_helper_recovery()
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .helper("package::outer", Arc::new(|_| Ok(Value::string("outer"))))
        .helper("package::inner", Arc::new(|_| Ok(Value::string("inner"))))
        .build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "Finner<frame/>"
    );
}

fn completion_message_helper_recovery() -> oxblade::engine::EnvironmentBuilder<MemoryLoader> {
    let message = "cannot complete a region inside a capture";
    Environment::builder(MemoryLoader::new().view("frame", "<frame/>"))
        .helper(
            "unavailable",
            Arc::new(move |_| Err(oxblade::error::Error::new(ErrorKind::Render, message, None))),
        )
        .block_directive_fn_lazy("recover", "endrecover", move |_, body, out, _| {
            let error = body.render().unwrap_err();
            assert_eq!(error.message, message);
            out.raw("F")
        })
        .unwrap()
}

fn translate_with_name<'a>(args: &[Value<'a>]) -> oxblade::error::Result<Value<'a>> {
    let [text, Value::Map(replacements)] = args else {
        panic!("unexpected translation arguments");
    };
    let name = replacements["name"].as_str().unwrap();
    Ok(Value::string(format!("{}:{name}", text.as_str().unwrap())))
}

#[test]
fn caught_capture_error_discards_its_layout_requests() {
    let env = rejected_completion_recovery(MemoryLoader::new().view("layout", "<layout/>")).build();
    let source = concat!(
        "@part()@extends('layout')<prefix/>",
        "@recover()@extends('missing')@finishHere()@endrecover\n",
        "<tail/>@endpart"
    );
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<prefix/>F<tail/>\n<layout/>"
    );
}

#[test]
fn caught_capture_error_discards_its_import_alias_changes() {
    let env = rejected_completion_recovery(MemoryLoader::new())
        .helper("package::outer", Arc::new(|_| Ok(Value::string("outer"))))
        .helper("package::inner", Arc::new(|_| Ok(Value::string("inner"))))
        .build();
    let source = concat!(
        "@part()@use(package::outer as msg)",
        "@recover()@use(package::inner as msg)@finishHere()@endrecover\n",
        "{{ msg() }}@endpart"
    );
    assert_eq!(env.render_str(source, ValueMap::new()).unwrap(), "Fouter");
}

#[test]
fn caught_capture_error_restores_the_component_slot_frame() {
    let env = rejected_completion_recovery(MemoryLoader::new().view(
        "components.card",
        "<card>{{ heading }}{{ extra ?? '' }}{{ slot }}</card>",
    ))
    .build();
    let source = concat!(
        "@part()<x-card><x-slot:heading><original/></x-slot:heading>",
        "@recover()<x-slot:heading><replacement/></x-slot:heading>",
        "<x-slot:extra><unpublished/></x-slot:extra>@finishHere()@endrecover\n",
        "</x-card>@endpart"
    );
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<card><original/>F</card>"
    );
}

fn rejected_completion_recovery(
    loader: MemoryLoader,
) -> oxblade::engine::EnvironmentBuilder<MemoryLoader> {
    Environment::builder(loader)
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .directive_fn("finishHere", |_, _, cx| cx.complete_region())
        .unwrap()
        .block_directive_fn_lazy("recover", "endrecover", |_, body, out, _| {
            let error = body.render().unwrap_err();
            assert_eq!(error.kind, ErrorKind::Render);
            assert!(error.message.contains("inside a capture"), "{error}");
            assert!(error.span.is_some());
            out.raw("F")
        })
        .unwrap()
}

#[test]
fn caught_helper_error_without_regions_preserves_legacy_layout_output() {
    let source = "<head/>@recover()@extends('frame'){{ undefined_helper() }}@endrecover\n<tail/>";
    let env = helper_error_recovery(MemoryLoader::new().view("frame", "<frame/>")).build();
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<head/>F<tail/>\n<frame/>"
    );
}

#[test]
fn caught_helper_error_inside_region_preserves_import_alias_changes() {
    let env = helper_error_recovery(MemoryLoader::new())
        .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
        .unwrap()
        .helper("package::outer", Arc::new(|_| Ok(Value::string("outer"))))
        .helper("package::inner", Arc::new(|_| Ok(Value::string("inner"))))
        .build();
    let source = concat!(
        "@part()@use(package::outer as msg)",
        "@recover()@use(package::inner as msg){{ undefined_helper() }}@endrecover\n",
        "{{ msg() }}@endpart"
    );
    assert_eq!(env.render_str(source, ValueMap::new()).unwrap(), "Finner");
}

#[test]
fn caught_helper_error_inside_region_preserves_completed_slot_content() {
    let env = helper_error_recovery(
        MemoryLoader::new().view("components.card", "<card>{{ heading }}{{ slot }}</card>"),
    )
    .region_fn("part", "endpart", REG.allow_early_completion(), passthrough)
    .unwrap()
    .build();
    let source = concat!(
        "@part()<x-card><x-slot:heading><original/></x-slot:heading>",
        "@recover()<x-slot:heading><replacement/></x-slot:heading>",
        "{{ undefined_helper() }}@endrecover\n",
        "</x-card>@endpart"
    );
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "<card><replacement/>F</card>"
    );
}

fn helper_error_recovery(
    loader: MemoryLoader,
) -> oxblade::engine::EnvironmentBuilder<MemoryLoader> {
    Environment::builder(loader)
        .block_directive_fn_lazy("recover", "endrecover", |_, body, out, _| {
            let error = body.render().unwrap_err();
            assert!(error.message.contains("undefined_helper"), "{error}");
            out.raw("F")
        })
        .unwrap()
}

#[test]
fn rejects_both_region_mode_mismatches() {
    let identity = oxblade::region::RegionIdentity::new();
    let saved = Arc::new(Mutex::new(None));
    let build = |text| {
        let saved = Arc::clone(&saved);
        Environment::builder(MemoryLoader::new().view("page", "@part()@endpart"))
            .region_identity(identity)
            .plain_text(text)
            .region_view("page")
            .region_fn("part", "endpart", REG, move |region| {
                if region.mode() == RegionMode::Inline {
                    *saved.lock().unwrap() = region.bound_selection().cloned();
                }
                region.out().raw("<literal>")
            })
            .unwrap()
            .build()
    };
    let html = build(false);
    let plain = build(true);
    for (mount, other) in [(&html, &plain), (&plain, &html)] {
        assert_eq!(mount.render("page", ValueMap::new()).unwrap(), "<literal>");
        let selection = saved.lock().unwrap().take().unwrap();
        assert_eq!(selection.is_plain_text(), mount.is_plain_text());
        assert_eq!(
            mount
                .render_region(
                    &selection,
                    &RegionState::default(),
                    &RequestContext::default()
                )
                .unwrap(),
            "<literal>"
        );
        assert_eq!(
            other
                .render_region(
                    &selection,
                    &RegionState::default(),
                    &RequestContext::default()
                )
                .unwrap_err()
                .kind,
            ErrorKind::Load
        );
    }
}

#[test]
fn bound_selections_reject_equivalent_rebuilds_and_unbound_environments() {
    let saved = Arc::new(Mutex::new(None));
    let build = |bind| {
        let saved = Arc::clone(&saved);
        let builder = Environment::builder(MemoryLoader::new().view("page", "@part()@endpart"))
            .region_view("page")
            .region_fn("part", "endpart", REG, move |region| {
                if region.mode() == RegionMode::Inline {
                    assert_eq!(region.bound_selection().is_some(), bind);
                    *saved.lock().unwrap() = region
                        .bound_selection()
                        .or_else(|| region.selection())
                        .cloned();
                }
                region.out().raw("same")
            })
            .unwrap();
        if bind {
            builder.bind_region_selections()
        } else {
            builder
        }
        .build()
    };
    let original = build(true);
    assert_eq!(original.render("page", ValueMap::new()).unwrap(), "same");
    let selection = saved.lock().unwrap().take().unwrap();
    let state = RegionState::default();
    let request = RequestContext::default();
    assert_eq!(
        original
            .render_region(&selection, &state, &request)
            .unwrap(),
        "same"
    );
    for rebuilt in [build(true), build(false)] {
        assert_eq!(
            rebuilt
                .render_region(&selection, &state, &request)
                .unwrap_err()
                .kind,
            ErrorKind::Load
        );
    }
    assert_eq!(
        build(false).render("page", ValueMap::new()).unwrap(),
        "same"
    );
    let unbound = saved.lock().unwrap().take().unwrap();
    assert_eq!(
        original
            .render_region(&unbound, &state, &request)
            .unwrap_err()
            .kind,
        ErrorKind::Load
    );
}

#[test]
fn unbound_selections_reopen_cross_mode_and_compare_like_v032() {
    let saved = Arc::new(Mutex::new(Vec::new()));
    let build = |text| {
        let saved = Arc::clone(&saved);
        Environment::builder(MemoryLoader::new().view("page", "@part()@endpart"))
            .plain_text(text)
            .region_view("page")
            .region_fn("part", "endpart", REG, move |region| {
                if region.mode() == RegionMode::Inline {
                    saved
                        .lock()
                        .unwrap()
                        .push(region.selection().unwrap().clone());
                }
                region.out().raw("same")
            })
            .unwrap()
            .build()
    };
    let html = build(false);
    let text = build(true);
    html.render("page", ValueMap::new()).unwrap();
    text.render("page", ValueMap::new()).unwrap();
    let selections = saved.lock().unwrap();
    assert_eq!(selections[0], selections[1]);
    assert_eq!(
        selections
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        1
    );
    let request = RequestContext::default();
    let state = RegionState::default();
    assert_eq!(
        text.render_region(&selections[0], &state, &request)
            .unwrap(),
        "same"
    );
    assert_eq!(
        html.render_region(&selections[1], &state, &request)
            .unwrap(),
        "same"
    );
}

#[test]
fn precharged_entry_inherits_state_extensions_and_both_ceilings() {
    let source = MemoryLoader::new().view("page", "@part()@endpart");
    let selection = Arc::new(Mutex::new(None));
    let env = Environment::builder(source)
        .region_view("page")
        .region_fn("part", "endpart", REG, {
            let selection = Arc::clone(&selection);
            move |region| {
                if region.mode() == RegionMode::Inline {
                    *selection.lock().unwrap() = region.selection().cloned();
                } else {
                    assert!(region.request().render_state().is_some());
                    assert_eq!(region.request().extension::<u32>(), Some(&42));
                    region.out().raw("ok")?;
                }
                Ok(())
            }
        })
        .unwrap()
        .build();
    env.render("page", ValueMap::new()).unwrap();

    let budget = RenderBudget::new(Limits::default());
    let charged = budget.with_ceiling(Limits {
        output: 4,
        ..Limits::default()
    });
    let entry = RegionEntry::charge(charged).unwrap();
    budget.charge_output(1).unwrap();
    let request = RequestContext {
        budget: Some(
            budget
                .with_render_state(RenderState::new())
                .with_extension(42_u32)
                .with_ceiling(Limits {
                    expansion: 1,
                    ..Limits::default()
                }),
        ),
        // An exhaustive RequestContext literal must still compile on 0.3.x.
        environment: "production".into(),
        locale: None,
        session: ValueMap::new(),
        old_input: ValueMap::new(),
        context: ValueMap::new(),
        errors: ValueMap::new(),
        user: None,
        abilities: Default::default(),
    }
    .with_context_attachment("context attachment")
    .unwrap();
    let bound = entry.bind_request(&request).unwrap();
    assert!(bound.render_state().is_some());
    assert_eq!(bound.extension::<u32>(), Some(&42));
    assert_eq!(
        bound.context_attachment::<&str>().unwrap(),
        Some(&"context attachment")
    );
    let bound_budget = bound.budget.as_ref().unwrap();
    assert_eq!(bound_budget.remaining_output(), 3);
    assert_eq!(bound_budget.remaining_expansion(), 1);
    assert_eq!(
        entry
            .render(
                &env,
                selection.lock().unwrap().as_ref().unwrap(),
                &RegionState::default(),
                &bound
            )
            .unwrap(),
        "ok",
    );
    assert_eq!(bound_budget.remaining_output(), 1);
}

#[test]
fn precharged_entry_and_request_keep_the_tighter_work_ceiling_in_both_orders() {
    for (entry_limit, request_limit) in [(13, 30), (30, 13)] {
        let budget = RenderBudget::new(Limits::default());
        let entry = RegionEntry::charge(budget.with_work_limit(entry_limit).with_ceiling(Limits {
            output: 100,
            ..Limits::default()
        }))
        .unwrap();
        let request = RequestContext {
            budget: Some(budget.with_work_limit(request_limit).with_ceiling(Limits {
                output: 50,
                ..Limits::default()
            })),
            ..Default::default()
        };
        let bound = entry.bind_request(&request).unwrap();
        let bound = bound.budget.unwrap();
        assert_eq!(bound.remaining_output(), 50);
        // Copying the default environment consumes 10 units of the tighter allowance.
        assert_eq!(bound.remaining_work(), 3);
        assert!(bound.charge_work(4).is_err());
        bound.charge_work(3).unwrap();
        assert_eq!(bound.remaining_work(), 0);
    }
}

#[test]
fn precharged_entry_with_zero_work_does_not_regain_it_from_wider_request() {
    let budget = RenderBudget::new(Limits::default());
    let entry = RegionEntry::charge(budget.with_work_limit(0)).unwrap();
    let request = RequestContext {
        budget: Some(budget),
        environment: String::new(),
        ..Default::default()
    };
    let bound = entry.bind_request(&request).unwrap();
    let bound = bound.budget.unwrap();
    assert_eq!(bound.remaining_work(), 0);
    assert!(bound.charge_work(1).is_err());
}
