//! Isolated compile and render worker for the upstream Blade corpus.

use std::{env, error::Error, fs, io, io::Write, path::Path, process::ExitCode, sync::Arc};

use oxblade::{
    compile::Program,
    engine::Environment,
    lexer::DirectiveTable,
    loader::{FilesystemLoader, Loader, Source},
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
        [mode, file, root, tag] if mode == "render" => {
            let tag = tag.to_str().ok_or("component tag is not UTF-8")?;
            let text = if tag.is_empty() {
                fs::read_to_string(file)?
            } else {
                format!("<x-{tag} />")
            };
            let views = Views {
                entry: Source::new(Path::new(file).to_string_lossy(), text),
                files: FilesystemLoader::new(root),
            };
            let instant: jiff::ZonedDateTime = "2026-12-04T10:00:00+00:00[UTC]".parse()?;
            let env = Environment::builder(views)
                .clock(Arc::new(move || instant.clone()))
                .build();
            let html = env.render(ENTRY, Default::default())?;
            io::stdout().lock().write_all(html.as_bytes())?;
        }
        _ => return Err("expected compile FILE or render FILE VIEW_ROOT COMPONENT_TAG".into()),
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
