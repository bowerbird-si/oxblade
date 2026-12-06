//! Loads and compares oxblade's Laravel-generated fixtures.

#[cfg(feature = "render")]
mod adapter;
#[cfg(feature = "render")]
pub use adapter::{
    EnvironmentRenderer, fixture_check_errors, fixture_render_diagnostic, render_at_work_limit,
};

/// Renders the corpus with the structural compiler installed.
#[cfg(feature = "render")]
pub struct MarkersRenderer {
    /// Leave the marker flag at its default, or set it explicitly.
    pub enabled: Option<bool>,
    /// Enable request-local smart-key frames.
    pub keys: bool,
}

#[cfg(feature = "render")]
impl Renderer for MarkersRenderer {
    fn render(&self, case: &Case) -> Result<Expected, String> {
        self.render_at_work_limit(case, None)
    }
}

#[cfg(feature = "render")]
impl MarkersRenderer {
    /// Render with a work ceiling and the configured instrumentation flags.
    pub fn render_at_work_limit(
        &self,
        case: &Case,
        work_limit: Option<usize>,
    ) -> Result<Expected, String> {
        adapter::render_with_fixture_config(case, work_limit, register_structural, |request| {
            self.configure_request(request);
        })
    }
    /// Returns the complete render diagnostic with structural instrumentation registered.
    pub fn render_diagnostic(&self, case: &Case) -> Result<Option<String>, String> {
        adapter::fixture_render_diagnostic_with_config(case, register_structural, |request| {
            self.configure_request(request);
        })
    }

    fn configure_request(&self, request: &mut oxblade::engine::RequestContext<'_>) {
        use oxblade::{
            engine::{Limits, RenderBudget},
            extend::{StructuralFrameState, StructuralRender},
        };
        if self.enabled.is_some() || self.keys {
            let mut flags = StructuralRender::new();
            if let Some(enabled) = self.enabled {
                flags = flags.markers(enabled);
            }
            if self.keys {
                flags = flags.frames(true).frame_state(StructuralFrameState::new());
            }
            request.budget = Some(
                request
                    .budget
                    .take()
                    .unwrap_or_else(|| RenderBudget::new(Limits::default()))
                    .with_extension(flags.strip_for_conformance()),
            );
        }
    }
}

/// Returns the fixture checker errors with structural instrumentation registered.
#[cfg(feature = "render")]
pub fn registered_fixture_check_errors(case: &Case) -> Result<Vec<String>, String> {
    adapter::checker::check_errors_with_fixture_config(case, register_structural)
}

#[cfg(feature = "render")]
fn register_structural<'case>(
    builder: oxblade::engine::EnvironmentBuilder<adapter::CaseLoader<'case>>,
) -> Result<oxblade::engine::EnvironmentBuilder<adapter::CaseLoader<'case>>, String> {
    builder
        .structural_instrumentation(
            fixture_markers().smart_keys(
                oxblade::extend::MountSelection::default()
                    .directive("mount")
                    .observe_attribute("wire:key"),
            ),
        )
        .map_err(|error| error.to_string())
}

#[cfg(feature = "render")]
fn fixture_markers() -> oxblade::extend::StructuralInstrumentation {
    use oxblade::{extend::StructuralInstrumentation, region::Registration};
    StructuralInstrumentation::new(Registration::new("fixture.markers", "1"))
        .markers("<!--fixture-open-->", "<!--fixture-close-->")
}

// The v0.3.3 differential includes the fixture adapter against the old
// crate. Only the current runner has explicit response preparation.
#[cfg(feature = "render")]
fn render_fixture_layers<'a>(
    env: &oxblade::engine::Environment<impl oxblade::loader::Loader>,
    name: &str,
    data: oxblade::value::ValueMap<'a>,
    request: &oxblade::engine::RequestContext<'a>,
    fragment: Option<&str>,
) -> oxblade::error::Result<String> {
    if request
        .extension::<oxblade::extend::StructuralRender>()
        .is_some()
    {
        env.__adapter_prepare_response(name, [data], request, fragment)
            .map(|response| {
                String::from_utf8(
                    oxblade::engine::__adapter_finalize_response(response).into_response_bytes(),
                )
                .unwrap_or_else(|error| panic!("Blade response is UTF-8: {error}"))
            })
    } else {
        env.render_layers(name, [data], request, fragment)
    }
}

// The shared fixture adapter also compiles against v0.3.3, which has no
// echo-source registration. Keep the current engine call on this side.
#[cfg(feature = "render")]
fn register_fixture_echo_source<L: oxblade::loader::Loader>(
    builder: oxblade::engine::EnvironmentBuilder<L>,
    unused: bool,
) -> oxblade::engine::EnvironmentBuilder<L> {
    use oxblade::region::Registration;
    if unused {
        builder.echo_source(
            Registration::new("conformance.unused-echo-source", "1"),
            |_| Ok(None),
        )
    } else {
        builder.echo_source(Registration::new("fixture.echo", "1"), |source| {
            // The migration CLI wraps the untyped variable in `php::echo`.
            let rewritten = matches!(source.trim(), "echo_source" | "php::echo(echo_source)");
            Ok(rewritten.then(|| "'ECHO_SOURCE_REWRITTEN'".to_owned()))
        })
    }
}

use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// A successful render or an intentional render failure.
#[derive(Debug, PartialEq, Eq)]
pub enum Expected {
    /// Exact HTML bytes, including whitespace and the final line ending.
    Html(Vec<u8>),
    /// A PHP exception class or an exact oxblade diagnostic for a documented divergence.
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
    /// Location of case-local files such as language dictionaries.
    pub path: PathBuf,
    /// The Rust Blade entry point, registered as `template`.
    pub template: String,
    /// Additional Rust Blade views local to this case.
    pub views: Vec<View>,
    /// Prepended views in lookup order, with paths relative to their own roots.
    pub prepended_views: Vec<(PathBuf, Vec<View>)>,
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
    let expected = match (
        setup.get("expected_error"),
        setup.get("expected_render_error"),
    ) {
        (None, None) => Expected::Html(html),
        (Some(Value::String(class)), None) if !class.is_empty() && html.is_empty() => {
            Expected::Error(class.clone())
        }
        (None, Some(Value::String(message))) if !message.is_empty() => {
            Expected::Error(message.clone())
        }
        _ => {
            return Err(format!(
                "{id}: expected_error requires a class and empty HTML; expected_render_error requires an exact engine error and no expected_error"
            ));
        }
    };

    let mut views = Vec::new();
    let views_dir = path.join("views");
    if views_dir.exists() {
        load_views(&views_dir, Path::new(""), &mut views)?;
    }

    let mut prepended_views = Vec::new();
    if let Some(locations) = setup.get("prepend_locations") {
        let locations = locations
            .as_array()
            .ok_or_else(|| format!("{id}: prepend_locations must be an array"))?;
        for location in locations.iter().rev() {
            let directory = location
                .as_str()
                .map(Path::new)
                .filter(|path| {
                    !path.as_os_str().is_empty()
                        && path
                            .components()
                            .all(|part| matches!(part, std::path::Component::Normal(_)))
                })
                .ok_or_else(|| {
                    format!("{id}: prepend_locations requires case-relative directories")
                })?;
            let mut views = Vec::new();
            load_views(&path.join(directory), Path::new(""), &mut views)?;
            prepended_views.push((directory.to_owned(), views));
        }
    }

    Ok(Case {
        id,
        path: path.to_owned(),
        template,
        views,
        prepended_views,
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
    /// For an intentional failure, return the corresponding fixture class or diagnostic.
    /// Return adapter/setup errors through the outer `Result`.
    fn render(&self, case: &Case) -> Result<Expected, String>;
}

/// Counts successful, failing, and skipped comparisons.
#[cfg(feature = "render")]
#[derive(Debug, Default)]
pub struct Counts {
    /// Cases matching the PHP oracle.
    pub pass: usize,
    /// Cases differing from the PHP oracle or failing to render.
    pub fail: usize,
    /// Cases excluded by the supplied filter.
    pub skip: usize,
}

/// Comparison results grouped by the first part of the fixture ID.
#[cfg(feature = "render")]
#[derive(Debug, Default)]
pub struct Report {
    /// Counts in stable group order.
    pub groups: std::collections::BTreeMap<String, Counts>,
    /// Diagnostics in fixture order.
    pub failures: Vec<String>,
}

/// Compare each render outcome and count the results by fixture group.
#[cfg(feature = "render")]
pub fn report(cases: &[Case], renderer: &impl Renderer, filter: Option<&str>) -> Report {
    let mut report = Report::default();
    for case in cases {
        let group = case.id.split('/').next().unwrap_or(&case.id);
        let counts = report.groups.entry(group.to_owned()).or_default();
        if filter.is_some_and(|filter| filter != group && filter != case.id) {
            counts.skip += 1;
            continue;
        }
        let failure = match renderer.render(case) {
            Ok(actual) if actual == case.expected => None,
            Ok(Expected::Html(actual)) => Some(match &case.expected {
                Expected::Html(expected) => {
                    let offset = actual
                        .iter()
                        .zip(expected)
                        .position(|(actual, expected)| actual != expected)
                        .unwrap_or(actual.len().min(expected.len()));
                    format!(
                        "{}: byte {offset} differs (Laravel: {:?}, oxblade: {:?}; lengths: {} / {})",
                        case.id,
                        expected.get(offset),
                        actual.get(offset),
                        expected.len(),
                        actual.len(),
                    )
                }
                Expected::Error(class) => format!(
                    "{}: expected {class}, rendered {} bytes",
                    case.id,
                    actual.len()
                ),
            }),
            Ok(Expected::Error(class)) => Some(format!(
                "{}: got {class}, expected {:?}",
                case.id, case.expected
            )),
            Err(error) => Some(format!("{}: {error}", case.id)),
        };
        if let Some(failure) = failure {
            counts.fail += 1;
            report.failures.push(failure);
        } else {
            counts.pass += 1;
        }
    }
    report
}

/// Compare each render outcome and report all mismatches together.
#[cfg(feature = "render")]
pub fn check(cases: &[Case], renderer: &impl Renderer) -> Result<(), String> {
    let report = report(cases, renderer, None);
    if report.failures.is_empty() {
        Ok(())
    } else {
        Err(report.failures.join("\n"))
    }
}

#[cfg(feature = "render")]
fn shared_section_state() -> oxblade::engine::RenderState {
    oxblade::engine::RenderState::with_shared_sections()
}

#[cfg(feature = "render")]
fn fixture_expansion_error() -> oxblade::error::Error {
    oxblade::error::LimitDiagnostic::Expansion.error(None)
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
            path: std::path::PathBuf::new(),
            id: id.to_owned(),
            template: String::new(),
            views: Vec::new(),
            prepended_views: Vec::new(),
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
