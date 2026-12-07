//! Isolated compile and render worker for the upstream Blade corpus.

use std::{env, error::Error, fs, io, io::Write, path::Path, process::ExitCode, sync::Arc};

use oxblade::{
    compile::Program,
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    extend::{StructuralInstrumentation, StructuralRender},
    lexer::DirectiveTable,
    loader::{FilesystemLoader, Loader, Source},
    region::Registration,
    span::FileId,
};

const ENTRY: &str = "__corpus_entry";

struct Views {
    entry: Source,
    files: FilesystemLoader,
}

impl Loader for Views {
    fn load(&self, name: &str) -> oxblade::error::Result<Source> {
        if name == ENTRY {
            Ok(self.entry.clone())
        } else {
            self.files.load(name)
        }
    }

    fn find_component(&self, name: &str) -> oxblade::error::Result<Option<Source>> {
        self.files.find_component(name)
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [mode, file] if mode == "compile" => {
            Program::compile(
                FileId(0),
                &fs::read_to_string(file)?,
                &DirectiveTable::default(),
            )?;
        }
        [mode, file, root, tag] if mode == "render" || mode == "markers" => {
            let tag = tag.to_str().ok_or("component tag is not UTF-8")?;
            let mut text = if tag.is_empty() {
                fs::read_to_string(file)?
            } else {
                format!("<x-{tag} />")
            };
            // Freeze the pinned Orchid fixture's OS entropy, just as this
            // worker freezes its clock. Keep the call and trace, not just
            // the returned bytes, in the marker comparison.
            let fixed_entropy = mode == "markers"
                && Path::new(file).ends_with("resources/views/dummy/block.blade.html")
                && text.contains("{{ str::random(8) }}");
            if fixed_entropy {
                text = text.replace("{{ str::random(8) }}", "{{ wp66_fixture_random(8) }}");
            }
            let views = Views {
                entry: Source::new(Path::new(file).to_string_lossy(), text),
                files: FilesystemLoader::new(root),
            };
            let instant: jiff::ZonedDateTime = "2026-12-04T10:00:00+00:00[UTC]".parse()?;
            let builder = Environment::builder(views).clock(Arc::new(move || instant.clone()));
            if mode == "markers" {
                const OPEN: &str = "<!--wp66-corpus-open-->";
                const CLOSE: &str = "<!--wp66-corpus-close-->";
                let limits = Limits {
                    output: usize::MAX,
                    expansion: usize::MAX,
                    iterations: usize::MAX,
                    ..Limits::default()
                };
                let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let trace = Arc::clone(&calls);
                let builder = if fixed_entropy {
                    builder.helper(
                        "wp66_fixture_random",
                        Arc::new(move |_| {
                            trace.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            Ok(oxblade::value::Value::string("Wp66Demo"))
                        }),
                    )
                } else {
                    builder
                };
                let env = builder
                    .options(Options {
                        limits,
                        ..Options::default()
                    })
                    .structural_instrumentation(
                        StructuralInstrumentation::new(Registration::new("corpus.markers", "1"))
                            .markers(OPEN, CLOSE),
                    )?
                    .build();
                let run = |enabled| {
                    let request = RequestContext {
                        budget: Some(
                            RenderBudget::new(limits).with_extension(
                                StructuralRender::new()
                                    .markers(enabled)
                                    .strip_for_conformance(),
                            ),
                        ),
                        ..Default::default()
                    };
                    env.__adapter_prepare_response(ENTRY, [Default::default()], &request, None)
                        .map(oxblade::engine::__adapter_finalize_response)
                        .map(oxblade::engine::FinalizedResponse::into_response_bytes)
                };
                let off = run(false);
                let off_calls = calls.swap(0, std::sync::atomic::Ordering::Relaxed);
                let on = run(true);
                let same = match (&off, &on) {
                    (Ok(off), Ok(on)) => off == on,
                    (Err(off), Err(on)) => format!("{off:?}") == format!("{on:?}"),
                    _ => false,
                };
                let on_calls = calls.load(std::sync::atomic::Ordering::Relaxed);
                let expected_calls = usize::from(fixed_entropy);
                if !same || off_calls != expected_calls || on_calls != expected_calls {
                    return Err(format!(
                        "marker invariant: stock={off:?}, stripped={on:?}, calls={off_calls}/{on_calls}"
                    ).into());
                }
            } else {
                let html = builder.build().render(ENTRY, Default::default())?;
                io::stdout().lock().write_all(html.as_bytes())?;
            }
        }
        _ => {
            return Err(
                "expected compile FILE or render/markers FILE VIEW_ROOT COMPONENT_TAG".into(),
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
