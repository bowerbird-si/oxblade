//! The oxblade PHP Blade migration command.

mod calls;
mod migration;
mod php;
mod reader;
mod report;
mod statements;

use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use oxblade as _;

use crate::{php::Config, report::Report};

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
        /// Destination directory for the .blade.html files.
        #[arg(long)]
        out: PathBuf,
        /// TOML mappings file. Defaults to oxblade-migrate.toml when present.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Write the JSON report to this path.
        #[arg(long)]
        report: Option<PathBuf>,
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
            report,
        } => {
            let config = match config {
                Some(path) => load_config(&path)?,
                None if Path::new("oxblade-migrate.toml").exists() => {
                    load_config(Path::new("oxblade-migrate.toml"))?
                }
                None => Config::default(),
            };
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
            let mut summary = Report::default();
            let root = src.is_dir().then_some(src.as_path());
            for file in files {
                let relative = match root {
                    Some(root) => file.strip_prefix(root)?,
                    None => Path::new(file.file_name().ok_or("input has no filename")?),
                };
                let input = String::from_utf8(read(&file)?)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                let (output, result, methods) =
                    migration::migrate(&input, &relative.to_string_lossy(), &config);
                let destination = out.join(relative).with_extension("html");
                if destination.exists()
                    && fs::canonicalize(&file)? == fs::canonicalize(&destination)?
                {
                    return Err(format!("refusing to overwrite input {}", file.display()).into());
                }
                write(&destination, output.as_bytes())?;
                summary.add(result, methods);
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
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("output is not a regular file: {}", path.display()),
        ));
    }
    fs::write(path, contents)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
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

#[cfg(test)]
mod tests;
