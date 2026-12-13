mod literals;

#[cfg(feature = "check")]
use std::fmt;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use laravel::{
    Application,
    console::{Console, clap},
    container::Inject,
    view::{TemplateError, ViewFinder},
};
use oxblade::{
    ast::Template, engine::Environment, loader::Source, shape::view_models, span::SourceMap,
};
#[cfg(feature = "check")]
use oxblade::{
    check::{
        Checker, ClassComponentCheck, ComponentDefinition, Diagnostic, DiagnosticKind, Report,
        Resolver, Scope, Signature,
    },
    engine::{EnvironmentBuilder, RestrictedPolicy},
    shape::{TypeDesc, TypeRegistry, shared_models},
    span::Span,
};

use crate::{
    BladeEngine, fail,
    finder::{FinderLoader, LocatedFile, relative_view_path},
};
#[cfg(feature = "check")]
use crate::{
    RouteAliases,
    finder::{Locations, MailFormat, search_view},
};

pub(crate) const COMPILE_ONLY: &str = "__oxblade_compile_only";

/// Starts checking the application's linked Blade view models.
#[cfg(feature = "check")]
pub fn check(app: &Application) -> BladeCheck<'_> {
    BladeCheck {
        app,
        aliases: None,
        engine: None,
        namespaces: BTreeMap::new(),
        template_checks: Vec::new(),
    }
}

/// Configuration for a static Blade check.
#[cfg(feature = "check")]
pub struct BladeCheck<'a> {
    app: &'a Application,
    aliases: Option<&'a RouteAliases>,
    engine: Option<&'a BladeEngine>,
    namespaces: BTreeMap<String, PathBuf>,
    template_checks: Vec<oxblade::check::TemplateCheck>,
}

#[cfg(feature = "check")]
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
    /// Laravel 0.3 does not expose namespace enumeration to the application or its finder.
    pub fn namespace(mut self, name: impl Into<String>, directory: impl Into<PathBuf>) -> Self {
        self.namespaces.insert(name.into(), directory.into());
        self
    }

    /// Registers an additional static template check callback for this check run.
    ///
    /// ```
    /// use oxblade::check::HtmlAttributeValue;
    /// use oxblade_laravel::BladeCheck;
    ///
    /// fn add_wire_check<'a>(check: BladeCheck<'a>) -> BladeCheck<'a> {
    ///     check.template_check(|cx| {
    ///         for &attr in cx.html_attributes() {
    ///             if attr.name == "wire:click"
    ///                 && matches!(attr.value, Some(HtmlAttributeValue::Literal { raw: "", .. }))
    ///             {
    ///                 cx.error("wire.empty-action", attr.span, "wire:click cannot be empty");
    ///             }
    ///         }
    ///     })
    /// }
    /// # let _ = add_wire_check;
    /// ```
    pub fn template_check(
        mut self,
        check: impl Fn(&mut oxblade::check::TemplateCheckContext<'_, '_>) + Send + Sync + 'static,
    ) -> Self {
        self.template_checks.push(Arc::new(check));
        self
    }

    /// Checks the linked model roots and their includes and components.
    pub fn run(self) -> laravel::Result<CheckResult> {
        self.run_with(None)
    }

    fn run_with(self, live: Option<&LiveViews<'_>>) -> laravel::Result<CheckResult> {
        let config = self.app.config();
        let engine = self.engine;
        let aliases = self
            .aliases
            .or_else(|| engine.map(|engine| engine.routes.as_ref()));
        let inventory = Inventory::for_app(self.app, engine, self.namespaces, live)?;
        let mut targets = Targets::load(&inventory, engine, live)?;
        let mut sources = SourceMap::new();
        let mut parse_failures = Vec::new();
        let env = check_environment(engine, config.app.debug)?;
        let mut files = BTreeMap::new();
        targets.close(live, &env, |target, first, trace| {
            if !first {
                return Ok(());
            }
            let Target { id, name, source } = target;
            let template = match env.parse_source(source, &mut sources) {
                Ok(result) => {
                    for (index, error) in result.errors.into_iter().enumerate() {
                        parse_failures.push(parse_diagnostic(
                            &source.name,
                            index,
                            error.span.unwrap_or(result.template.span),
                            error,
                        ));
                    }
                    result.template
                }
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
                    parse_failures.push(parse_diagnostic(&source.name, 0, span, error));
                    // It exists but cannot be inspected. Do not blame an including template.
                    Template {
                        span,
                        nodes: Vec::new(),
                    }
                }
            };
            if let Some(trace) = trace {
                trace.inspect(&template);
            }
            files.insert(id.clone(), (name.clone(), template));
            Ok(())
        })?;
        let Targets {
            names, catalogue, ..
        } = targets;
        let mut parsed = Templates {
            files,
            catalogue,
            live,
            inventory: &inventory,
            callback_scopes: BTreeMap::new(),
            classes: BTreeMap::new(),
            aliases,
            env: &env,
        };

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
        env.register_method_types(&mut registry);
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
        for check in self.template_checks {
            checker.add_template_check(check);
        }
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

fn check_environment(
    engine: Option<&BladeEngine>,
    debug: bool,
) -> laravel::Result<Environment<FinderLoader<'_>>> {
    let builder = Environment::builder(FinderLoader::for_check())
        .condition_helper("feature")
        .map_err(|error| fail(crate::finder::message(&error)))?
        .debug_directives(debug);
    Ok(match engine {
        Some(engine) => engine
            .configure(builder)
            .map_err(|error| fail(crate::finder::message(&error)))?,
        None => builder,
    }
    .build())
}

#[cfg(feature = "check")]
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
#[cfg(feature = "check")]
pub struct CheckResult {
    /// Findings and PHP compatibility calls recorded during the check.
    pub report: Report,
    /// Sources referenced by the checker diagnostics.
    pub sources: SourceMap,
    missing: Vec<String>,
}

#[cfg(feature = "check")]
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

#[cfg(feature = "check")]
impl fmt::Display for CheckResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for missing in &self.missing {
            writeln!(formatter, "error: {missing}")?;
        }
        formatter.write_str(&self.report.render(&self.sources))
    }
}

#[cfg(feature = "check")]
struct Templates<'a> {
    files: BTreeMap<TargetId, (String, Template)>,
    catalogue: BTreeMap<String, TargetId>,
    live: Option<&'a LiveViews<'a>>,
    inventory: &'a Inventory,
    callback_scopes: BTreeMap<String, Vec<Scope>>,
    classes: BTreeMap<String, ClassComponentCheck>,
    aliases: Option<&'a RouteAliases>,
    env: &'a Environment<FinderLoader<'a>>,
}

#[cfg(feature = "check")]
impl Templates<'_> {
    fn entry(&self, name: &str) -> Option<&Template> {
        let id = if let Some(live) = self.live {
            let file = live.entry(name).ok()??;
            TargetId::for_file(&file).ok()?
        } else {
            TargetId::Physical(physical_file(&self.inventory.framework(name).ok()??).ok()?)
        };
        self.template(&id)
    }

    fn template(&self, id: &TargetId) -> Option<&Template> {
        self.files.get(id).map(|(_, template)| template)
    }
}

#[cfg(feature = "check")]
impl Resolver for Templates<'_> {
    fn include(&self, name: &str) -> Option<&Template> {
        if let Some(live) = self.live {
            let id = live.nested(name).ok()??.id().ok()?;
            return self.template(&id);
        }
        let id = match self.inventory.nested(name).ok()? {
            Some(path) => &TargetId::Physical(physical_file(&path).ok()?),
            None => self.catalogue.get(&explicit_view_name(name)?)?,
        };
        self.template(id)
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

    fn closure_parser(&self, kind: &str) -> Option<&oxblade::closures::ClosureParser> {
        self.env.closure_parser(kind)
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

#[cfg(feature = "check")]
fn logical_name(name: &str) -> String {
    name.strip_suffix(".blade.html")
        .unwrap_or(name)
        .replace('/', ".")
}

fn explicit_view_name(name: &str) -> Option<String> {
    let Some((namespace, view)) = name.split_once("::") else {
        return relative_view_path(name).ok();
    };
    Some(format!("{namespace}::{}", relative_view_path(view).ok()?))
}

struct Inventory {
    #[cfg(feature = "check")]
    app: PathBuf,
    #[cfg(feature = "check")]
    namespaces: BTreeMap<String, PathBuf>,
    #[cfg(feature = "check")]
    complete_namespaces: BTreeSet<String>,
    app_roots: BTreeSet<PathBuf>,
    namespace_roots: BTreeMap<String, BTreeSet<PathBuf>>,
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

struct DiscoveredFile {
    path: PathBuf,
    #[cfg(feature = "check")]
    name: String,
    renderable: bool,
}

impl Inventory {
    fn for_app(
        application: &Application,
        engine: Option<&BladeEngine>,
        extra_namespaces: BTreeMap<String, PathBuf>,
        live: Option<&LiveViews<'_>>,
    ) -> laravel::Result<Self> {
        let config = application.config();
        let base = &config.app.base_path;
        let app = config.app.resource_path("views");
        let mut namespaces = BTreeMap::new();
        let mut appended = Vec::new();
        let mut prepended = Vec::new();
        if let Some(engine) = engine {
            namespaces.extend(
                engine
                    .namespaces
                    .iter()
                    .map(|(name, path)| (name.clone(), base.join(path))),
            );
            appended.extend(engine.locations.iter().map(|path| base.join(path)));
            prepended.extend(
                engine
                    .prepended_locations
                    .iter()
                    .map(|path| base.join(path)),
            );
        }
        namespaces.extend(extra_namespaces);
        #[cfg(feature = "check")]
        let complete_namespaces = namespaces.keys().cloned().collect();
        namespaces
            .entry("pagination".into())
            .or_insert_with(|| app.join("vendor/pagination"));
        #[cfg(feature = "mail")]
        namespaces
            .entry("mail".into())
            .or_insert_with(|| app.join("vendor/mail"));
        let mut app_roots = BTreeSet::from([app.clone()]);
        let mut namespace_roots: BTreeMap<String, BTreeSet<PathBuf>> = namespaces
            .iter()
            .map(|(name, path)| (name.clone(), BTreeSet::from([path.clone()])))
            .collect();
        if let Some(live) = live {
            app_roots.extend(live.roots(None));
            let registered_names = engine
                .into_iter()
                .flat_map(|engine| engine.catalogue.keys().map(String::as_str))
                .chain(view_models().map(|view| view.name))
                .filter_map(|name| name.split_once("::").map(|(namespace, _)| namespace));
            for name in registered_names {
                namespace_roots.entry(name.to_owned()).or_default();
            }
            for (name, roots) in &mut namespace_roots {
                roots.extend(live.roots(Some(name)));
            }
        }
        let mut files = BTreeMap::new();
        for root in app_roots
            .iter()
            .chain(namespace_roots.values().flatten())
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
            #[cfg(feature = "check")]
            app,
            #[cfg(feature = "check")]
            namespaces,
            #[cfg(feature = "check")]
            complete_namespaces,
            app_roots,
            namespace_roots,
            appended,
            prepended,
            files,
        })
    }

    #[cfg(feature = "check")]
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

    #[cfg(feature = "check")]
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

    #[cfg(feature = "check")]
    fn nested(&self, name: &str) -> oxblade::error::Result<Option<PathBuf>> {
        search_view(
            Locations {
                base: Path::new(""),
                prepended: &self.prepended,
                appended: &self.appended,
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
        let mut physical = BTreeMap::<PhysicalFile, DiscoveredFile>::new();
        let mut names = BTreeSet::new();
        for (root, relative_files) in &self.files {
            for relative in relative_files {
                let path = root.join(relative);
                #[cfg(feature = "check")]
                let mut name = relative.clone();
                let mut renderable = false;
                if relative_view_path(relative).is_ok()
                    && (self.app_roots.contains(root)
                        || self.prepended.contains(root)
                        || self.appended.contains(root))
                {
                    names.insert(relative.clone());
                    renderable = true;
                }
                for (namespace, roots) in &self.namespace_roots {
                    let relative = if roots.contains(root) {
                        relative.as_str()
                    } else if self.app_roots.contains(root) {
                        let prefix = format!("vendor/{namespace}/");
                        let Some(relative) = relative.strip_prefix(&prefix) else {
                            continue;
                        };
                        relative
                    } else {
                        continue;
                    };
                    if relative_view_path(relative).is_ok() {
                        let qualified = format!("{namespace}::{relative}");
                        names.insert(qualified.clone());
                        #[cfg(feature = "check")]
                        {
                            name = qualified;
                        }
                        renderable = true;
                    }
                }
                use std::collections::btree_map::Entry;
                let identity = physical_file(&path)?;
                let file = DiscoveredFile {
                    path,
                    #[cfg(feature = "check")]
                    name,
                    renderable,
                };
                match physical.entry(identity) {
                    Entry::Vacant(slot) => {
                        slot.insert(file);
                    }
                    Entry::Occupied(mut slot) if !slot.get().renderable && renderable => {
                        slot.insert(file);
                    }
                    Entry::Occupied(_) => {}
                }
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
        if path.is_dir() {
            scan(root, &path, ancestors, files)?;
        } else if path.is_file()
            && path
                .as_os_str()
                .as_encoded_bytes()
                .ends_with(b".blade.html")
        {
            if path.to_str().is_none() {
                return Err(invalid_template_path(&path));
            }
            let relative = path.strip_prefix(root)?.to_string_lossy();
            files.insert(relative.into_owned());
        }
    }
    ancestors.remove(&identity);
    Ok(())
}

fn invalid_template_path(path: &Path) -> laravel::Error {
    fail(format!(
        "Blade template path is not valid UTF-8: {}",
        path.display()
    ))
}

pub(crate) struct CommandEngine(pub(crate) Arc<BladeEngine>);

#[cfg(feature = "check")]
const RESTRICTED_SOURCE_CAP: usize = 64 * 1024;
#[cfg(feature = "check")]
const MAX_RESTRICTED_FILE_LABEL_BYTES: usize = 128;

#[cfg(feature = "check")]
fn bounded_file_label(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let sanitized: String = raw
        .chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect();
    if sanitized.len() <= MAX_RESTRICTED_FILE_LABEL_BYTES {
        sanitized
    } else {
        let cut = sanitized.floor_char_boundary(MAX_RESTRICTED_FILE_LABEL_BYTES.saturating_sub(3));
        format!("{}...", &sanitized[..cut])
    }
}

#[cfg(feature = "check")]
fn read_bounded_source(path: &Path) -> Result<String, &'static str> {
    use std::io::Read as _;

    let file = fs::File::open(path).map_err(|_| "restricted.io-error")?;
    let mut bytes = Vec::new();
    file.take((RESTRICTED_SOURCE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "restricted.io-error")?;
    if bytes.len() > RESTRICTED_SOURCE_CAP {
        return Err("restricted.source-size-limit");
    }
    String::from_utf8(bytes).map_err(|_| "restricted.invalid-utf8")
}

#[cfg(feature = "check")]
#[derive(clap::Parser)]
#[command(name = "blade:check")]
/// Check Blade templates against linked view models, or check explicit files under restricted policy v1.
pub(crate) struct CheckCommand {
    /// Check explicit template files under restricted policy v1 without application registrations.
    #[arg(long, requires = "files")]
    restricted: bool,
    /// Template files to check under --restricted.
    #[arg(value_name = "FILE", requires = "restricted")]
    files: Vec<PathBuf>,
}

#[cfg(feature = "check")]
#[laravel::console::command]
impl CheckCommand {
    async fn handle(
        self,
        app: &Application,
        engine: Inject<CommandEngine>,
        console: &mut Console,
    ) -> laravel::Result<u8> {
        if self.restricted {
            let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
            let mut failed = false;
            for path in &self.files {
                let label = bounded_file_label(path);
                match read_bounded_source(path) {
                    Ok(source) => {
                        if let Err(error) = env.check_str(&source) {
                            failed = true;
                            console.line(format!("{label}: {}", error.message));
                        }
                    }
                    Err(code) => {
                        failed = true;
                        console.line(format!("{label}: {code} at <inline>:1:1"));
                    }
                }
            }
            console.line(format!(
                "Checked {} restricted Blade templates",
                self.files.len()
            ));
            return Ok(u8::from(failed));
        }

        let live = LiveViews::new(app, &engine.0)?;
        let result = check(app).engine(&engine.0).run_with(Some(&live))?;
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

struct LiveViews<'a> {
    finder: Arc<ViewFinder>,
    loader: FinderLoader<'a>,
}

impl<'a> LiveViews<'a> {
    fn new(app: &'a Application, engine: &'a BladeEngine) -> laravel::Result<Self> {
        let registration =
            crate::nested::RegisteredBlade::current(&laravel::config()).ok_or_else(|| {
                fail("Blade console commands require a directly registered Blade engine")
            })?;
        crate::warming::warm()?;
        let finder = registration
            .finder()
            .ok_or_else(|| fail("could not borrow the Laravel view finder"))?;
        let loader = engine.live_view_loader(app.config(), &finder);
        Ok(Self { finder, loader })
    }

    fn roots(&self, namespace: Option<&str>) -> impl Iterator<Item = PathBuf> {
        // Laravel 0.3 has no location getter. A missing probe exposes the same ordered
        // directory candidates used in normal lookup. NUL prevents any disk file matching.
        const PROBE: &str = "\0oxblade-console-location.blade.html";
        let name = namespace.map_or_else(|| PROBE.to_owned(), |ns| format!("{ns}::{PROBE}"));
        let tried = match self.finder.find_with(&name, &["blade.html"]) {
            Err(laravel::view::ViewError::NotFound { tried, .. }) => tried,
            _ => Vec::new(),
        };
        tried
            .into_iter()
            .filter_map(|path| path.parent().map(Path::to_owned))
            .filter(|root| root.is_dir())
    }

    fn entry(&self, name: &str) -> Result<Option<LocatedFile>, laravel::view::ViewError> {
        let file = self.finder.find(name)?;
        Ok((file.extension == "blade.html").then(|| LocatedFile::Framework((*file).clone())))
    }

    fn nested(&self, name: &str) -> laravel::Result<Option<ResolvedTarget>> {
        let diagnostic =
            |error| TemplateError::new(crate::finder::message(&error), name).caused_by(error);
        if let Some(file) = self
            .loader
            .locate(name, &mut Vec::new())
            .map_err(diagnostic)?
        {
            return Ok(Some(ResolvedTarget::File(file)));
        }
        Ok(self
            .loader
            .builtin_source(name, None)
            .map_err(diagnostic)?
            .map(ResolvedTarget::Builtin))
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum TargetId {
    Physical(PhysicalFile),
    Embedded(PathBuf),
}

impl TargetId {
    fn for_file(file: &LocatedFile) -> laravel::Result<Self> {
        let path = file.path();
        if path.to_str().is_none() {
            return Err(invalid_template_path(path));
        }
        if file.is_embedded() {
            Ok(Self::Embedded(path.to_owned()))
        } else {
            physical_file(path).map(Self::Physical).map_err(|error| {
                TemplateError::new("could not identify Blade template", path)
                    .caused_by(error)
                    .into()
            })
        }
    }
}

enum ResolvedTarget {
    File(LocatedFile),
    Builtin(Source),
}

impl ResolvedTarget {
    fn id(&self) -> laravel::Result<TargetId> {
        match self {
            Self::File(file) => TargetId::for_file(file),
            Self::Builtin(source) => Ok(TargetId::Embedded(PathBuf::from(&source.name))),
        }
    }

    fn key(&self) -> String {
        match self {
            Self::File(file) => file.path().to_string_lossy().into_owned(),
            Self::Builtin(source) => source.name.clone(),
        }
    }

    fn read(self) -> laravel::Result<Source> {
        match self {
            Self::File(file) => {
                let path = file.path();
                let text = file.contents().map_err(|error| {
                    TemplateError::new("could not read Blade template", path).caused_by(error)
                })?;
                Ok(Source::new(path.to_string_lossy(), text.as_ref()))
            }
            Self::Builtin(source) => Ok(source),
        }
    }
}

struct TracePass<'a> {
    live: &'a LiveViews<'a>,
    env: &'a Environment<FinderLoader<'a>>,
    pending: RefCell<BTreeMap<String, ResolvedTarget>>,
    seen: RefCell<BTreeSet<String>>,
}

impl TracePass<'_> {
    fn resolve_view(&self, name: &str) {
        if self.seen.borrow_mut().insert(name.to_owned())
            && let Ok(Some(target)) = self.live.nested(name)
        {
            self.pending.borrow_mut().insert(name.to_owned(), target);
        }
    }

    // Keep the literal resolver list here. A literal may denote both a view and a
    // component, so do not stop at the first kind of match. Every lookup uses the
    // live nested finder, including its named mail and pagination fallbacks.
    fn resolve_literal(&self, name: &str) {
        self.resolve_view(name);
        if let Some(alias) = self.env.registered_component_alias(name) {
            self.resolve_view(alias);
        }
        // Reuse render-order candidates for namespaces, the components prefix and
        // index views. For discovery, even a lower-priority existing file counts.
        for candidate in self.env.anonymous_component_candidates(name) {
            self.resolve_view(&candidate);
        }
    }

    fn inspect(&self, template: &Template) {
        literals::visit(
            &template.nodes,
            &mut |name| {
                if let Some(view) = self.env.registered_include_alias(name) {
                    self.resolve_view(view);
                }
            },
            &mut |name| self.resolve_literal(name),
        );
    }

    fn inspect_source(&self, source: &str) {
        literals::authored(
            source,
            self.env.lex_authored_source(source).tokens,
            &mut |name| self.resolve_literal(name),
        );
    }
}

struct Target {
    id: TargetId,
    #[cfg(feature = "check")]
    name: String,
    source: Source,
}

struct Targets {
    files: Vec<Target>,
    #[cfg(feature = "check")]
    names: BTreeSet<String>,
    #[cfg(feature = "check")]
    catalogue: BTreeMap<String, TargetId>,
}

impl Targets {
    fn close(
        &mut self,
        live: Option<&LiveViews<'_>>,
        env: &Environment<FinderLoader<'_>>,
        mut visit: impl FnMut(&Target, bool, Option<&TracePass<'_>>) -> laravel::Result<()>,
    ) -> laravel::Result<()> {
        let mut seen = BTreeSet::new();
        let mut paths: BTreeSet<_> = self
            .files
            .iter()
            .map(|target| (target.id.clone(), target.source.name.clone()))
            .collect();
        let pass = live.map(|live| TracePass {
            live,
            env,
            pending: RefCell::default(),
            seen: RefCell::default(),
        });
        #[cfg(feature = "check")]
        if let Some(pass) = &pass {
            for class in env
                .class_component_checks(&mut TypeRegistry::default())
                .values()
            {
                if let Some(view) = class.view() {
                    pass.resolve_view(view);
                }
            }
        }
        let mut start = 0;
        loop {
            let end = self.files.len();
            for target in &self.files[start..end] {
                let first = seen.insert(target.id.clone());
                if first && let Some(pass) = &pass {
                    pass.inspect_source(&target.source.text);
                }
                visit(target, first, pass.as_ref())?;
            }
            start = end;
            for (name, target) in pass.iter().flat_map(|pass| pass.pending.take()) {
                let id = target.id()?;
                #[cfg(feature = "check")]
                self.names.insert(name.clone());
                #[cfg(not(feature = "check"))]
                let _ = name;
                let key = target.key();
                if paths.insert((id.clone(), key)) {
                    self.files.push(Target {
                        id,
                        #[cfg(feature = "check")]
                        name,
                        source: target.read()?,
                    });
                }
            }
            if self.files.len() == end {
                break;
            }
        }
        Ok(())
    }

    fn load(
        inventory: &Inventory,
        engine: Option<&BladeEngine>,
        live: Option<&LiveViews<'_>>,
    ) -> laravel::Result<Self> {
        let (physical, mut names) = inventory.discovered()?;
        let mut files = Vec::new();
        let mut paths = BTreeSet::new();
        #[cfg(feature = "check")]
        let mut catalogue = BTreeMap::new();
        // Keep physical representatives first so aliases use the discovered path for diagnostics.
        for (identity, file) in physical {
            let id = TargetId::Physical(identity);
            let source = ResolvedTarget::File(LocatedFile::Directory(file.path)).read()?;
            paths.insert((id.clone(), source.name.clone()));
            files.push(Target {
                id,
                #[cfg(feature = "check")]
                name: file.name,
                source,
            });
        }

        if let Some(live) = live {
            let required: BTreeSet<_> = engine
                .into_iter()
                .flat_map(|engine| engine.catalogue.keys().map(String::as_str))
                .chain(view_models().map(|view| view.name))
                .map(|name| explicit_view_name(name).unwrap_or_else(|| name.to_owned()))
                .collect();
            names.extend(required.iter().cloned());
            for name in &names {
                // Top-level Laravel entries and nested Blade lookups can have different winners.
                let entry = live.entry(name);
                let nested = live.nested(name)?;
                if !matches!(&entry, Ok(Some(_))) && nested.is_none() && required.contains(name) {
                    entry?;
                    return Err(TemplateError::new(
                        "view was handled by an engine without Blade compilation support",
                        name,
                    )
                    .into());
                }
                for target in entry
                    .unwrap_or_default()
                    .map(ResolvedTarget::File)
                    .into_iter()
                    .chain(nested)
                {
                    let id = target.id()?;
                    let key = target.key();
                    if paths.insert((id.clone(), key)) {
                        files.push(Target {
                            id,
                            #[cfg(feature = "check")]
                            name: name.clone(),
                            source: target.read()?,
                        });
                    }
                }
            }
        } else if let Some(engine) = engine {
            #[cfg(feature = "check")]
            for (name, text) in &engine.catalogue {
                if !inventory.nested(name).is_ok_and(|found| found.is_some())
                    && let Some(key) = explicit_view_name(name)
                {
                    let id = TargetId::Embedded(PathBuf::from(name));
                    catalogue.insert(key, id.clone());
                    files.push(Target {
                        id,
                        name: name.clone(),
                        source: Source::new(name, *text),
                    });
                }
            }
            #[cfg(not(feature = "check"))]
            let _ = engine;
        }
        Ok(Self {
            files,
            #[cfg(feature = "check")]
            names,
            #[cfg(feature = "check")]
            catalogue,
        })
    }
}

pub(crate) fn compile_all(app: &Application, engine: &BladeEngine) -> laravel::Result<usize> {
    let config = app.config();
    let live = LiveViews::new(app, engine)?;
    let inventory = Inventory::for_app(app, Some(engine), BTreeMap::new(), Some(&live))?;
    let mut targets = Targets::load(&inventory, Some(engine), Some(&live))?;
    let env = check_environment(Some(engine), config.app.debug)?;
    let mut files = BTreeSet::new();
    let mut failures = BTreeMap::new();
    targets.close(Some(&live), &env, |target, first, trace| {
        use std::collections::btree_map::Entry;
        if let Entry::Vacant(failure) = failures.entry(target.id.clone()) {
            match engine.warm_source(config, &target.source) {
                Ok(program) => {
                    if first && let Some(trace) = trace {
                        trace.inspect(program.template());
                    }
                    files.insert(failure.into_key());
                }
                Err(error) => {
                    if first && let Some(trace) = trace {
                        let mut sources = SourceMap::new();
                        // Recover edges from malformed input just as the checker does.
                        if let Ok(parsed) = env.parse_source(&target.source, &mut sources) {
                            trace.inspect(&parsed.template);
                        }
                    }
                    failure.insert(error);
                }
            }
        }
        Ok(())
    })?;
    let mut failures = failures.into_values();
    let Some(first) = failures.next() else {
        return Ok(files.len());
    };
    if failures.len() == 0 {
        return Err(first);
    }
    let errors = std::iter::once(first)
        .chain(failures)
        .map(|error| error.to_string())
        .collect::<Vec<_>>();
    Err(fail(errors.join("\n")))
}
