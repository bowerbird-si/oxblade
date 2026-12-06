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
    finder::{
        FinderLoader, Locations, MailFormat, location_namespace, relative_view_path, search_view,
    },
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
        let inventory = Inventory::load(root, namespaces, locations, prepended)?;
        let mut inputs = Vec::new();
        if let Some(engine) = engine {
            for (name, text) in &engine.catalogue {
                if !inventory.nested(name).is_ok_and(|found| found.is_some()) {
                    inputs.push((None, name.clone(), Source::new(name, *text)));
                }
            }
        }
        let (physical, names) = inventory.discovered()?;
        for (identity, aliases) in physical {
            let (path, target) = aliases.representative();
            let text = fs::read_to_string(path)?;
            let source = Source::new(path.to_string_lossy(), text);
            inputs.push((Some(identity), target.name.clone(), source));
        }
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
            files: BTreeMap::new(),
            catalogue: BTreeMap::new(),
            inventory: &inventory,
            callback_scopes: BTreeMap::new(),
            classes: BTreeMap::new(),
            aliases,
            env: &env,
        };
        for (path, name, source) in inputs {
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
            if let Some(path) = path {
                parsed.files.insert(path, (name, result.template));
            } else if let Some(key) = explicit_view_name(&name) {
                parsed.catalogue.insert(key, result.template);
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
        let callback_shapes: BTreeMap<_, _> = names
            .iter()
            .chain(parsed.catalogue.keys())
            .map(|name| logical_name(name))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|name| {
                let shapes = env.view_shapes(&name, &mut registry);
                (name, shapes)
            })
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
                if let Some(template) = parsed.entry(name).or_else(|| parsed.include(name)) {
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
            .files
            .values()
            .map(|(name, template)| (name.as_str(), template))
            .chain(
                parsed
                    .catalogue
                    .iter()
                    .map(|(name, template)| (name.as_str(), template)),
            );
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
    files: BTreeMap<PhysicalFile, (String, Template)>,
    catalogue: BTreeMap<String, Template>,
    inventory: &'a Inventory,
    callback_scopes: BTreeMap<String, Vec<Scope>>,
    classes: BTreeMap<String, ClassComponentCheck>,
    aliases: Option<&'a RouteAliases>,
    env: &'a Environment<FinderLoader<'a>>,
}

impl Templates<'_> {
    fn entry(&self, name: &str) -> Option<&Template> {
        let path = self.inventory.framework(name).ok()??;
        self.file_template(&path)
    }

    fn file_template(&self, path: &Path) -> Option<&Template> {
        let identity = physical_file(path).ok()?;
        self.files.get(&identity).map(|(_, template)| template)
    }
}

impl Resolver for Templates<'_> {
    fn include(&self, name: &str) -> Option<&Template> {
        match self.inventory.nested(name).ok()? {
            Some(path) => self.file_template(&path),
            None => self.catalogue.get(&explicit_view_name(name)?),
        }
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
            self.inventory.complete_namespaces.contains(namespace)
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

fn explicit_view_name(name: &str) -> Option<String> {
    let Some((namespace, view)) = name.split_once("::") else {
        return relative_view_path(name).ok();
    };
    Some(format!("{namespace}::{}", relative_view_path(view).ok()?))
}

fn resolve_paths(base: &Path, paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().map(|path| base.join(path)).collect()
}

struct Inventory {
    app: PathBuf,
    namespaces: BTreeMap<String, PathBuf>,
    complete_namespaces: BTreeSet<String>,
    appended: Vec<PathBuf>,
    prepended: Vec<PathBuf>,
    // Only physical roots and relative filenames identify a discovered file.
    files: BTreeMap<PathBuf, BTreeSet<String>>,
}

#[cfg(unix)]
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PhysicalFile(u64, u64);

#[cfg(unix)]
fn physical_file(path: &Path) -> std::io::Result<PhysicalFile> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(path)?;
    Ok(PhysicalFile(metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
type PhysicalFile = PathBuf;

#[cfg(not(unix))]
fn physical_file(path: &Path) -> std::io::Result<PhysicalFile> {
    fs::canonicalize(path)
}

struct Target {
    name: String,
    // An exact framework entry warms the live finder. A shadowed or prepended
    // path must instead be compiled directly under its own lexical path key.
    framework: bool,
    renderable: bool,
}

struct DiscoveredFile {
    representative: PathBuf,
    aliases: BTreeMap<PathBuf, Target>,
}

impl DiscoveredFile {
    fn representative(&self) -> (&Path, &Target) {
        (&self.representative, &self.aliases[&self.representative])
    }

    fn insert(&mut self, path: PathBuf, target: Target) {
        let current = &self.aliases[&self.representative];
        if (target.renderable, target.framework) > (current.renderable, current.framework) {
            self.representative = path.clone();
        }
        self.aliases.insert(path, target);
    }
}

impl Inventory {
    fn load(
        app: PathBuf,
        mut namespaces: BTreeMap<String, PathBuf>,
        appended: Vec<PathBuf>,
        prepended: Vec<PathBuf>,
    ) -> laravel::Result<Self> {
        let complete_namespaces = namespaces.keys().cloned().collect();
        namespaces
            .entry("pagination".into())
            .or_insert_with(|| app.join("vendor/pagination"));
        #[cfg(feature = "mail")]
        namespaces
            .entry("mail".into())
            .or_insert_with(|| app.join("vendor/mail"));
        for (index, root) in appended.iter().enumerate() {
            namespaces.insert(location_namespace(index), root.clone());
        }
        let mut files = BTreeMap::new();
        for root in std::iter::once(&app)
            .chain(namespaces.values())
            .chain(&appended)
            .chain(&prepended)
        {
            if !files.contains_key(root) {
                let mut entries = BTreeSet::new();
                scan(root, root, &mut BTreeSet::new(), &mut entries)?;
                files.insert(root.clone(), entries);
            }
        }
        Ok(Self {
            app,
            namespaces,
            complete_namespaces,
            appended,
            prepended,
            files,
        })
    }

    fn file(&self, root: &Path, relative: &str) -> Option<PathBuf> {
        let path = root.join(relative);
        // Cycles are pruned from enumeration, but a finite explicit path through
        // a cycle can still resolve to a file already parsed under another path.
        (self
            .files
            .get(root)
            .is_some_and(|files| files.contains(relative))
            || path.is_file())
        .then_some(path)
    }

    fn framework(&self, name: &str) -> oxblade::error::Result<Option<PathBuf>> {
        let Some((namespace, view)) = name.split_once("::") else {
            return Ok(self.file(&self.app, &relative_view_path(name)?));
        };
        let Some(root) = self.namespaces.get(namespace) else {
            return Ok(None);
        };
        let relative = relative_view_path(view)?;
        let vendor = format!("vendor/{namespace}/{relative}");
        Ok(self
            .file(&self.app, &vendor)
            .or_else(|| self.file(root, &relative)))
    }

    fn nested(&self, name: &str) -> oxblade::error::Result<Option<PathBuf>> {
        search_view(
            Locations {
                base: Path::new(""),
                prepended: &self.prepended,
                appended: self.appended.len(),
            },
            MailFormat::Html,
            name,
            &mut Vec::new(),
            |root, relative, _| self.file(root, relative),
            |key, _| self.framework(key),
        )
    }

    fn discovered(
        &self,
    ) -> laravel::Result<(BTreeMap<PhysicalFile, DiscoveredFile>, BTreeSet<String>)> {
        let mut targets: BTreeMap<PathBuf, Target> = BTreeMap::new();
        let mut names = BTreeSet::new();
        for (root, relative_files) in &self.files {
            for relative in relative_files {
                let path = root.join(relative);
                let mut name = relative.clone();
                let mut framework = root == &self.app
                    && self.framework(relative).ok().flatten().as_ref() == Some(&path);
                if root == &self.app
                    || self.prepended.contains(root)
                    || self.appended.contains(root)
                {
                    names.insert(relative.clone());
                }
                for (namespace, package) in &self.namespaces {
                    let relative = if root == package {
                        relative.as_str()
                    } else if root == &self.app {
                        let prefix = format!("vendor/{namespace}/");
                        let Some(relative) = relative.strip_prefix(&prefix) else {
                            continue;
                        };
                        relative
                    } else {
                        continue;
                    };
                    let candidate = format!("{namespace}::{relative}");
                    if self.framework(&candidate).ok().flatten().as_ref() == Some(&path) {
                        framework = true;
                        name.clone_from(&candidate);
                    }
                    names.insert(candidate);
                }
                let target = Target {
                    name,
                    framework,
                    renderable: relative_view_path(relative).is_ok(),
                };
                let slot = targets.entry(path).or_insert_with(|| Target {
                    name: target.name.clone(),
                    framework: target.framework,
                    renderable: target.renderable,
                });
                if (target.framework, target.name.contains("::"))
                    > (slot.framework, slot.name.contains("::"))
                {
                    *slot = target;
                }
            }
        }
        let mut physical = BTreeMap::new();
        for (path, target) in targets {
            use std::collections::btree_map::Entry;
            match physical.entry(physical_file(&path)?) {
                Entry::Vacant(slot) => {
                    slot.insert(DiscoveredFile {
                        representative: path.clone(),
                        aliases: BTreeMap::from([(path, target)]),
                    });
                }
                Entry::Occupied(mut slot) => slot.get_mut().insert(path, target),
            }
        }
        Ok((physical, names))
    }
}

fn scan(
    root: &Path,
    directory: &Path,
    ancestors: &mut BTreeSet<PhysicalFile>,
    files: &mut BTreeSet<String>,
) -> laravel::Result<()> {
    let identity = match physical_file(directory) {
        Ok(identity) => identity,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && root == directory => {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    if !ancestors.insert(identity.clone()) {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
            continue;
        };
        if path.is_dir() {
            scan(root, &path, ancestors, files)?;
        } else if path.is_file() && relative.ends_with(".blade.html") {
            files.insert(relative.to_owned());
        }
    }
    ancestors.remove(&identity);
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
        console.line(format!(
            "Compiled {count} Blade templates (unique files, with discovered path aliases warmed separately)"
        ));
        Ok(())
    }
}

pub(crate) fn compile_all(app: &Application, engine: &BladeEngine) -> laravel::Result<usize> {
    let config = app.config();
    let base = &config.app.base_path;
    let inventory = Inventory::load(
        config.app.resource_path("views"),
        resolve_namespaces(base, engine),
        resolve_paths(base, &engine.locations),
        resolve_paths(base, &engine.prepended_locations),
    )?;
    let (physical, _) = inventory.discovered()?;
    let mut dispatched = BTreeSet::new();
    let mut files = BTreeSet::new();
    for (identity, source) in physical {
        files.insert(identity);
        let mut renderable = source
            .aliases
            .iter()
            .filter(|(_, target)| target.renderable)
            .peekable();
        if renderable.peek().is_none() {
            engine.warm_file(config, source.representative().0)?;
        }
        for (path, target) in renderable {
            if target.framework {
                compile_entry(&target.name)?;
                dispatched.insert(target.name.clone());
            } else {
                engine.warm_file(config, path)?;
            }
        }
    }
    // Registered models and embedded catalogues can reference files the directory
    // inventory cannot enumerate. Leave these lookups to the live framework.
    let entries: BTreeSet<_> = engine
        .catalogue
        .keys()
        .map(String::as_str)
        .chain(view_models().map(|view| view.name))
        .map(|name| explicit_view_name(name).unwrap_or_else(|| name.to_owned()))
        .collect();
    let mut embedded = BTreeSet::new();
    let mut untracked_count = 0;
    for name in entries {
        if dispatched.contains(&name) || inventory.framework(&name).ok().flatten().is_some() {
            continue;
        }
        if !laravel::view::exists(&name) && inventory.nested(&name).ok().flatten().is_some() {
            continue;
        }
        compile_entry(&name)?;
        if let Some(file) = crate::nested::RegisteredBlade::current(&laravel::config())
            .and_then(|registration| registration.finder())
            .and_then(|finder| finder.find(&name).ok())
        {
            if file.is_embedded() {
                embedded.insert(file.path.clone());
            } else {
                files.insert(physical_file(&file.path)?);
            }
        } else {
            untracked_count += 1;
        }
    }
    Ok(files.len() + embedded.len() + untracked_count)
}

fn compile_entry(name: &str) -> laravel::Result<()> {
    let rendered = laravel::view::view(name, ())
        .with_html(COMPILE_ONLY, Html::raw(""))
        .render()?;
    if !rendered.as_str().is_empty() {
        return Err(TemplateError::new(
            "view was handled by an engine without Blade compilation support",
            name,
        )
        .into());
    }
    Ok(())
}
