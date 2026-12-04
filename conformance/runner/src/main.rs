//! List or validate the checked-in conformance cases.

use oxblade_conformance::{default_cases_dir, load_cases};
use std::process::ExitCode;

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let list = match (args.next().as_deref(), args.next()) {
        (None | Some("--check"), None) => false,
        (Some("--list"), None) => true,
        _ => return Err("Usage: oxblade-conformance [--check | --list]".to_owned()),
    };
    let cases = load_cases(&default_cases_dir())?;
    if list {
        for case in &cases {
            println!("{}", case.id);
        }
    }
    eprintln!("Validated {} cases", cases.len());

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
