#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    path::{Path, PathBuf},
};

fn scan(root: &Path, path: &Path, public_render: &regex::Regex, found: &mut Vec<String>) {
    if path.is_dir() {
        for entry in path.read_dir().unwrap() {
            scan(root, &entry.unwrap().path(), public_render, found);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let path_name = path.strip_prefix(root).unwrap().to_string_lossy();
        for entry in public_render.captures_iter(&fs::read_to_string(path).unwrap()) {
            found.push(format!("{path_name} {}", &entry[1]));
        }
    }
}

#[test]
fn public_render_source_inventory_matches_wp66() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let public_render = regex::Regex::new(
        r"(?m)^[ \t]*pub\s+(?:(?:async|const)\s+)?fn\s+(render\w*|nest|fragments(?:_if)?|prepare_response|finalize_response|markdown_mail)\b",
    ).unwrap();
    // In a standalone crates.io archive the other workspace crates and
    // decision record are absent. This is a workspace source guard.
    let Ok(inventory) =
        fs::read_to_string(root.join("design/decisions/wp66-structural-instrumentation.md"))
    else {
        return;
    };
    let mut documented: Vec<_> = inventory
        .lines()
        .filter_map(|line| {
            let row = line.strip_prefix("| `crates/")?.split_once("` |")?.0;
            Some(format!("crates/{row}"))
        })
        .collect();
    let mut found = Vec::new();
    for package in ["oxblade", "oxblade-laravel", "oxblade-mail"] {
        scan(
            &root,
            &root.join("crates").join(package).join("src"),
            &public_render,
            &mut found,
        );
    }
    documented.sort_unstable();
    found.sort_unstable();
    assert_eq!(
        found, documented,
        "classify and test every new public render entry point"
    );
}
