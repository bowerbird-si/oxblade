#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{
    fs,
    hint::black_box,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(not(feature = "memory"))]
use criterion::{BatchSize, Criterion};
use oxblade::{
    compile::Program,
    engine::Environment,
    error::Error,
    loader::{FilesystemLoader, Source},
    span::SourceMap,
};

#[cfg(feature = "memory")]
#[global_allocator]
static ALLOCATOR: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;

struct Compilation {
    programs: Vec<Arc<Program>>,
    sources: SourceMap,
}

impl Compilation {
    fn new(capacity: usize) -> Self {
        Self {
            programs: Vec::with_capacity(capacity),
            sources: SourceMap::new(),
        }
    }

    fn compile(
        &mut self,
        templates: &[Source],
        env: &Environment<FilesystemLoader>,
        mut on_error: impl FnMut(&Source, Error),
    ) {
        for source in templates {
            match env.compile_source(source, &mut self.sources) {
                Ok(program) => self.programs.push(program),
                Err(error) => on_error(source, error),
            }
        }
    }
}

fn template_paths(directory: &Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            template_paths(&path, paths)?;
        } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(".blade.html") {
            paths.push(path);
        }
    }
    Ok(())
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/cases");
    let mut paths = Vec::new();
    template_paths(&root, &mut paths).unwrap();
    paths.sort_unstable();
    assert!(
        !paths.is_empty(),
        "no conformance templates in {}",
        root.display()
    );
    let templates: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            Source::new(path.strip_prefix(&root).unwrap().to_string_lossy(), text)
        })
        .collect();
    let env = Environment::builder(FilesystemLoader::new(root))
        .alias_include("row", "fixtureRow")
        .unwrap()
        .directive("money", "{{ number_format({0}, 2) }} €")
        .unwrap()
        .directive("pair", "{{ {0} }}:{{ {1} }}")
        .unwrap()
        .directive_fn("badge", |args, out, _| {
            out.raw("<b>")?;
            out.escaped(args.string(0)?)?;
            out.raw("</b>")
        })
        .unwrap()
        .condition("weekend", |day: &str| matches!(day, "Sat" | "Sun"))
        .unwrap()
        .prepare_source(|source| source.replace("WP14_ORIGINAL", "WP14_PREPARED"))
        .precompiler(|source| source.replace("WP14_PREPARED", "WP14_COMPILED"))
        .build();
    let source_bytes: usize = templates.iter().map(|template| template.text.len()).sum();
    println!(
        "{} conformance templates, {source_bytes} source bytes",
        templates.len()
    );

    let mut preflight = Compilation::new(templates.len());
    preflight.compile(&templates, &env, |source, error| {
        eprintln!("{}: {error}", source.name);
    });
    let compiled_count = preflight.programs.len();
    drop(preflight);
    assert!(compiled_count > 0, "no conformance templates compiled");
    println!(
        "{compiled_count}/{} conformance templates compiled",
        templates.len()
    );

    #[cfg(not(feature = "memory"))]
    Criterion::default()
        .configure_from_args()
        .bench_function("compile/conformance", |b| {
            b.iter_batched_ref(
                || Compilation::new(templates.len()),
                |result| black_box(result).compile(&templates, &env, |_, _| {}),
                BatchSize::PerIteration,
            );
        })
        .final_summary();

    #[cfg(feature = "memory")]
    {
        let region = stats_alloc::Region::new(ALLOCATOR);
        let mut result = Compilation::new(compiled_count);
        result.compile(&templates, &env, |_, _| {});
        let Compilation { programs, sources } = result;
        drop(sources);
        assert_eq!(programs.len(), compiled_count);
        black_box(&programs);
        let live = region.change();
        let program_bytes = live.bytes_allocated - live.bytes_deallocated;
        drop(programs);
        let released = region.change();
        assert_eq!(released.bytes_allocated, released.bytes_deallocated);
        println!("{program_bytes} live program bytes across {compiled_count} templates");
    }
}
