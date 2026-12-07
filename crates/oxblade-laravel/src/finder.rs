use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock, PoisonError, RwLock, Weak},
};

use laravel::view::{TemplateError, ViewError, ViewFile, ViewFinder};
use oxblade::{
    compile::Program,
    engine::RenderBudget,
    error::{Error, ErrorKind, Result},
    loader::{CompileConfig, Loader, Source, charge_source_bytes, missing_view, read_region_file},
    region::RegionIdentity,
    span::{FileId, SourceMap},
};

const EXTENSIONS: &[&str] = &["blade.html"];

type FinderPrograms = (Weak<ViewFinder>, Arc<Programs>);

#[derive(Default)]
pub(crate) struct Cache {
    finders: RwLock<Vec<FinderPrograms>>,
    // The console can compile a prepended file without manufacturing a framework view.
    // Runtime loaders reuse only a program with identical compile inputs.
    warmed: OnceLock<Arc<Programs>>,
    #[cfg(test)]
    exhaust_identity: bool,
}

impl Cache {
    #[cfg(test)]
    pub(crate) fn exhausted() -> Self {
        Self {
            exhaust_identity: true,
            ..Self::default()
        }
    }

    pub(crate) fn for_finder(&self, finder: &Arc<ViewFinder>) -> Arc<Programs> {
        let key = Arc::downgrade(finder);
        let hit = |(identity, _): &&FinderPrograms| identity.ptr_eq(&key);
        let entries = self.finders.read().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, programs)) = entries.iter().find(hit) {
            return Arc::clone(programs);
        }
        drop(entries);

        let mut entries = self.finders.write().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|(identity, _)| identity.strong_count() > 0);
        if let Some((_, programs)) = entries.iter().find(hit) {
            return Arc::clone(programs);
        }
        let programs = Programs::default();
        #[cfg(test)]
        let programs = if self.exhaust_identity {
            Programs {
                identity: RegionIdentity::unavailable(),
                ..programs
            }
        } else {
            programs
        };
        let programs = Arc::new(programs);
        entries.push((key, Arc::clone(&programs)));
        programs
    }

    #[cfg(test)]
    pub(crate) fn compiled_count(&self) -> usize {
        self.finders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, programs)| {
                programs
                    .compiled
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .len()
            })
            .sum()
    }
}

#[derive(Default)]
pub(crate) struct Programs {
    identity: RegionIdentity,
    sources: RwLock<HashMap<(SourceKind, String), LocatedSource>>,
    compiled: RwLock<HashMap<CompiledKey, Compiled>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SourceKind {
    View,
    FrameworkRoot,
    TextMail,
}

#[derive(Clone)]
pub(crate) struct LocatedSource {
    pub(crate) source: Source,
    root_lookup: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct CompiledKey {
    source: String,
    file: FileId,
    config: CompileConfig,
}

struct Compiled {
    config: CompileConfig,
    hash: u64,
    text: Arc<str>,
    program: Arc<Program>,
}

pub(crate) enum LocatedFile {
    Directory(PathBuf),
    Framework(ViewFile),
}

impl LocatedFile {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Directory(path) => path,
            Self::Framework(file) => &file.path,
        }
    }

    pub(crate) fn is_embedded(&self) -> bool {
        matches!(self, Self::Framework(file) if file.is_embedded())
    }

    pub(crate) fn contents(&self) -> std::io::Result<std::borrow::Cow<'static, str>> {
        match self {
            Self::Directory(path) => fs::read_to_string(path).map(std::borrow::Cow::Owned),
            Self::Framework(file) => file.contents(),
        }
    }
}

/// Resolves sources for one render using Laravel's registered view finder.
pub struct FinderLoader<'a> {
    finder: Option<Arc<ViewFinder>>,
    locations: Locations<'a>,
    debug: bool,
    root_name: Option<&'a str>,
    root: Option<LocatedSource>,
    // Boxed so `FinderLoader` stays free of inline interior mutability, as it was in 0.3.3.
    root_cache_hits: Box<RefCell<HashMap<String, Weak<str>>>>,
    selected_root: Box<RefCell<Option<(String, Source)>>>,
    programs: Arc<Programs>,
    warmed: Option<Arc<Programs>>,
    pub(crate) status: Rc<RenderStatus>,
    pub(crate) mail: MailFormat,
}

#[derive(Default)]
pub(crate) struct RenderStatus {
    pub(crate) diagnosis: RefCell<Option<TemplateError>>,
    pub(crate) used_mail_layout: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MailFormat {
    Html,
    #[cfg(feature = "mail")]
    Text,
}

#[derive(Clone, Copy)]
pub(crate) struct Locations<'a> {
    pub(crate) base: &'a Path,
    pub(crate) prepended: &'a [PathBuf],
    pub(crate) appended: &'a [PathBuf],
}

impl Locations<'_> {
    fn search_prepended(&self, name: &str) -> bool {
        !self.prepended.is_empty() && !name.contains("::")
    }
}

pub(crate) struct RootView<'a> {
    pub(crate) name: &'a str,
    pub(crate) path: &'a Path,
    pub(crate) finder: &'a Arc<ViewFinder>,
    pub(crate) debug: bool,
    pub(crate) source: &'a dyn Fn() -> laravel::Result<Cow<'static, str>>,
}

impl<'a> FinderLoader<'a> {
    pub(crate) fn region_identity(&self) -> RegionIdentity {
        self.programs.identity
    }

    pub(crate) fn root(
        input: RootView<'a>,
        cache: &Cache,
        mail: MailFormat,
        locations: Locations<'a>,
    ) -> laravel::Result<Self> {
        let RootView {
            name,
            path,
            finder,
            debug,
            source,
        } = input;
        let programs = cache.for_finder(finder);
        // A framework-selected root and a nested lookup can use the same name but
        // resolve to different files when a theme is active.
        let key = if locations.search_prepended(name) {
            SourceKind::FrameworkRoot
        } else {
            SourceKind::View
        };
        let root = programs.source(key, name, debug, || {
            source()
                .map(|text| {
                    Some(LocatedSource {
                        source: Source::new(path.to_string_lossy(), text.as_ref()),
                        root_lookup: true,
                    })
                })
                .map_err(|error| {
                    TemplateError::new("could not read Blade template", path).caused_by(error)
                })
        })?;
        Ok(Self {
            finder: Some(Arc::clone(finder)),
            locations,
            debug,
            root_name: Some(name),
            root,
            selected_root: Box::default(),
            root_cache_hits: Box::default(),
            programs,
            warmed: cache.warmed.get().cloned(),
            status: Rc::default(),
            mail,
        })
    }

    pub(crate) fn recorded(
        name: &'a str,
        finder: &'a Arc<ViewFinder>,
        debug: bool,
        root: LocatedSource,
        cache: &Cache,
        locations: Locations<'a>,
    ) -> Self {
        Self {
            finder: Some(Arc::clone(finder)),
            locations,
            debug,
            root_name: Some(name),
            root: Some(root),
            selected_root: Box::default(),
            root_cache_hits: Box::default(),
            programs: cache.for_finder(finder),
            warmed: cache.warmed.get().cloned(),
            status: Rc::default(),
            mail: MailFormat::Html,
        }
    }

    pub(crate) fn recorded_source(&self) -> Option<LocatedSource> {
        self.root.clone()
    }

    // A selection must be checked against the current source, not a root snapshot
    // or the production byte cache. Exact compiled programs can still be reused.
    pub(crate) fn without_root(
        finder: &Arc<ViewFinder>,
        debug: bool,
        cache: &Cache,
        locations: Locations<'a>,
    ) -> Self {
        FinderLoader {
            finder: Some(Arc::clone(finder)),
            locations,
            debug,
            root_name: None,
            root: None,
            selected_root: Box::default(),
            root_cache_hits: Box::default(),
            programs: cache.for_finder(finder),
            warmed: cache.warmed.get().cloned(),
            status: Rc::default(),
            mail: MailFormat::Html,
        }
    }

    pub(crate) fn for_check() -> Self {
        Self {
            finder: None,
            locations: Locations {
                base: Path::new(""),
                prepended: &[],
                appended: &[],
            },
            debug: true,
            root_name: None,
            root: None,
            selected_root: Box::default(),
            root_cache_hits: Box::default(),
            programs: Arc::default(),
            warmed: None,
            status: Rc::default(),
            mail: MailFormat::Html,
        }
    }

    pub(crate) fn for_cache(cache: &Cache) -> Self {
        Self {
            programs: Arc::clone(cache.warmed.get_or_init(Arc::default)),
            ..Self::for_check()
        }
    }

    fn find_file(&self, name: &str, tried: &mut Vec<PathBuf>) -> Result<Option<ViewFile>> {
        let Some(finder) = &self.finder else {
            return Ok(None);
        };
        match finder.find_with(name, EXTENSIONS) {
            Ok(file) => Ok(Some(file)),
            Err(ViewError::NotFound { tried: paths, .. }) => {
                if !self.locations.prepended.is_empty() {
                    tried.extend(paths);
                }
                Ok(None)
            }
            Err(ViewError::UnknownNamespace { .. }) => Ok(None),
            Err(_) => Err(invalid_view()),
        }
    }

    pub(crate) fn locate(
        &self,
        name: &str,
        tried: &mut Vec<PathBuf>,
    ) -> Result<Option<LocatedFile>> {
        search_view(
            self.locations,
            self.mail,
            name,
            tried,
            |root, relative, tried| {
                let path = root.join(relative);
                // Like Laravel, follow symlinks but only join validated names.
                if path.is_file() {
                    Some(LocatedFile::Directory(path))
                } else {
                    tried.push(path);
                    None
                }
            },
            |key, tried| Ok(self.find_file(key, tried)?.map(LocatedFile::Framework)),
        )
    }

    fn resolve(&self, name: &str, tried: &mut Vec<PathBuf>) -> Result<Option<Source>> {
        match self.locate(name, tried)? {
            Some(file) => {
                let path = file.path();
                let text = file.contents().map_err(|error| source_error(path, error))?;
                Ok(Some(Source::new(path.to_string_lossy(), text.as_ref())))
            }
            None => self.builtin_source(name, None),
        }
    }

    pub(crate) fn builtin_source(
        &self,
        name: &str,
        budget: Option<&RenderBudget>,
    ) -> Result<Option<Source>> {
        if let Some(name) = name.strip_prefix("pagination::") {
            return crate::pagination::builtin_view(name)
                .map(|text| {
                    embedded_source(
                        format!("oxblade/pagination/{name}.blade.html"),
                        text,
                        budget,
                    )
                })
                .transpose();
        }
        #[cfg(feature = "mail")]
        if let Some(name) = name.strip_prefix("mail::") {
            let format = match self.mail {
                MailFormat::Html => oxblade_mail::engine::Format::Html,
                MailFormat::Text => oxblade_mail::engine::Format::Text,
            };
            return format
                .component(name)
                .map(|text| {
                    embedded_source(
                        format!("oxblade/mail/{}/{name}.blade.html", format.directory()),
                        text,
                        budget,
                    )
                })
                .transpose();
        }
        Ok(None)
    }
    fn find_source(&self, name: &str, tried: &mut Vec<PathBuf>) -> Result<Option<Source>> {
        if !self.locations.search_prepended(name) {
            if Some(name) == self.root_name {
                return Ok(self.root.as_ref().map(|root| root.source.clone()));
            }
            if let Some((key, source)) = self.selected_root.borrow().as_ref()
                && key == name
            {
                return Ok(Some(source.clone()));
            }
        }
        let text_mail = match self.mail {
            MailFormat::Html => false,
            #[cfg(feature = "mail")]
            MailFormat::Text => name.starts_with("mail::"),
        };
        let key = if text_mail {
            SourceKind::TextMail
        } else {
            SourceKind::View
        };
        let source =
            self.programs
                .source(key, name, self.debug || self.root_name.is_none(), || {
                    self.resolve(name, tried).map(|source| {
                        source.map(|source| LocatedSource {
                            source,
                            root_lookup: false,
                        })
                    })
                })?;
        Ok(source.map(|loaded| {
            if name == "mail::layout" {
                self.status.used_mail_layout.set(true);
            }
            if loaded.root_lookup {
                self.root_cache_hits
                    .borrow_mut()
                    .insert(name.to_owned(), Arc::downgrade(&loaded.source.text));
            }
            loaded.source
        }))
    }
}

// Keep the lookup order in one place. Runtime delegates framework probes to Laravel;
// the offline checker probes its inventory of configured files instead.
pub(crate) fn search_view<T>(
    locations: Locations<'_>,
    mail: MailFormat,
    name: &str,
    tried: &mut Vec<PathBuf>,
    mut directory: impl FnMut(&Path, &str, &mut Vec<PathBuf>) -> Option<T>,
    mut framework: impl FnMut(&str, &mut Vec<PathBuf>) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let relative = if !name.contains("::")
        && (locations.search_prepended(name) || !locations.appended.is_empty())
    {
        Some(relative_view_path(name)?)
    } else {
        None
    };
    if let Some(relative) = &relative {
        for root in locations.prepended.iter().rev() {
            if let Some(file) = directory(&locations.base.join(root), relative, tried) {
                return Ok(Some(file));
            }
        }
    }
    #[cfg(not(feature = "mail"))]
    let _ = mail;
    #[cfg(feature = "mail")]
    if let Some(component) = name.strip_prefix("mail::") {
        let directory = match mail {
            MailFormat::Html => "html",
            MailFormat::Text => "text",
        };
        let separator = if component.ends_with(".blade.html") {
            "/"
        } else {
            "."
        };
        if let Some(file) = framework(&format!("mail::{directory}{separator}{component}"), tried)? {
            return Ok(Some(file));
        }
    }
    let direct = framework(name, tried)?;
    if direct.is_some() || name.contains("::") {
        return Ok(direct);
    }
    if let Some(relative) = &relative {
        for root in locations.appended {
            if let Some(file) = directory(&locations.base.join(root), relative, tried) {
                return Ok(Some(file));
            }
        }
    }
    Ok(None)
}

// Match the framework finder's dotted and explicit .blade.html name rules.
pub(crate) fn relative_view_path(name: &str) -> Result<String> {
    let (stem, separator) = name
        .strip_suffix(".blade.html")
        .map_or((name, '.'), |stem| (stem, '/'));
    let parts: Vec<_> = stem.split(separator).collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || part.starts_with('.') || part.contains(['/', '\\', ':']))
    {
        return Err(invalid_view());
    }
    Ok(format!("{}.blade.html", parts.join("/")))
}

fn invalid_view() -> Error {
    Error::new(ErrorKind::Load, "invalid view name or location", None)
}

fn source_error(path: &Path, error: std::io::Error) -> Error {
    Error::new(
        ErrorKind::Load,
        format!("{}: {error}", path.display()),
        None,
    )
}

fn embedded_source(name: String, text: &str, budget: Option<&RenderBudget>) -> Result<Source> {
    if let Some(budget) = budget {
        budget.charge_work(name.len())?;
        charge_source_bytes(budget, text.len())?;
    }
    Ok(Source::new(name, text))
}

impl Programs {
    fn source<E>(
        &self,
        kind: SourceKind,
        name: &str,
        debug: bool,
        resolve: impl FnOnce() -> std::result::Result<Option<LocatedSource>, E>,
    ) -> std::result::Result<Option<LocatedSource>, E> {
        let cache = &self.sources;
        let key = (kind, name.to_owned());
        if !debug
            && let Some(source) = cache
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&key)
        {
            return Ok(Some(source.clone()));
        }
        let source = resolve()?;
        if !debug && let Some(source) = &source {
            cache
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(key)
                .or_insert_with(|| source.clone());
        }
        Ok(source)
    }
}

impl Loader for FinderLoader<'_> {
    fn load(&self, name: &str) -> Result<Source> {
        let mut tried = Vec::new();
        self.find_source(name, &mut tried)?.ok_or_else(|| {
            if tried.is_empty() || !self.locations.search_prepended(name) {
                missing_view(name)
            } else {
                let error = ViewError::NotFound {
                    name: name.to_owned(),
                    tried,
                };
                Error::new(ErrorKind::Load, error.to_string(), None)
            }
        })
    }

    fn load_entry(&self, name: &str) -> Result<Source> {
        if Some(name) == self.root_name {
            self.root
                .as_ref()
                .map(|root| root.source.clone())
                .ok_or_else(|| missing_view(name))
        } else {
            self.load(name)
        }
    }

    fn region_source_uses_root_lookup(&self, name: &str, source: &Source) -> bool {
        let matches = |loaded: &Source| Arc::ptr_eq(&loaded.text, &source.text);
        (self.root_name == Some(name)
            && self
                .root
                .as_ref()
                .is_some_and(|root| root.root_lookup && matches(&root.source)))
            || self
                .selected_root
                .borrow()
                .as_ref()
                .is_some_and(|(key, loaded)| key == name && matches(loaded))
            || self
                .root_cache_hits
                .borrow()
                .get(name)
                .is_some_and(|cached| std::ptr::addr_eq(cached.as_ptr(), Arc::as_ptr(&source.text)))
    }

    fn load_region_source(&self, name: &str, root_lookup: bool) -> Result<Source> {
        if !root_lookup {
            return self.load(name);
        }
        let finder = self.finder.as_ref().ok_or_else(|| missing_view(name))?;
        let file = finder.find(name).map_err(|_| missing_view(name))?;
        if file.extension != "blade.html" {
            return Err(missing_view(name));
        }
        let contents = file.contents().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                missing_view(name)
            } else {
                Error::new(
                    ErrorKind::Load,
                    format!("{}: {error}", file.path.display()),
                    None,
                )
            }
        })?;
        let source = Source::new(file.path.to_string_lossy(), contents.as_ref());
        self.selected_root
            .replace(Some((name.to_owned(), source.clone())));
        Ok(source)
    }

    /// Bounds filesystem reads before opening source bytes. Laravel 0.2 does not
    /// expose the raw length of trusted binary-embedded files. For those files
    /// only, at most one linear UTF-8 validation precedes the source-byte charge.
    fn load_region_source_bounded(
        &self,
        name: &str,
        root_lookup: bool,
        budget: &RenderBudget,
    ) -> Result<Source> {
        let file = if root_lookup {
            let finder = self.finder.as_ref().ok_or_else(|| missing_view(name))?;
            let file = finder.find(name).map_err(|_| missing_view(name))?;
            if file.extension != "blade.html" {
                return Err(missing_view(name));
            }
            file
        } else {
            match self.locate(name, &mut Vec::new())? {
                Some(LocatedFile::Directory(path)) => {
                    return read_region_file(&path, budget)?.ok_or_else(|| missing_view(name));
                }
                Some(LocatedFile::Framework(file)) => Arc::new(file),
                None => {
                    return self
                        .builtin_source(name, Some(budget))?
                        .ok_or_else(|| missing_view(name));
                }
            }
        };
        if file.is_embedded() {
            let text = file.contents().map_err(|_| missing_view(name))?;
            charge_source_bytes(budget, text.len())?;
            let name = file.path.to_string_lossy();
            budget.charge_work(name.len())?;
            return Ok(Source::new(name, text.as_ref()));
        }
        read_region_file(&file.path, budget)?.ok_or_else(|| missing_view(name))
    }

    fn find(&self, name: &str) -> Result<Option<Source>> {
        self.find_source(name, &mut Vec::new())
    }

    fn marker_view_exists(&self, name: &str) -> bool {
        // Match direct view lookup, without filling or reading its source cache.
        if !self.locations.search_prepended(name) {
            if Some(name) == self.root_name {
                return self.root.is_some();
            }
            if self
                .selected_root
                .borrow()
                .as_ref()
                .is_some_and(|(key, _)| key == name)
            {
                return true;
            }
        }
        self.locate(name, &mut Vec::new())
            .is_ok_and(|file| file.is_some())
    }

    fn compile(
        &self,
        source: &Source,
        file: FileId,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        self.compile_with_config(source, file, &CompileConfig::default(), compile)
    }

    fn compile_with_config(
        &self,
        source: &Source,
        file: FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<Program>,
    ) -> Result<Arc<Program>> {
        // The slot groups revisions for replacement. Only the exact inputs may hit.
        let key = CompiledKey {
            source: source.name.clone(),
            file,
            config: config.cache_slot(),
        };
        let mut hasher = DefaultHasher::new();
        source.text.hash(&mut hasher);
        let hash = hasher.finish();
        for programs in std::iter::once(&self.programs).chain(self.warmed.iter()) {
            let compiled = programs
                .compiled
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(hit) = compiled.get(&key)
                && &hit.config == config
                && hash == hit.hash
                && source.text == hit.text
            {
                return Ok(Arc::clone(&hit.program));
            }
        }

        let program = Arc::new(compile()?);
        self.programs
            .compiled
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key,
                Compiled {
                    config: config.clone(),
                    hash,
                    text: Arc::clone(&source.text),
                    program: Arc::clone(&program),
                },
            );
        Ok(program)
    }

    fn diagnose(&self, error: &Error, sources: &SourceMap) {
        if let Some(span) = error.span
            && let Some(location) = sources.location(span)
            && let Some(text) = sources.source(span.file)
        {
            // A nested paginator render may already have the more specific diagnostic.
            let mut diagnosis = self.status.diagnosis.borrow_mut();
            if diagnosis.is_none() {
                let diagnostic = TemplateError::new(message(error), location.name)
                    .line(location.line)
                    .caused_by(error.clone());
                *diagnosis = Some(if self.debug {
                    diagnostic.contents(text.to_owned())
                } else {
                    diagnostic
                });
            }
        }
    }
}

pub(crate) fn message(error: &Error) -> String {
    let mut message = error.message.clone();
    if let Some(help) = &error.help {
        message.push_str(&format!("\n{help}"));
    }
    for frame in error.chain.iter().rev() {
        message.push_str(&format!("\n  in {}", frame.name));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxblade::{engine::Environment, region::Registration};

    #[test]
    fn transformed_revisions_replace_the_finder_slot_without_reusing_stale_programs() {
        let loader = FinderLoader::for_check();
        let programs = Arc::clone(&loader.programs);
        let env = Environment::builder(loader)
            .prepare_source(|_| "@piece()<b>prepared</b>@endpiece".into())
            .region_fn("piece", "endpiece", Registration::new("test", "1"), |_| {
                Ok(())
            })
            .unwrap()
            .build();

        // All originals prepare to identical text but their selection revisions differ.
        let mut previous = None;
        for revision in 0..32 {
            let source = Source::new("page", revision.to_string());
            let program = env.compile_source(&source, &mut SourceMap::new()).unwrap();
            let reused = env.compile_source(&source, &mut SourceMap::new()).unwrap();
            assert!(Arc::ptr_eq(&program, &reused));
            if let Some(previous) = previous {
                assert!(!Arc::ptr_eq(&program, &previous));
            }
            previous = Some(program);
            assert_eq!(programs.compiled.read().unwrap().len(), 1);
        }
    }
}
