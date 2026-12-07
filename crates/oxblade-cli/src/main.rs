//! The oxblade PHP Blade migration command.

mod analysis;
mod calls;
mod destination;
mod diff;
mod flow;
mod lang;
mod lang_parser;
mod merge;
mod migration;
mod object_sources;
mod php;
mod proxies;
mod reader;
mod renames;
mod report;
mod statements;
mod work;

use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use oxblade as _;

use crate::{destination::Destination, php::Config, renames::Preset, report::Report};

#[derive(Parser)]
#[command(
    name = "oxblade",
    about = "Migrate PHP Blade templates to oxblade",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Migrate a .blade.php file or a directory of views.
    Migrate {
        /// PHP Blade input file or root directory.
        src: PathBuf,
        /// Destination for the .blade.html files and initial .blade.rs skeletons.
        #[arg(long)]
        out: PathBuf,
        /// TOML mappings file. Defaults to oxblade-migrate.toml when present.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Apply an opt-in migration preset.
        #[arg(long, value_enum)]
        preset: Option<Preset>,
        /// Replay changes from two Git commits on already-migrated templates.
        #[arg(long, value_name = "OLD..NEW")]
        diff: Option<String>,
        /// Write the JSON report to this path.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Export a Laravel lang directory as oxblade JSON dictionaries.
    Lang {
        /// Laravel lang directory containing locale directories and JSON files.
        src: PathBuf,
        /// Destination for the exported dictionaries.
        #[arg(long)]
        out: PathBuf,
    },
    /// Print a Markdown summary for a JSON migration report.
    Report {
        /// JSON migration report created by migrate.
        json: PathBuf,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("oxblade: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), Box<dyn Error>> {
    match command {
        Command::Lang { src, out } => {
            let count = lang::migrate(&src, &out)?;
            eprintln!("{count} language file(s) exported");
        }
        Command::Report { json } => {
            let report: Report = serde_json::from_slice(&read(&json)?)?;
            io::stdout()
                .lock()
                .write_all(report.markdown().as_bytes())?;
        }
        Command::Migrate {
            src,
            out,
            config,
            preset,
            diff,
            report,
        } => {
            let mut summary = Report::default();
            if let Some(revisions) = diff {
                let conflicts = diff::replay(
                    &revisions,
                    &src,
                    &out,
                    config.as_deref(),
                    preset,
                    report.as_ref().map(|_| &mut summary),
                )?;
                if let Some(path) = report {
                    write(&path, &serde_json::to_vec_pretty(&summary)?)?;
                }
                if conflicts != 0 {
                    return Err(format!("{conflicts} view(s) with conflicts").into());
                }
                return Ok(());
            }
            let mut config = match config {
                Some(path) => load_config(&path)?,
                None if Path::new("oxblade-migrate.toml").exists() => {
                    load_config(Path::new("oxblade-migrate.toml"))?
                }
                None => Config::default(),
            }
            .resolve(preset)?;
            let files = input_files(&src)?;
            if let Some(path) = &report
                && path.exists()
            {
                let report_path = fs::canonicalize(path)?;
                for input in &files {
                    if fs::canonicalize(input)? == report_path {
                        return Err(
                            format!("refusing to overwrite input {}", input.display()).into()
                        );
                    }
                }
            }
            // Named slots enter a different template through its view data.
            for path in &files {
                let input = read(path)?;
                let input = std::str::from_utf8(&input)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                config
                    .view_bindings
                    .extend(input, &config.extensions.rename);
            }
            let sources = if report.is_some() {
                work::Sources::project(&src)?
            } else {
                work::Sources::default()
            };
            let root = src.is_dir().then_some(src.as_path());
            let output_root = Destination::open(&out)?;
            for file in files {
                let relative = match root {
                    Some(root) => file.strip_prefix(root)?,
                    None => Path::new(file.file_name().ok_or("input has no filename")?),
                };
                let input = String::from_utf8(read(&file)?)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                let (output, result, calls) =
                    migration::migrate(&input, &relative.to_string_lossy(), &config);
                let destination = relative.with_extension("html");
                output_root.write(&destination, output.as_bytes(), true)?;
                output_root.write(
                    &destination.with_extension("rs"),
                    result.skeleton.as_bytes(),
                    false,
                )?;
                summary.add(result, calls, &sources, &config);
            }
            if let Some(path) = report {
                write(&path, &serde_json::to_vec_pretty(&summary)?)?;
            }
            eprintln!(
                "{} files, {} converted, {} pending",
                summary.files.len(),
                summary.converted,
                summary.pending
            );
        }
    }
    Ok(())
}

fn load_config(path: &Path) -> Result<Config, Box<dyn Error>> {
    let source = String::from_utf8(read(path)?)?;
    toml::from_str(&source).map_err(|error| format!("{}: {error}", path.display()).into())
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
}

fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "output has no filename"))?;
    Destination::open(path.parent().unwrap_or_else(|| Path::new(".")))?.write(
        Path::new(name),
        contents,
        true,
    )
}

fn input_files(source: &Path) -> io::Result<Vec<PathBuf>> {
    if source.is_file() && is_blade(source) {
        return Ok(vec![source.into()]);
    }
    if !source.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "expected a .blade.php file or directory: {}",
                source.display()
            ),
        ));
    }
    let mut files = Vec::new();
    let mut dirs = vec![source.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push(entry.path());
            } else if ty.is_file() && is_blade(&entry.path()) {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

fn is_blade(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".blade.php"))
}

// The CLI value parser for `--preset`. Kept here so `renames` doesn't depend on clap (the fuzz
// target includes it by path).
impl clap::ValueEnum for Preset {
    fn value_variants<'a>() -> &'a [Self] {
        &[Self::Livewire]
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(match self {
            Self::Livewire => clap::builder::PossibleValue::new("livewire"),
        })
    }
}

#[cfg(test)]
mod tests;
