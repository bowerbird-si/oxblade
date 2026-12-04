//! Loads and compares oxblade's Laravel-generated fixtures.

use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// A successful render or an intentional render failure.
#[derive(Debug, PartialEq, Eq)]
pub enum Expected {
    /// Exact HTML bytes, including whitespace and the final line ending.
    Html(Vec<u8>),
    /// The PHP exception class used as a fixture-level failure category.
    Error(String),
}

/// The view names and bytes available to an adapter in addition to the main template.
#[derive(Debug)]
pub struct View {
    /// Path relative to the case's `views/`, with its Blade extension.
    pub path: PathBuf,
    /// Rust Blade source.
    pub template: String,
}

/// A self-contained pair of PHP and Rust Blade templates and their shared input.
#[derive(Debug)]
pub struct Case {
    /// The stable `group/name` identifier.
    pub id: String,
    /// The Rust Blade entry point, registered as `template`.
    pub template: String,
    /// Additional Rust Blade views local to this case.
    pub views: Vec<View>,
    /// View data with tagged values intact for conversion by the adapter.
    pub data: Map<String, Value>,
    /// Request and fixture setup supplied to the adapter.
    pub setup: Map<String, Value>,
    /// The required render outcome.
    pub expected: Expected,
}

/// The in-repository fixture directory.
pub fn default_cases_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../cases")
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn source(path: &Path) -> Result<String, String> {
    String::from_utf8(read(path)?).map_err(|error| format!("{}: {error}", path.display()))
}

fn object(path: &Path) -> Result<Map<String, Value>, String> {
    match serde_json::from_slice(&read(path)?) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(_) => Err(format!("{}: expected a JSON object", path.display())),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let list = fs::read_dir(path).and_then(|entries| entries.collect::<Result<Vec<_>, _>>());
    let mut list = list.map_err(|error| format!("{}: {error}", path.display()))?;
    list.sort_by_key(fs::DirEntry::file_name);
    Ok(list)
}

fn directories(path: &Path) -> Result<Vec<PathBuf>, String> {
    entries(path)?
        .into_iter()
        .map(|entry| {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => Ok(path),
                Ok(_) => Err(format!("{}: expected a directory", path.display())),
                Err(error) => Err(format!("{}: {error}", path.display())),
            }
        })
        .collect()
}

fn directory_name(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{}: expected a UTF-8 directory name", path.display()))
}

fn load_views(root: &Path, relative: &Path, views: &mut Vec<View>) -> Result<(), String> {
    for entry in entries(&root.join(relative))? {
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let relative = relative.join(entry.file_name());
        if kind.is_dir() {
            load_views(root, &relative, views)?;
            continue;
        }
        let name = directory_name(&path)?;
        if !kind.is_file() || !(name.ends_with(".blade.php") || name.ends_with(".blade.html")) {
            return Err(format!("{}: expected a Blade view file", path.display()));
        }
        if name.ends_with(".blade.php") {
            source(&path)?;
            if !path.with_extension("html").is_file() {
                return Err(format!(
                    "{}: missing Rust Blade counterpart",
                    path.display()
                ));
            }
        } else {
            if !path.with_extension("php").is_file() {
                return Err(format!("{}: missing PHP Blade counterpart", path.display()));
            }
            views.push(View {
                path: relative,
                template: source(&path)?,
            });
        }
    }
    Ok(())
}

fn load_case(path: &Path, id: String) -> Result<Case, String> {
    source(&path.join("template.blade.php"))?;
    let template = source(&path.join("template.blade.html"))?;
    let data = object(&path.join("data.json"))?;
    let setup_path = path.join("setup.json");
    let setup = if setup_path.exists() {
        object(&setup_path)?
    } else {
        Map::new()
    };

    let html = read(&path.join("expected.html"))?;
    let expected = match setup.get("expected_error") {
        None => Expected::Html(html),
        Some(Value::String(class)) if !class.is_empty() && html.is_empty() => {
            Expected::Error(class.clone())
        }
        Some(_) => {
            return Err(format!(
                "{id}: expected_error requires a class and empty HTML"
            ));
        }
    };

    let mut views = Vec::new();
    let views_dir = path.join("views");
    if views_dir.exists() {
        load_views(&views_dir, Path::new(""), &mut views)?;
    }

    Ok(Case {
        id,
        template,
        views,
        data,
        setup,
        expected,
    })
}

/// Load and validate all cases in stable `group/name` order.
pub fn load_cases(root: &Path) -> Result<Vec<Case>, String> {
    let mut cases = Vec::new();
    for group in directories(root)? {
        let group_name = directory_name(&group)?;
        let children = directories(&group)?;
        if children.is_empty() {
            return Err(format!("{}: no cases found", group.display()));
        }
        for path in children {
            let id = format!("{group_name}/{}", directory_name(&path)?);
            cases.push(load_case(&path, id)?);
        }
    }
    if cases.is_empty() {
        return Err(format!("{}: no cases found", root.display()));
    }
    Ok(cases)
}

/// The WP09 adapter builds an `Environment` per case and calls its public render API.
#[cfg(feature = "render")]
pub trait Renderer {
    /// Render the named template with this case's private view loader and fixture data.
    ///
    /// For an intentional failure, map the engine's error to the corresponding fixture class.
    /// Return adapter/setup errors through the outer `Result`.
    fn render(&self, case: &Case) -> Result<Expected, String>;
}

/// Compare each render outcome and report all mismatches together.
#[cfg(feature = "render")]
pub fn check(cases: &[Case], renderer: &impl Renderer) -> Result<(), String> {
    let mut failures = Vec::new();
    for case in cases {
        match renderer.render(case) {
            Ok(actual) if actual == case.expected => {}
            Ok(Expected::Html(actual)) => match &case.expected {
                Expected::Html(expected) => {
                    let offset = actual
                        .iter()
                        .zip(expected)
                        .position(|(actual, expected)| actual != expected)
                        .unwrap_or(actual.len().min(expected.len()));
                    failures.push(format!(
                        "{}: byte {offset} differs (Laravel: {:?}, oxblade: {:?}; lengths: {} / {})",
                        case.id,
                        expected.get(offset),
                        actual.get(offset),
                        expected.len(),
                        actual.len(),
                    ));
                }
                Expected::Error(class) => failures.push(format!(
                    "{}: expected {class}, rendered {} bytes",
                    case.id,
                    actual.len()
                )),
            },
            Ok(Expected::Error(class)) => failures.push(format!(
                "{}: got {class}, expected {:?}",
                case.id, case.expected
            )),
            Err(error) => failures.push(format!("{}: {error}", case.id)),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::{default_cases_dir, load_cases};

    #[test]
    fn checked_in_corpus_is_complete() {
        let cases = load_cases(&default_cases_dir()).unwrap();
        assert!(cases.len() >= 200, "found only {} cases", cases.len());
    }
    #[cfg(feature = "render")]
    #[test]
    fn comparator_reports_line_ending_drift_and_checks_declared_errors() {
        use super::{Case, Expected, Renderer, check};

        struct ExampleRenderer;

        impl Renderer for ExampleRenderer {
            fn render(&self, case: &Case) -> Result<Expected, String> {
                if case.id == "test/expected-error" {
                    Ok(Expected::Error("ErrorException".to_owned()))
                } else {
                    Ok(Expected::Html(b"line\n".to_vec()))
                }
            }
        }

        let example = |id: &str, expected| Case {
            id: id.to_owned(),
            template: String::new(),
            views: Vec::new(),
            data: Default::default(),
            setup: Default::default(),
            expected,
        };
        let cases = [
            example("test/line-ending", Expected::Html(b"line\r\n".to_vec())),
            example(
                "test/expected-error",
                Expected::Error("ErrorException".to_owned()),
            ),
        ];

        assert_eq!(
            check(&cases, &ExampleRenderer).unwrap_err(),
            "test/line-ending: byte 4 differs (Laravel: Some(13), oxblade: Some(10); lengths: 6 / 5)"
        );
    }
}
