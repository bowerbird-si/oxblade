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
        Checker, ClassComponentCheck, ComponentDefinition, Diagnostic, DiagnosticKind, Report,
        Resolver, Scope, Signature,
    },
    engine::Environment,
    loader::Source,
    shape::{TypeDesc, TypeRegistry, shared_models, view_models},
    span::{SourceMap, Span},
};

use crate::{
    BladeEngine, RouteAliases, fail,
    finder::{FinderLoader, location_namespace},
};

pub(crate) const COMPILE_ONLY: &str = "__oxblade_compile_only";

/// Starts checking the application's linked Blade view models.
pub fn check(app: &Application) -> BladeCheck<'_> {
    BladeCheck {
        app,
        aliases: None,
        engine: None,
        namespaces: BTreeMap::new(),
    }
}

/// Configuration for a static Blade check.
pub struct BladeCheck<'a> {
    app: &'a Application,
    aliases: Option<&'a RouteAliases>,
    engine: Option<&'a BladeEngine>,
    namespaces: BTreeMap<String, PathBuf>,
}

impl<'a> BladeCheck<'a> {
    /// Supplies the same alias table the render engine uses.
    pub fn routes(mut self, aliases: &'a RouteAliases) -> Self {
        self.aliases = Some(aliases);
        self
    }

    /// Uses the render engine's extension registrations, routes and source catalogue.
    ///
    /// Boot the application before running the check to include package registrations.
    pub fn engine(mut self, engine: &'a BladeEngine) -> Self {
        self.engine = Some(engine);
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
        let config = self.app.config();
        let base = &config.app.base_path;
        let root = config.app.resource_path("views");
        let engine = self.engine;
        let aliases = self
            .aliases
            .or_else(|| engine.map(|engine| engine.routes.as_ref()));
        let locations = engine
            .map(|engine| resolve_paths(base, &engine.locations))
            .unwrap_or_default();
        let mut namespaces = engine
            .map(|engine| resolve_namespaces(base, engine))
            .unwrap_or_default();
        namespaces.extend(self.namespaces);
        let prepended = engine
            .map(|engine| resolve_paths(base, &engine.prepended_locations))
            .unwrap_or_default();
        let files = discover(&root, &namespaces, &locations)?;
        let overrides = discover_prepended(&prepended)?;
        let mut entry_inputs = Vec::new();
        let mut inputs = BTreeMap::new();
        if let Some(engine) = engine {
            for (name, text) in &engine.catalogue {
                inputs.insert(logical_name(name), Source::new(name, *text));
            }
        }
        for (explicit, path) in files {
            let name = logical_name(&explicit);
            let canonical = explicit_view_name(&name) == explicit;
            let shadowed = overrides.contains_key(&name);
            if !canonical || shadowed {
                // Both the literal filename and a shadowed app entry remain reachable
                // through the framework, even if a nested lookup selects another file.
                if root.join(&explicit) == path && !explicit.contains("::") {
                    entry_inputs.push((if canonical { name } else { explicit }, path));
                    continue;
                }
                if shadowed {
                    continue;
                }
            }
            inputs.insert(
                name,
                Source::new(path.to_string_lossy(), fs::read_to_string(&path)?),
            );
        }
        for (name, path) in overrides {
            inputs.insert(
                name,
                Source::new(path.to_string_lossy(), fs::read_to_string(&path)?),
            );
        }
        let entry_inputs = entry_inputs
            .into_iter()
            .map(|(name, path)| {
                let text = fs::read_to_string(&path)?;
                Ok((name, Source::new(path.to_string_lossy(), text)))
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut sources = SourceMap::new();
        let mut parse_failures = Vec::new();
        let builder = Environment::builder(FinderLoader::for_check())
            .condition_helper("feature")
            .map_err(|error| fail(crate::finder::message(&error)))?
            .debug_directives(config.app.debug);
        let env = match engine {
            Some(engine) => engine
                .configure(builder)
                .map_err(|error| fail(crate::finder::message(&error)))?,
            None => builder,
        }
        .build();
        let mut parsed = Templates {
            views: BTreeMap::new(),
            callback_scopes: BTreeMap::new(),
            classes: BTreeMap::new(),
            namespaces: &namespaces,
            aliases,
            env: &env,
        };
        let mut entry_templates = BTreeMap::new();
        let inputs = inputs
            .into_iter()
            .map(|(name, source)| (false, name, source))
            .chain(
                entry_inputs
                    .into_iter()
                    .map(|(name, source)| (true, name, source)),
            );
        for (entry, name, source) in inputs {
            let result = match env.parse_source(&source, &mut sources) {
                Ok(result) => result,
                Err(error) => {
                    let span = match error.span {
                        Some(span) if sources.source(span.file).is_some() => span,
                        _ => {
                            let file = sources
                                .add(source.name.as_str(), source.text.as_ref())
                                .ok_or_else(|| fail("view source exceeds span limits"))?;
                            Span::new(file, 0, 0)
                        }
                    };
                    parse_failures.push(parse_diagnostic(&name, 0, span, error));
                    continue;
                }
            };
            for (index, error) in result.errors.into_iter().enumerate() {
                parse_failures.push(parse_diagnostic(
                    &name,
                    index,
                    error.span.unwrap_or(result.template.span),
                    error,
                ));
            }
            if entry {
                entry_templates.insert(name, result.template);
            } else {
                parsed.views.insert(name, result.template);
            }
        }

        let mut registry = TypeRegistry::default();
        let shared: Vec<_> = shared_models()
            .map(|model| (model.describe)(&mut registry))
            .collect();
        let mut models: Vec<_> = view_models()
            .map(|model| (model.name, (model.describe)(&mut registry)))
            .collect();
        models.sort_by_key(|(name, _)| *name);
        let callback_shapes: BTreeMap<_, _> = parsed
            .views
            .keys()
            .map(|name| (name.clone(), env.view_shapes(name, &mut registry)))
            .collect();
        parsed.classes = env.class_component_checks(&mut registry);
        let scopes = Checker::new(&registry, &sources, &());
        parsed.callback_scopes = callback_shapes
            .into_iter()
            .map(|(name, shapes)| {
                let scopes = shapes
                    .into_iter()
                    .map(|shape| scopes.scope(shape))
                    .collect();
                (name, scopes)
            })
            .collect();
        let mut checker = Checker::new(&registry, &sources, &parsed);
        for shape in shared {
            let scope = checker.scope(shape);
            checker.shared.overlay(&scope);
        }
        checker.conditions.insert(
            "feature".to_owned(),
            Signature::new(vec![TypeDesc::String], TypeDesc::Bool),
        );
        env.configure_checker(&mut checker);
        if let Some(aliases) = aliases {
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
                if let Some(template) = entry_templates
                    .get(name)
                    .or_else(|| entry_templates.get(&logical_name(name)))
                    .or_else(|| parsed.include(name))
                {
                    let mut scope = checker.scope(shape);
                    for added in parsed.view_scopes(name) {
                        scope.overlay(added);
                    }
                    Some((template, scope))
                } else {
                    missing.push(format!(
                        "no Blade source available for registered view model '{name}'"
                    ));
                    None
                }
            })
            .collect();
        let untyped = parsed
            .views
            .iter()
            .chain(entry_templates.iter())
            .map(|(name, template)| (name.as_str(), template));
        let mut report = checker.check_views_with_classes(
            roots.iter().map(|(template, scope)| (*template, scope)),
            untyped,
            parsed.classes.keys().map(String::as_str),
        );
        report.diagnostics.splice(..0, parse_failures);
        Ok(CheckResult {
            report,
            sources,
            missing,
        })
    }
}

fn parse_diagnostic(
    name: &str,
    index: usize,
    span: Span,
    error: oxblade::error::Error,
) -> Diagnostic {
    Diagnostic {
        id: format!("parse-{name}-{index}"),
        code: "parse",
        kind: DiagnosticKind::Error,
        span,
        message: error.message,
        notes: error.help.into_iter().collect(),
        fix: None,
        callers: Vec::new(),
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

struct Templates<'a> {
    views: BTreeMap<String, Template>,
    callback_scopes: BTreeMap<String, Vec<Scope>>,
    classes: BTreeMap<String, ClassComponentCheck>,
    namespaces: &'a BTreeMap<String, PathBuf>,
    aliases: Option<&'a RouteAliases>,
    env: &'a Environment<FinderLoader<'a>>,
}

impl Resolver for Templates<'_> {
    fn include(&self, name: &str) -> Option<&Template> {
        self.views.get(&logical_name(name))
    }

    fn has_complete_view_sources(&self, name: &str) -> bool {
        name.split_once("::").is_none_or(|(namespace, view)| {
            if namespace == "pagination" && crate::pagination::builtin_view(view).is_some() {
                return false;
            }
            #[cfg(feature = "mail")]
            if namespace == "mail" && oxblade_mail::engine::Format::Html.component(view).is_some() {
                return false;
            }
            self.namespaces.contains_key(namespace)
        })
    }

    fn has_runtime_component(&self, name: &str) -> bool {
        self.env.has_prefix_component(name)
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        let alias = self.env.registered_component_alias(name);
        let target = alias.unwrap_or(name);
        if let Some(class) = self.classes.get(target) {
            return Some(ComponentDefinition {
                props: Some(class.props().clone()),
                ..Default::default()
            });
        }
        let template = if alias.is_some() {
            self.include(target)
        } else {
            self.env
                .anonymous_component_candidates(target)
                .iter()
                .find_map(|name| self.include(name))
        }?;
        Some(ComponentDefinition {
            template: Some(template),
            ..Default::default()
        })
    }

    fn class_component(&self, name: &str) -> Option<&ClassComponentCheck> {
        self.classes
            .get(self.env.registered_component_alias(name).unwrap_or(name))
    }

    fn view_scopes(&self, name: &str) -> &[Scope] {
        self.callback_scopes
            .get(&logical_name(name))
            .map_or(&[], Vec::as_slice)
    }

    fn region_scope(&self, kind: &str) -> Option<&Scope> {
        self.env.region_scope(kind)
    }

    fn debug_directives(&self) -> bool {
        self.env.debug_directives_enabled()
    }

    fn has_helper(&self, name: &str) -> bool {
        self.env.has_registered_helper(name)
    }

    fn framework_helper_available(&self, name: &str) -> bool {
        cfg!(feature = "mail") || !name.starts_with("mail::")
    }

    fn has_complete_directive_registrations(&self) -> bool {
        true
    }

    fn function_directive_signature(&self, name: &str) -> Option<&Signature> {
        self.env.function_directive_signature(name)
    }

    fn has_function_directive(&self, name: &str) -> bool {
        self.env.has_function_directive(name)
    }

    fn action_alias(&self, name: &str) -> Option<Result<&str, String>> {
        self.aliases.map(|aliases| {
            aliases
                .action_alias(name)
                .map_err(|error| format!("{error} `{name}`"))
        })
    }

    fn vite_directive_helper(&self) -> &str {
        "@vite"
    }

    fn include_alias(&self, name: &str) -> Option<&str> {
        self.env.registered_include_alias(name)
    }
}

fn logical_name(name: &str) -> String {
    name.strip_suffix(".blade.html")
        .unwrap_or(name)
        .replace('/', ".")
}

fn resolve_namespaces(base: &Path, engine: &BladeEngine) -> BTreeMap<String, PathBuf> {
    engine
        .namespaces
        .iter()
        .map(|(name, path)| (name.clone(), base.join(path)))
        .collect()
}

fn explicit_view_name(name: &str) -> String {
    // A caller that already supplied an explicit filename may mean literal dots.
    if name.ends_with(".blade.html") {
        name.to_owned()
    } else {
        format!("{}.blade.html", name.replace('.', "/"))
    }
}

fn resolve_paths(base: &Path, paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().map(|path| base.join(path)).collect()
}

fn discover(
    root: &Path,
    namespaces: &BTreeMap<String, PathBuf>,
    locations: &[PathBuf],
) -> laravel::Result<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    for path in locations.iter().rev() {
        scan(path, path, None, true, &mut files)?;
    }
    for (name, path) in namespaces {
        scan(path, path, Some(name), false, &mut files)?;
    }
    scan(root, root, None, true, &mut files)?;
    Ok(files)
}

fn discover_prepended(prepended: &[PathBuf]) -> laravel::Result<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    for path in prepended {
        scan(path, path, None, false, &mut files)?;
    }
    Ok(files
        .into_iter()
        .map(|(name, path)| (logical_name(&name), path))
        .collect())
}

fn scan(
    root: &Path,
    directory: &Path,
    namespace: Option<&str>,
    vendor_overrides: bool,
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
            scan(root, &path, namespace, vendor_overrides, files)?;
        } else if path.is_file()
            && let Ok(relative) = path.strip_prefix(root)
            && let Some(relative) = relative
                .to_str()
                .filter(|name| name.ends_with(".blade.html"))
        {
            let name = if let Some(namespace) = namespace {
                format!("{namespace}::{relative}")
            } else if vendor_overrides
                && let Some((package, view)) = relative
                    .strip_prefix("vendor/")
                    .and_then(|path| path.split_once('/'))
            {
                format!("{package}::{view}")
            } else {
                relative.to_owned()
            };
            files.insert(name, path);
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
        let result = check(app).engine(&engine.0).run()?;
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
    let base = &app.config().app.base_path;
    let locations = resolve_paths(base, &engine.locations);
    let prepended = resolve_paths(base, &engine.prepended_locations);
    let namespaces = resolve_namespaces(base, engine);
    let mut names: BTreeSet<_> = discover(&root, &namespaces, &locations)?
        .into_keys()
        .collect();
    names.extend(engine.catalogue.keys().map(|name| explicit_view_name(name)));
    names.extend(view_models().map(|view| explicit_view_name(view.name)));
    let overrides = discover_prepended(&prepended)?;
    let mut count = 0;
    for explicit in names {
        let name = logical_name(&explicit);
        let framework_entry = laravel::view::exists(&explicit);
        if overrides.contains_key(&name) && !framework_entry {
            continue;
        }
        let lookup = if name.contains("::") || framework_entry {
            explicit.clone()
        } else {
            (0..locations.len())
                .map(|index| format!("{}::{explicit}", location_namespace(index)))
                .find(|name| laravel::view::exists(name))
                .unwrap_or_else(|| explicit.clone())
        };
        let rendered = laravel::view::view(&lookup, ())
            .with_html(COMPILE_ONLY, Html::raw(""))
            .render()?;
        if !rendered.as_str().is_empty() {
            return Err(TemplateError::new(
                "view was handled by an engine without Blade compilation support",
                &explicit,
            )
            .into());
        }
        count += 1;
    }
    for path in overrides.values() {
        engine.warm_prepended(app.config(), path)?;
    }
    Ok(count + overrides.len())
}
