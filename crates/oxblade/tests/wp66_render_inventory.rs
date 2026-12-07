#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use syn::{ImplItem, Item, Signature, TraitItem, Visibility};

const INVENTORY: &str = "design/decisions/wp66-structural-instrumentation.md";
const PACKAGES: &[&str] = &["oxblade", "oxblade-laravel", "oxblade-mail"];

fn public(visibility: &Visibility) -> bool {
    matches!(visibility, Visibility::Public(_))
}

fn render_entry(signature: &Signature) -> bool {
    let name = signature.ident.to_string();
    name.starts_with("render")
        || name.starts_with("__adapter_render")
        || name.starts_with("__adapter_prepare")
        || matches!(
            name.as_str(),
            "nest"
                | "fragments"
                | "fragments_if"
                | "markdown_mail"
                | "__adapter_finalize_response"
                | "into_response"
                | "into_response_with_extension"
                | "into_response_bytes"
                | "write_marked"
                | "into_marked_html"
                | "forward_copy"
        )
}

fn add(found: &mut Vec<String>, owner: Option<&str>, signature: &Signature) {
    if render_entry(signature) {
        let name = &signature.ident;
        found.push(owner.map_or_else(|| name.to_string(), |owner| format!("{owner}::{name}")));
    }
}

fn collect(items: &[Item], found: &mut Vec<String>) {
    for item in items {
        match item {
            Item::Fn(item) if public(&item.vis) => add(found, None, &item.sig),
            Item::Impl(item) => {
                let owner = item.trait_.as_ref().map(|(_, path, _)| {
                    let trait_name = path.segments.last().unwrap().ident.to_string();
                    let ty = match item.self_ty.as_ref() {
                        syn::Type::Path(path) => {
                            path.path.segments.last().unwrap().ident.to_string()
                        }
                        _ => "<type>".into(),
                    };
                    format!("<{trait_name} for {ty}>")
                });
                for member in &item.items {
                    if let ImplItem::Fn(method) = member
                        && (public(&method.vis) || owner.is_some())
                    {
                        add(found, owner.as_deref(), &method.sig);
                    }
                }
            }
            Item::Trait(item) if public(&item.vis) => {
                let owner = item.ident.to_string();
                for member in &item.items {
                    if let TraitItem::Fn(method) = member {
                        add(found, Some(&owner), &method.sig);
                    }
                }
            }
            Item::Mod(item) => {
                let tests = item.attrs.iter().any(|attr| {
                    attr.path().is_ident("cfg")
                        && attr
                            .parse_args::<syn::Ident>()
                            .is_ok_and(|arg| arg == "test")
                });
                if !tests && let Some((_, items)) = &item.content {
                    collect(items, found);
                }
            }
            _ => {}
        }
    }
}

fn scan(root: &Path, path: &Path, found: &mut Vec<String>) -> Result<(), String> {
    let error = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if path.is_dir() {
        for entry in path.read_dir().map_err(|e| error(&e))? {
            scan(root, &entry.map_err(|e| error(&e))?.path(), found)?;
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let path_name = path.strip_prefix(root).map_err(|e| error(&e))?.display();
        let source = fs::read_to_string(path).map_err(|e| error(&e))?;
        let file = syn::parse_file(&source).map_err(|e| error(&e))?;
        let mut names = Vec::new();
        collect(&file.items, &mut names);
        found.extend(names.into_iter().map(|name| format!("{path_name} {name}")));
    } else if !path.exists() {
        return Err(format!("missing source directory: {}", path.display()));
    }
    Ok(())
}

fn check(root: &Path) -> Result<(), String> {
    let inventory = fs::read_to_string(root.join(INVENTORY))
        .map_err(|error| format!("cannot read WP66 inventory: {error}"))?;
    let mut documented: Vec<_> = inventory
        .lines()
        .filter_map(|line| {
            let row = line.strip_prefix("| `crates/")?.split_once("` |")?.0;
            Some(format!("crates/{row}"))
        })
        .collect();
    if documented.is_empty() {
        return Err("WP66 inventory has no entries".into());
    }
    let mut found = Vec::new();
    for package in PACKAGES {
        scan(
            root,
            &root.join("crates").join(package).join("src"),
            &mut found,
        )?;
    }
    documented.sort_unstable();
    found.sort_unstable();
    if found != documented {
        let actual: BTreeSet<_> = found.iter().collect();
        let expected: BTreeSet<_> = documented.iter().collect();
        let unlisted: Vec<_> = actual.difference(&expected).collect();
        let stale: Vec<_> = expected.difference(&actual).collect();
        return Err(format!(
            "classify and test every public render entry point: unlisted {unlisted:?}, stale {stale:?}\nsource entries: {}, inventory entries: {}",
            found.len(),
            documented.len(),
        ));
    }
    Ok(())
}

#[test]
fn public_render_source_inventory_matches_wp66() -> Result<(), String> {
    check(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

fn fixture() -> tempfile::TempDir {
    let tree = tempfile::tempdir().unwrap();
    let root = tree.path();
    for package in PACKAGES {
        fs::create_dir_all(root.join("crates").join(package).join("src")).unwrap();
    }
    fs::create_dir_all(root.join("design/decisions")).unwrap();
    fs::write(
        root.join(INVENTORY),
        "| `crates/oxblade/src/lib.rs render` | Clean |\n",
    )
    .unwrap();
    fs::write(root.join("crates/oxblade/src/lib.rs"), "pub fn render() {}").unwrap();
    check(root).unwrap();
    tree
}

#[test]
fn guard_rejects_unlisted_inherent_and_trait_methods() {
    let tree = fixture();
    let source = tree.path().join("crates/oxblade/src/added.rs");
    for extra in [
        "pub struct View; impl View { pub async fn render_extra(&self) {} }",
        "pub trait View { fn render_extra(&self); }",
        "pub mod nested { pub trait View { fn render_extra(&self) {} } }",
    ] {
        fs::write(&source, extra).unwrap();
        let error = check(tree.path()).unwrap_err();
        assert!(
            error.contains("unlisted")
                && error.contains("added.rs")
                && error.contains("render_extra"),
            "{error}"
        );
    }
}

#[test]
fn guard_requires_an_inventory_with_entries() {
    let tree = fixture();
    let path = tree.path().join(INVENTORY);
    fs::remove_file(&path).unwrap();
    assert!(
        check(tree.path())
            .unwrap_err()
            .contains("cannot read WP66 inventory")
    );
    for contents in ["", "# WP66 render inventory\n"] {
        fs::write(&path, contents).unwrap();
        assert!(
            check(tree.path())
                .unwrap_err()
                .contains("inventory has no entries")
        );
    }
}
