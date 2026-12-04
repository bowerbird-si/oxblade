//! List, validate or render the checked-in conformance cases.

use oxblade_conformance::{default_cases_dir, load_cases};
use std::process::ExitCode;

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let list = match args.next().as_deref() {
        None | Some("--check") => false,
        Some("--list") => true,
        _ => return Err(usage()),
    };
    let filter = args.next();
    if args.next().is_some() || (filter.is_some() && (list || !cfg!(feature = "render"))) {
        return Err(usage());
    }
    let cases = load_cases(&default_cases_dir())?;
    if list {
        for case in &cases {
            println!("{}", case.id);
        }
    } else {
        #[cfg(feature = "render")]
        {
            if let Some(filter) = filter.as_deref()
                && !cases
                    .iter()
                    .any(|case| case.id == filter || case.id.split('/').next() == Some(filter))
            {
                return Err(format!("unknown fixture or group: {filter}"));
            }
            let report = oxblade_conformance::report(
                &cases,
                &oxblade_conformance::EnvironmentRenderer,
                filter.as_deref(),
            );
            for (group, counts) in report.groups {
                println!(
                    "{group}: {} pass, {} fail, {} skip",
                    counts.pass, counts.fail, counts.skip
                );
            }
            if !report.failures.is_empty() {
                return Err(report.failures.join("\n"));
            }
            return Ok(());
        }
    }
    eprintln!("Validated {} cases", cases.len());
    Ok(())
}

fn usage() -> String {
    "Usage: oxblade-conformance [--check [GROUP[/CASE]] | --list]".to_owned()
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
