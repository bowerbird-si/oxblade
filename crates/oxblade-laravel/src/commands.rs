use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use laravel::{
    Application,
    console::{Console, clap},
    container::Inject,
    view::{Html, TemplateError},
};
use oxblade::{
    ast::Template,
    check::{
        Checker, ComponentDefinition, Diagnostic, DiagnosticKind, Report, Resolver, Signature,
    },
    lexer::DirectiveTable,
    loader::component_views,
    parser,
    shape::{TypeDesc, TypeRegistry, shared_models, view_models},
    span::SourceMap,
};

use crate::{BladeEngine, RouteAliases, fail};

pub(crate) const COMPILE_ONLY: &str = "__oxblade_compile_only";

/// Starts checking the application's linked Blade view models.
pub fn check(app: &Application) -> BladeCheck<'_> {
    BladeCheck {
        app,
        aliases: None,
        namespaces: BTreeMap::new(),
    }
}

/// Configuration for a static Blade check.
pub struct BladeCheck<'a> {
    app: &'a Application,
    aliases: Option<&'a RouteAliases>,
    namespaces: BTreeMap<String, PathBuf>,
}

impl<'a> BladeCheck<'a> {
    /// Supplies the same alias table the render engine uses.
    pub fn routes(mut self, aliases: &'a RouteAliases) -> Self {
        self.aliases = Some(aliases);
        self
    }

    /// Adds a package source directory. Application overrides have priority.
    ///
    /// Laravel 0.2 does not expose namespace enumeration to the application or its finder.
    pub fn namespace(mut self, name: impl Into<String>, directory: impl Into<PathBuf>) -> Self {
        self.namespaces.insert(name.into(), directory.into());
        self
    }

    /// Checks the linked model roots and their includes and components.
    pub fn run(self) -> laravel::Result<CheckResult> {
        let root = self.app.config().app.resource_path("views");
        let files = discover(&root, &self.namespaces)?;
        let mut sources = SourceMap::new();
        let mut parsed = Templates::default();
        let mut parse_failures = Vec::new();
        let mut directives = DirectiveTable::new();
        directives.register_condition("feature");
        for (name, path) in files {
            let text = fs::read_to_string(&path)?;
            let id = sources
                .add(path.to_string_lossy(), &text)
                .ok_or_else(|| fail("view source exceeds span limits"))?;
            let result = parser::parse(id, &text, &directives);
            for (index, error) in result.errors.into_iter().enumerate() {
                parse_failures.push(Diagnostic {
                    id: format!("parse-{}-{index}", id.0),
                    code: "parse",
                    kind: DiagnosticKind::Error,
                    span: error.span.unwrap_or(result.template.span),
                    message: error.message,
                    notes: error.help.into_iter().collect(),
                    fix: None,
                    callers: Vec::new(),
                });
            }
            parsed.0.insert(name, result.template);
        }

        let mut registry = TypeRegistry::default();
        let shared: Vec<_> = shared_models()
            .map(|model| (model.describe)(&mut registry))
            .collect();
        let mut models: Vec<_> = view_models()
            .map(|model| (model.name, (model.describe)(&mut registry)))
            .collect();
        models.sort_by_key(|(name, _)| *name);
        let mut checker = Checker::new(&registry, &sources, &parsed);
        for shape in shared {
            let scope = checker.scope(shape);
            checker.shared.bindings.extend(scope.bindings);
            checker.shared.absent.extend(scope.absent);
        }
        checker.conditions.insert(
            "feature".to_owned(),
            Signature::new(vec![TypeDesc::String], TypeDesc::Bool),
        );
        if let Some(aliases) = self.aliases {
            for (&alias, &(handler, keys)) in &aliases.metadata {
                if let Some(route) = self
                    .app
                    .routes()
                    .iter()
                    .find(|route| route.handler == handler)
                {
                    let placeholders = route
                        .domain
                        .iter()
                        .map(String::as_str)
                        .chain(std::iter::once(route.uri.as_str()))
                        .flat_map(|pattern| pattern.split('{').skip(1))
                        .filter_map(|segment| segment.split_once('}').map(|(field, _)| field))
                        .map(|field| {
                            let name = field.trim_end_matches('?').trim_start_matches('*');
                            let (name, key) = name
                                .split_once(':')
                                .map_or((name, None), |(name, key)| (name, Some(key)));
                            let key = key.or_else(|| {
                                keys.iter()
                                    .find(|(param, _)| *param == name)
                                    .and_then(|(_, key)| *key)
                            });
                            oxblade::check::Placeholder {
                                name: name.to_owned(),
                                ty: TypeDesc::Any,
                                optional: field.ends_with('?'),
                                model_key: key.map(str::to_owned),
                            }
                        })
                        .collect();
                    checker.routes.insert(alias.to_owned(), placeholders);
                }
            }
        }

        let mut missing = Vec::new();
        let roots: Vec<_> = models
            .into_iter()
            .filter_map(|(name, shape)| {
                if let Some(template) = parsed.include(name) {
                    Some((template, checker.scope(shape)))
                } else {
                    missing.push(format!(
                        "no Blade source available for registered view model '{name}'"
                    ));
                    None
                }
            })
            .collect();
        let mut report =
            checker.check_views(roots.iter().map(|(template, scope)| (*template, scope)));
        report.diagnostics.splice(..0, parse_failures);
        Ok(CheckResult {
            report,
            sources,
            missing,
        })
    }
}

/// A checker report and its source locations.
pub struct CheckResult {
    /// Findings and PHP compatibility calls recorded during the check.
    pub report: Report,
    /// Sources referenced by the checker diagnostics.
    pub sources: SourceMap,
    missing: Vec<String>,
}

impl CheckResult {
    /// Whether all registered models were checked without errors.
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty() && self.report.is_clean()
    }

    /// Fails a test with the full source diagnostics.
    #[track_caller]
    pub fn assert_clean(&self) {
        assert!(self.is_clean(), "{self}");
    }
}

impl fmt::Display for CheckResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for missing in &self.missing {
            writeln!(formatter, "error: {missing}")?;
        }
        formatter.write_str(&self.report.render(&self.sources))
    }
}

#[derive(Default)]
struct Templates(BTreeMap<String, Template>);

impl Resolver for Templates {
    fn include(&self, name: &str) -> Option<&Template> {
        self.0.get(&logical_name(name))
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        component_views(name).iter().find_map(|name| {
            self.include(name).map(|template| ComponentDefinition {
                template: Some(template),
                ..Default::default()
            })
        })
    }
}

fn logical_name(name: &str) -> String {
    name.strip_suffix(".blade.html")
        .unwrap_or(name)
        .replace('/', ".")
}

fn discover(
    root: &Path,
    namespaces: &BTreeMap<String, PathBuf>,
) -> laravel::Result<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    for (name, path) in namespaces {
        scan(path, path, Some(name), &mut files)?;
    }
    scan(root, root, None, &mut files)?;
    Ok(files)
}

fn scan(
    root: &Path,
    directory: &Path,
    namespace: Option<&str>,
    files: &mut BTreeMap<String, PathBuf>,
) -> laravel::Result<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && root == directory => {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            scan(root, &path, namespace, files)?;
        } else if path.is_file()
            && let Ok(relative) = path.strip_prefix(root)
            && let Some(relative) = relative
                .to_str()
                .filter(|name| name.ends_with(".blade.html"))
        {
            let name = if let Some(namespace) = namespace {
                format!("{namespace}::{relative}")
            } else if let Some((package, view)) = relative
                .strip_prefix("vendor/")
                .and_then(|path| path.split_once('/'))
            {
                format!("{package}::{view}")
            } else {
                relative.to_owned()
            };
            files.insert(logical_name(&name), path);
        }
    }
    Ok(())
}

pub(crate) struct CommandEngine(pub(crate) Arc<BladeEngine>);

#[derive(clap::Parser)]
#[command(name = "blade:check")]
/// Check Blade templates against linked view models.
pub(crate) struct CheckCommand;

#[laravel::console::command]
impl CheckCommand {
    async fn handle(
        self,
        app: &Application,
        engine: Inject<CommandEngine>,
        console: &mut Console,
    ) -> laravel::Result<u8> {
        let mut check = check(app).routes(&engine.0.routes);
        for (name, directory) in &engine.0.namespaces {
            check = check.namespace(name, app.config().app.base_path.join(directory));
        }
        let result = check.run()?;
        let rendered = result.to_string();
        if !rendered.is_empty() {
            console.line(rendered);
        }
        console.line(format!(
            "Checked {} Blade templates",
            result.report.templates
        ));
        Ok(u8::from(!result.is_clean()))
    }
}

#[derive(clap::Parser)]
#[command(name = "blade:cache")]
/// Compile the application's Blade views.
pub(crate) struct CacheCommand;

#[laravel::console::command]
impl CacheCommand {
    async fn handle(
        self,
        app: &Application,
        engine: Inject<CommandEngine>,
        console: &mut Console,
    ) -> laravel::Result<()> {
        let count = compile_all(app, &engine.0)?;
        console.line(format!("Compiled {count} Blade templates"));
        Ok(())
    }
}

pub(crate) fn compile_all(app: &Application, engine: &BladeEngine) -> laravel::Result<usize> {
    let root = app.config().app.resource_path("views");
    let namespaces = engine
        .namespaces
        .iter()
        .map(|(name, path)| (name.clone(), app.config().app.base_path.join(path)))
        .collect();
    let mut names: BTreeSet<_> = discover(&root, &namespaces)?.into_keys().collect();
    names.extend(view_models().map(|view| logical_name(view.name)));
    for name in &names {
        let view = name.replace('.', "/");
        let explicit = format!("{view}.blade.html");
        let rendered = laravel::view::view(&explicit, ())
            .with_html(COMPILE_ONLY, Html::raw(""))
            .render()?;
        if !rendered.as_str().is_empty() {
            return Err(TemplateError::new(
                "view was handled by an engine without Blade compilation support",
                &explicit,
            )
            .into());
        }
    }
    Ok(names.len())
}
