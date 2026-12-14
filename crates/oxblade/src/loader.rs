//! View source loading contract. Implementations resolve names and namespaces.

use crate::{
    closures::ClosureStyle,
    engine::RenderBudget,
    error::{Error, ErrorKind, LimitDiagnostic, Result},
    region::Registration,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

/// An owned view source, suitable for file-backed and embedded templates.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    /// Filename or logical name used in diagnostics.
    pub name: String,
    /// Original template text.
    pub text: Arc<str>,
}

impl Source {
    /// Constructs a named template source.
    pub fn new(name: impl Into<String>, text: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
        }
    }
}

/// The engine's compilation settings that partition a loader's program cache.
///
/// Clones share their settings. Use the complete value as a cache key alongside
/// the prepared source and span file ID rather than inspecting individual settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CompileConfig(Arc<CompileSettings>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct CompileSettings {
    tag_namespaces: BTreeMap<String, String>,
    block_directives: BTreeMap<String, String>,
    lazy_blocks: BTreeSet<String>,
    inline_directives: BTreeMap<String, bool>,
    conditions: BTreeSet<String>,
    component_tags_disabled: bool,
    regions: BTreeMap<String, (String, Registration)>,
    closures: BTreeMap<String, ClosureRegistration>,
    template_directives: BTreeMap<String, Arc<str>>,
    prepare_hooks: Vec<(&'static str, &'static str)>,
    precompiler_hooks: Vec<(&'static str, &'static str)>,
    echo_source_hooks: Vec<(&'static str, &'static str)>,
    input_revision: Option<[u8; 32]>,
    markers: Option<crate::extend::MarkerConfig>,
    keys: Option<crate::extend::KeyConfig>,
    prefix_options: BTreeMap<String, crate::extend::PrefixComponentOptions>,
    prefix_exact: BTreeSet<String>,
}

// Blade needs a class name and a constructor parameter set before lowering a
// component tag. These are projection identities, not callable PHP classes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MarkerComponent {
    Class {
        name: String,
        parameters: BTreeSet<String>,
    },
    View(String),
}

pub(crate) type MarkerComponents = BTreeMap<String, MarkerComponent>;

impl CompileConfig {
    // Unlike Rust's Hash stream, this digest is independent of platform and toolchain.
    pub(crate) fn selection_identity(&self) -> [u8; 32] {
        use crate::region::hash_field;

        fn sequence<T>(
            hash: &mut blake3::Hasher,
            items: impl ExactSizeIterator<Item = T>,
            mut field: impl FnMut(&mut blake3::Hasher, T),
        ) {
            hash.update(&(items.len() as u64).to_le_bytes());
            for item in items {
                field(hash, item);
            }
        }

        let CompileSettings {
            tag_namespaces,
            block_directives,
            lazy_blocks,
            inline_directives,
            conditions,
            component_tags_disabled,
            regions,
            closures,
            template_directives,
            prepare_hooks,
            precompiler_hooks,
            echo_source_hooks,
            input_revision,
            markers,
            keys,
            prefix_options,
            prefix_exact,
        } = self.0.as_ref();
        let mut hash = blake3::Hasher::new_derive_key("oxblade region compile configuration v1");
        let pair = |hash: &mut blake3::Hasher, (key, value): (&String, &String)| {
            hash_field(hash, key.as_bytes());
            hash_field(hash, value.as_bytes());
        };
        sequence(&mut hash, tag_namespaces.iter(), pair);
        sequence(&mut hash, block_directives.iter(), pair);
        sequence(&mut hash, lazy_blocks.iter(), |hash, name| {
            hash_field(hash, name.as_bytes());
        });
        sequence(
            &mut hash,
            inline_directives.iter(),
            |hash, (name, newline)| {
                hash_field(hash, name.as_bytes());
                hash.update(&[u8::from(*newline)]);
            },
        );
        sequence(&mut hash, conditions.iter(), |hash, name| {
            hash_field(hash, name.as_bytes());
        });
        hash.update(&[u8::from(*component_tags_disabled)]);
        sequence(
            &mut hash,
            regions.iter(),
            |hash, (open, (close, registration))| {
                hash_field(hash, open.as_bytes());
                hash_field(hash, close.as_bytes());
                hash_field(hash, registration.id().as_bytes());
                hash_field(hash, registration.version().as_bytes());
                hash.update(&[u8::from(registration.early_completion_allowed())]);
            },
        );
        sequence(
            &mut hash,
            template_directives.iter(),
            |hash, (name, text)| {
                hash_field(hash, name.as_bytes());
                hash_field(hash, text.as_bytes());
            },
        );
        let hook = |hash: &mut blake3::Hasher, &(id, version): &(&str, &str)| {
            hash_field(hash, id.as_bytes());
            hash_field(hash, version.as_bytes());
        };
        sequence(&mut hash, prepare_hooks.iter(), hook);
        sequence(&mut hash, precompiler_hooks.iter(), hook);
        hash.update(&[u8::from(input_revision.is_some())]);
        if let Some(revision) = input_revision {
            hash.update(revision);
        }
        // Keep existing descriptors valid when there are no echo source transforms.
        if !echo_source_hooks.is_empty() {
            sequence(&mut hash, echo_source_hooks.iter(), hook);
        }
        if !closures.is_empty() {
            hash_field(&mut hash, b"closures");
            sequence(&mut hash, closures.iter(), |hash, (open, entry)| {
                hash_field(hash, open.as_bytes());
                hash_field(hash, entry.close.as_bytes());
                hash_field(hash, entry.registration.id().as_bytes());
                hash_field(hash, entry.registration.version().as_bytes());
                hash.update(&[u8::from(entry.registration.early_completion_allowed())]);
                hash_field(hash, entry.style.lead.as_bytes());
                hash_field(hash, entry.style.trail.as_bytes());
                hash_field(hash, entry.style.at_site.as_bytes());
            });
        }
        if let Some(markers) = markers {
            markers.hash_selection(&mut hash);
        }
        if let Some(keys) = keys {
            keys.hash_selection(&mut hash);
        }
        if !prefix_options.is_empty() {
            hash_field(&mut hash, b"prefix_options");
            sequence(
                &mut hash,
                prefix_options.iter(),
                |hash, (prefix, options)| {
                    hash_field(hash, prefix.as_bytes());
                    hash.update(&[
                        u8::from(options.preserves_slots()),
                        u8::from(options.preserves_closing_newline()),
                    ]);
                },
            );
            sequence(&mut hash, prefix_exact.iter(), |hash, name| {
                hash_field(hash, name.as_bytes());
            });
        }
        *hash.finalize().as_bytes()
    }

    /// Returns whether this configuration uses the default compilation settings.
    pub fn is_default(&self) -> bool {
        *self.0 == CompileSettings::default()
    }

    pub(crate) fn has_structural(&self) -> bool {
        self.0.markers.is_some() || self.0.keys.is_some()
    }

    pub(crate) fn keys(&self) -> Option<&crate::extend::KeyConfig> {
        self.0.keys.as_ref()
    }

    pub(crate) fn set_keys(&mut self, keys: crate::extend::KeyConfig) {
        Arc::make_mut(&mut self.0).keys = Some(keys);
    }

    pub(crate) fn markers(&self) -> Option<&crate::extend::MarkerConfig> {
        self.0.markers.as_ref()
    }

    pub(crate) fn set_marker_components(
        &mut self,
        components: MarkerComponents,
        namespaces: BTreeMap<String, String>,
    ) {
        let data = Arc::make_mut(&mut self.0);
        let components = Arc::new(components);
        let namespaces = Arc::new(namespaces);
        if let Some(markers) = &mut data.markers {
            markers.components = components.clone();
            markers.namespaces = namespaces.clone();
        }
        if let Some(keys) = &mut data.keys {
            keys.components = components;
            keys.namespaces = namespaces;
        }
    }

    #[cfg(feature = "structural")]
    pub(crate) fn structural_components(
        &self,
    ) -> Option<(&MarkerComponents, &BTreeMap<String, String>)> {
        if let Some(markers) = self.markers() {
            Some((&markers.components, &markers.namespaces))
        } else {
            self.keys()
                .map(|keys| (keys.components.as_ref(), keys.namespaces.as_ref()))
        }
    }

    pub(crate) fn with_marker_views(&self, views: MarkerComponents) -> Self {
        let mut config = self.clone();
        let data = Arc::make_mut(&mut config.0);
        if let Some(markers) = &mut data.markers {
            Arc::make_mut(&mut markers.components).extend(views.clone());
        }
        if let Some(keys) = &mut data.keys {
            Arc::make_mut(&mut keys.components).extend(views);
        }
        config
    }

    #[cfg(feature = "structural")]
    pub(crate) fn set_markers(&mut self, markers: crate::extend::MarkerConfig) {
        Arc::make_mut(&mut self.0).markers = Some(markers);
    }

    pub(crate) fn clear_structural(&mut self) {
        let data = Arc::make_mut(&mut self.0);
        data.markers = None;
        data.keys = None;
    }

    pub(crate) fn inline_directives(&self) -> &BTreeMap<String, bool> {
        &self.0.inline_directives
    }

    pub(crate) fn set_inline_directive(&mut self, name: &str, consumes_newline: bool) {
        Arc::make_mut(&mut self.0)
            .inline_directives
            .insert(name.to_owned(), consumes_newline);
    }

    pub(crate) fn remove_inline_directive(&mut self, name: &str) {
        if self.0.inline_directives.contains_key(name) {
            Arc::make_mut(&mut self.0).inline_directives.remove(name);
        }
    }

    pub(crate) fn conditions(&self) -> &BTreeSet<String> {
        &self.0.conditions
    }

    pub(crate) fn register_condition(&mut self, name: &str) {
        Arc::make_mut(&mut self.0)
            .conditions
            .insert(name.to_owned());
    }

    pub(crate) fn tag_namespaces(&self) -> &BTreeMap<String, String> {
        &self.0.tag_namespaces
    }

    pub(crate) fn register_tag_namespace(&mut self, namespace: String, prefix: String) {
        Arc::make_mut(&mut self.0)
            .tag_namespaces
            .insert(namespace, prefix);
    }

    pub(crate) fn set_prefix_options(
        &mut self,
        options: BTreeMap<String, crate::extend::PrefixComponentOptions>,
        exact: BTreeSet<String>,
    ) {
        let data = Arc::make_mut(&mut self.0);
        if options.values().any(|entry| !entry.is_default()) {
            data.prefix_options = options;
            data.prefix_exact = exact;
        } else {
            data.prefix_options.clear();
            data.prefix_exact.clear();
        }
    }

    pub(crate) fn prefix_options_for(
        &self,
        name: &str,
    ) -> Option<crate::extend::PrefixComponentOptions> {
        if self.0.prefix_options.is_empty()
            || name == "dynamic-component"
            || self.0.prefix_exact.contains(name)
            || !name.bytes().all(crate::lexer::component_name_byte)
        {
            return None;
        }
        self.0
            .prefix_options
            .iter()
            .filter_map(|(prefix, options)| {
                let suffix = name.strip_prefix(prefix)?.strip_prefix('-')?;
                (!prefix.is_empty() && !suffix.is_empty()).then_some((*options, prefix.len() + 1))
            })
            .max_by_key(|(_, suffix_start)| *suffix_start)
            .map(|(options, _)| options)
    }

    #[cfg(feature = "structural")]
    pub(crate) fn has_preserve_slots(&self) -> bool {
        self.0
            .prefix_options
            .values()
            .any(|options| options.preserves_slots())
    }

    pub(crate) fn preserves_slots(&self, name: &str) -> bool {
        self.prefix_options_for(name)
            .is_some_and(crate::extend::PrefixComponentOptions::preserves_slots)
    }

    pub(crate) fn preserves_closing_newline(&self, name: &str) -> bool {
        self.prefix_options_for(name)
            .is_some_and(crate::extend::PrefixComponentOptions::preserves_closing_newline)
    }

    pub(crate) fn block_directives(&self) -> &BTreeMap<String, String> {
        &self.0.block_directives
    }

    pub(crate) fn set_block_directive(&mut self, name: &str, end: &str, lazy: bool) {
        let config = Arc::make_mut(&mut self.0);
        config
            .block_directives
            .insert(name.to_owned(), end.to_owned());
        if lazy {
            config.lazy_blocks.insert(name.to_owned());
        } else {
            config.lazy_blocks.remove(name);
        }
    }

    pub(crate) fn remove_block_directive(&mut self, name: &str) -> bool {
        if !self.0.block_directives.contains_key(name) {
            return false;
        }
        let config = Arc::make_mut(&mut self.0);
        config.lazy_blocks.remove(name);
        config.block_directives.remove(name).is_some()
    }

    pub(crate) fn regions(&self) -> &BTreeMap<String, (String, Registration)> {
        &self.0.regions
    }

    pub(crate) fn register_region(&mut self, open: &str, close: &str, registration: Registration) {
        let config = Arc::make_mut(&mut self.0);
        // Only disjoint pairs compile. Later overlapping registrations replace earlier ones,
        // whichever kind of pair registered them.
        config
            .regions
            .retain(|head, (tail, _)| disjoint(head, tail, open, close));
        config
            .closures
            .retain(|head, entry| disjoint(head, &entry.close, open, close));
        config
            .regions
            .insert(open.into(), (close.into(), registration));
    }

    pub(crate) fn closures(&self) -> &BTreeMap<String, ClosureRegistration> {
        &self.0.closures
    }

    pub(crate) fn register_closure(
        &mut self,
        open: &str,
        close: &str,
        registration: Registration,
        style: ClosureStyle,
    ) {
        let config = Arc::make_mut(&mut self.0);
        config
            .regions
            .retain(|head, (tail, _)| disjoint(head, tail, open, close));
        config
            .closures
            .retain(|head, entry| disjoint(head, &entry.close, open, close));
        config.closures.insert(
            open.into(),
            ClosureRegistration {
                close: close.into(),
                registration,
                style,
            },
        );
    }

    pub(crate) fn templates(&self) -> &BTreeMap<String, Arc<str>> {
        &self.0.template_directives
    }

    pub(crate) fn set_template(&mut self, name: &str, template: Arc<str>) {
        Arc::make_mut(&mut self.0)
            .template_directives
            .insert(name.into(), template);
    }

    pub(crate) fn remove_template(&mut self, name: &str) {
        if self.0.template_directives.contains_key(name) {
            Arc::make_mut(&mut self.0).template_directives.remove(name);
        }
    }

    pub(crate) fn register_source_hook(&mut self, registration: Registration, precompiler: bool) {
        let config = Arc::make_mut(&mut self.0);
        let hooks = if precompiler {
            &mut config.precompiler_hooks
        } else {
            &mut config.prepare_hooks
        };
        hooks.push((registration.id(), registration.version()));
    }

    pub(crate) fn register_echo_source(&mut self, registration: Registration) {
        Arc::make_mut(&mut self.0)
            .echo_source_hooks
            .push((registration.id(), registration.version()));
    }

    /// Returns the stable cache slot without the source revision or template expansion text.
    ///
    /// A cache can replace superseded source or expansion revisions in the same slot.
    /// The slot retains template directive names and other settings. Compare the full
    /// configuration on lookup before reusing a compiled program.
    pub fn cache_slot(&self) -> Self {
        let mut slot = self.clone();
        if self.0.input_revision.is_some() || !self.0.template_directives.is_empty() {
            let config = Arc::make_mut(&mut slot.0);
            config.input_revision = None;
            if !config.template_directives.is_empty() {
                let empty: Arc<str> = "".into();
                for expansion in config.template_directives.values_mut() {
                    *expansion = Arc::clone(&empty);
                }
            }
        }
        slot
    }

    pub(crate) fn with_input_revision(&self, revision: [u8; 32]) -> Self {
        let mut config = self.clone();
        Arc::make_mut(&mut config.0).input_revision = Some(revision);
        config
    }

    pub(crate) fn component_tags_enabled(&self) -> bool {
        !self.0.component_tags_disabled
    }

    pub(crate) fn disable_component_tags(&mut self) {
        Arc::make_mut(&mut self.0).component_tags_disabled = true;
    }
}

/// A closure directive pair as far as the compile cache key is concerned.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ClosureRegistration {
    pub(crate) close: String,
    pub(crate) registration: Registration,
    pub(crate) style: ClosureStyle,
}

fn disjoint(head: &str, tail: &str, open: &str, close: &str) -> bool {
    head != open && head != close && tail != open && tail != close
}

/// Resolves a view name to its source. Implementations own namespace and path lookup.
pub trait Loader {
    /// Loads a view by its logical name.
    ///
    /// Keys in a region catalogue are reopened through this method. A loader that serves
    /// those keys must return current source bytes so the engine can reject stale selections.
    fn load(&self, name: &str) -> Result<Source>;

    /// Loads the entry view when the host selects it independently of nested lookups.
    #[doc(hidden)]
    fn load_entry(&self, name: &str) -> Result<Source> {
        self.load(name)
    }

    /// Records whether a bound selection used the loader's separate root lookup.
    #[doc(hidden)]
    fn region_root_lookup(&self, _name: &str) -> bool {
        false
    }

    /// Records the origin of the exact source used by a bound selection.
    #[doc(hidden)]
    fn region_source_uses_root_lookup(&self, name: &str, _source: &Source) -> bool {
        self.region_root_lookup(name)
    }

    /// Reopens a bound selection using the same lookup that minted it.
    #[doc(hidden)]
    fn load_region_source(&self, name: &str, _root_lookup: bool) -> Result<Source> {
        self.load(name)
    }

    /// Reopens a source for compile-only region validation. Bound filesystem
    /// reads and charge the source name and bytes before copying or compiling.
    /// For trusted binary-embedded sources with no raw length API, at most one
    /// linear UTF-8 validation may precede the charge, which must follow immediately.
    #[doc(hidden)]
    fn load_region_source_bounded(
        &self,
        name: &str,
        _root_lookup: bool,
        _budget: &RenderBudget,
    ) -> Result<Source> {
        Err(missing_view(name))
    }

    /// Compiles a prepared source or reuses a program for its exact source and span file ID.
    ///
    /// The default [`Self::compile_with_config`] uses this hook only for the
    /// default [`CompileConfig`].
    fn compile(
        &self,
        _source: &Source,
        _file: crate::span::FileId,
        compile: &mut dyn FnMut() -> Result<crate::compile::Program>,
    ) -> Result<Arc<crate::compile::Program>> {
        compile().map(Arc::new)
    }

    /// Compiles a prepared source with the engine's compilation settings.
    ///
    /// The default implementation delegates to [`Self::compile`] for the default
    /// configuration and calls the compiler directly for any other configuration.
    /// This also receives template-directive expansions. For such input, the prepared
    /// text holds the original prepared bytes followed by generated text used by the
    /// compiler's token stream. Call the supplied compiler rather than re-lexing it.
    ///
    /// A shared cache must key on the complete configuration, prepared source and file ID.
    fn compile_with_config(
        &self,
        source: &Source,
        file: crate::span::FileId,
        config: &CompileConfig,
        compile: &mut dyn FnMut() -> Result<crate::compile::Program>,
    ) -> Result<Arc<crate::compile::Program>> {
        if config.is_default() {
            self.compile(source, file, compile)
        } else {
            compile().map(Arc::new)
        }
    }

    /// Observes a render failure while the render's source map is still available.
    fn diagnose(&self, _error: &crate::error::Error, _sources: &crate::span::SourceMap) {}

    /// Searches the loader's anonymous component views.
    fn find_component(&self, name: &str) -> Result<Option<Source>> {
        for view in component_views(name) {
            if let Some(source) = self.find(&view)? {
                return Ok(Some(source));
            }
        }
        Ok(None)
    }

    /// Checks whether a logical view exists for Blade's marker projection.
    ///
    /// This is a metadata lookup. Do not read template contents or run view
    /// code here. Custom loaders may keep the default synthetic fallback.
    #[doc(hidden)]
    fn marker_view_exists(&self, _name: &str) -> bool {
        false
    }

    /// Returns the winning Blade logical name from registered anonymous paths.
    ///
    /// Implementations may check file metadata but must not load templates.
    #[doc(hidden)]
    fn marker_anonymous_path_view(&self, _tag: &str) -> Option<String> {
        None
    }

    /// Searches an optional view. Override to distinguish missing files from load failures.
    fn find(&self, name: &str) -> Result<Option<Source>> {
        match self.load(name) {
            Ok(source) => Ok(Some(source)),
            Err(error) if error.kind == crate::error::ErrorKind::Load => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Returns the logical names tried for an anonymous component, in Blade's order.
pub fn component_views(name: &str) -> Vec<String> {
    let (namespace, name) = name
        .split_once("::")
        .map_or((None, name), |(ns, name)| (Some(ns), name));
    let leaf = name.rsplit('.').next().unwrap_or(name);
    let prefix = namespace.map_or_else(
        || format!("components.{name}"),
        |ns| format!("{ns}::{name}"),
    );
    vec![
        prefix.clone(),
        format!("{prefix}.index"),
        format!("{prefix}.{leaf}"),
    ]
}

/// A loader that keeps its views in memory: for tests, examples and templates compiled into the binary.
///
/// ```
/// use oxblade::{engine::Environment, loader::{Loader, MemoryLoader}};
/// use serde_json::json;
///
/// let views = MemoryLoader::new()
///     .view("welcome", "Hello, {{ name }}!")
///     .view("mail::banner", "<b>Notice</b>");
/// assert_eq!(&*views.load("welcome").unwrap().text, "Hello, {{ name }}!");
/// assert!(views.load("missing").is_err());
///
/// let env = Environment::builder(views).build();
/// assert_eq!(env.render_json("mail::banner", &json!({}))?, "<b>Notice</b>");
/// # Ok::<(), oxblade::error::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct MemoryLoader {
    views: indexmap::IndexMap<String, Arc<str>>,
}

impl MemoryLoader {
    /// Creates a loader with no views.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a view under its logical name, such as `welcome` or `components.alert`, replacing any view of
    /// the same name.
    pub fn view(mut self, name: impl Into<String>, text: impl Into<Arc<str>>) -> Self {
        self.insert(name, text);
        self
    }

    /// Adds or replaces a view in place.
    pub fn insert(&mut self, name: impl Into<String>, text: impl Into<Arc<str>>) {
        self.views.insert(name.into(), text.into());
    }
}

impl Loader for MemoryLoader {
    fn load(&self, name: &str) -> Result<Source> {
        self.views
            .get(name)
            .map(|text| Source::new(name, Arc::clone(text)))
            .ok_or_else(|| missing_view(name))
    }

    fn marker_view_exists(&self, name: &str) -> bool {
        self.views.contains_key(name)
    }

    fn load_region_source_bounded(
        &self,
        name: &str,
        _: bool,
        budget: &RenderBudget,
    ) -> Result<Source> {
        let text = self.views.get(name).ok_or_else(|| missing_view(name))?;
        budget.charge_work(name.len())?;
        charge_source_bytes(budget, text.len())?;
        Ok(Source::new(name, Arc::clone(text)))
    }
}

/// A filesystem loader for `.blade.html` views and package overrides.
///
/// ```
/// use oxblade::{engine::Environment, loader::FilesystemLoader};
/// use serde_json::json;
///
/// let dir = tempfile::tempdir()?;
/// std::fs::write(dir.path().join("hello.blade.html"), "Hi, {{ name }}!")?;
///
/// let env = Environment::builder(FilesystemLoader::new(dir.path())).build();
/// assert_eq!(env.render_json("hello", &json!({ "name": "Ada" }))?, "Hi, Ada!");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct FilesystemLoader {
    roots: Vec<PathBuf>,
    namespaces: indexmap::IndexMap<String, Vec<PathBuf>>,
    anonymous: Vec<PathBuf>,
    marker_paths: Vec<(PathBuf, String, u128)>,
}

impl FilesystemLoader {
    /// Creates a loader with the primary application view root.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            roots: vec![root.into()],
            namespaces: Default::default(),
            anonymous: Vec::new(),
            marker_paths: Vec::new(),
        }
    }

    /// Adds another application view root in lookup order.
    pub fn root(mut self, root: impl Into<PathBuf>) -> Self {
        self.roots.push(root.into());
        self
    }

    /// Registers another unprefixed anonymous component search path.
    pub fn anonymous_path(mut self, root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        self.register_marker_path(&root, "");
        self.anonymous.push(root);
        self
    }

    pub(crate) fn prefixed_anonymous_path(mut self, prefix: &str, root: PathBuf) -> Self {
        self.register_marker_path(&root, prefix);
        self.namespace(prefix, root)
    }

    fn register_marker_path(&mut self, root: &Path, prefix: &str) {
        let path = root.to_string_lossy();
        let seed = if matches!(prefix, "" | "0") {
            &path
        } else {
            prefix
        };
        let hash = xxhash_rust::xxh3::xxh3_128(seed.as_bytes());
        self.marker_paths
            .push((root.to_owned(), prefix.to_owned(), hash));
    }

    /// Registers a package or anonymous-component namespace.
    pub fn namespace(mut self, name: impl Into<String>, root: impl Into<PathBuf>) -> Self {
        self.namespaces
            .entry(name.into())
            .or_default()
            .push(root.into());
        self
    }
}

impl Loader for FilesystemLoader {
    fn load(&self, name: &str) -> Result<Source> {
        self.find(name)?.ok_or_else(|| missing_view(name))
    }

    fn find_component(&self, name: &str) -> Result<Option<Source>> {
        let views = component_views(name);
        for view in &views {
            if let Some(source) = self.find(view)? {
                return Ok(Some(source));
            }
        }
        if !name.contains("::") {
            for root in &self.anonymous {
                for view in &views {
                    let logical = view.strip_prefix("components.").unwrap_or(view);
                    if let Some(source) = read_source(&root.join(relative_view(logical)?))? {
                        return Ok(Some(source));
                    }
                }
            }
        }
        Ok(None)
    }

    fn marker_view_exists(&self, name: &str) -> bool {
        self.find_source(name, |path| Ok(path.is_file().then_some(())))
            .is_ok_and(|source| source.is_some())
    }

    fn marker_anonymous_path_view(&self, tag: &str) -> Option<String> {
        for (index, (_, prefix, hash)) in self.marker_paths.iter().enumerate() {
            let local = match tag.split_once("::") {
                Some((namespace, local)) if namespace == prefix => local,
                Some(_) => continue,
                None => tag,
            };
            if self.marker_paths[..index]
                .iter()
                .any(|(_, seen_prefix, seen_hash)| seen_prefix == prefix && seen_hash == hash)
            {
                continue;
            }
            let leaf = local.rsplit('.').next().unwrap_or(local);
            for name in [
                local.to_owned(),
                format!("{local}.index"),
                format!("{local}.{leaf}"),
            ] {
                if let Ok(relative) = relative_view(&name)
                    && self
                        .marker_paths
                        .iter()
                        .filter(|(_, _, candidate_hash)| candidate_hash == hash)
                        .any(|(root, _, _)| root.join(&relative).is_file())
                {
                    return Some(format!("{hash:032x}::{name}"));
                }
            }
        }
        None
    }

    fn find(&self, name: &str) -> Result<Option<Source>> {
        self.find_source(name, read_source)
    }

    fn load_region_source_bounded(
        &self,
        name: &str,
        _: bool,
        budget: &RenderBudget,
    ) -> Result<Source> {
        self.find_source(name, |path| read_region_file(path, budget))?
            .ok_or_else(|| missing_view(name))
    }
}

impl FilesystemLoader {
    fn find_source<T>(
        &self,
        name: &str,
        read: impl Fn(&Path) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let (namespace, logical) = name
            .split_once("::")
            .map_or((None, name), |(ns, view)| (Some(ns), view));
        if namespace.is_some_and(|ns| !valid_segment(ns)) {
            return Err(invalid_view());
        }
        let relative = relative_view(logical)?;
        let mut candidates = Vec::new();
        if let Some(namespace) = namespace {
            candidates.extend(
                self.roots
                    .iter()
                    .map(|root| root.join("vendor").join(namespace).join(&relative)),
            );
            if let Some(roots) = self.namespaces.get(namespace) {
                candidates.extend(roots.iter().map(|root| root.join(&relative)));
            }
        } else {
            candidates.extend(self.roots.iter().map(|root| root.join(&relative)));
        }
        for path in candidates {
            if let Some(source) = read(&path)? {
                return Ok(Some(source));
            }
        }
        Ok(None)
    }
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
}

fn relative_view(name: &str) -> Result<PathBuf> {
    if !name.split('.').all(valid_segment) {
        return Err(invalid_view());
    }
    let mut relative = name.split('.').collect::<PathBuf>();
    if let Some(file) = relative.file_name() {
        relative.set_file_name(format!("{}.blade.html", file.to_string_lossy()));
    }
    Ok(relative)
}

fn invalid_view() -> crate::error::Error {
    crate::error::Error::new(crate::error::ErrorKind::Load, "invalid view name", None)
}

fn read_source_error(error: io::Error) -> Error {
    Error::new(
        ErrorKind::Load,
        format!("cannot read view source: {}", error.kind()),
        None,
    )
}

fn read_source(path: &Path) -> Result<Option<Source>> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let source = fs::read_to_string(path).map_err(read_source_error)?;
            Ok(Some(Source::new(path.to_string_lossy(), source)))
        }
        Ok(_) => Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(read_source_error(error)),
    }
}

/// Charges source bytes under both the work and span-size ceilings.
#[doc(hidden)]
pub fn charge_source_bytes(budget: &RenderBudget, length: usize) -> Result<()> {
    u32::try_from(length).map_err(|_| LimitDiagnostic::ViewSourceSize.error(None))?;
    budget.charge_work(length)
}

/// Loads a regular file for region validation, with at most one lookahead byte.
#[doc(hidden)]
pub fn read_region_file(path: &Path, budget: &RenderBudget) -> Result<Option<Source>> {
    let missing = |error: &io::Error| {
        matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Ok(None),
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(read_source_error(error)),
        Ok(_) => {}
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(read_source_error(error)),
    };
    let metadata = file.metadata().map_err(read_source_error)?;
    if !metadata.is_file() {
        return Ok(None);
    }
    let name = path.to_string_lossy();
    budget.charge_work(name.len())?;
    let span_limit = u64::from(u32::MAX);
    let work_limit = budget.remaining_work() as u64;
    if metadata.len() > span_limit {
        return Err(LimitDiagnostic::ViewSourceSize.error(None));
    }
    if metadata.len() > work_limit {
        return Err(LimitDiagnostic::Work.error(None));
    }
    // The metadata fast path is not a bound if the file grows during the read.
    let mut bytes = Vec::new();
    file.take(span_limit.min(work_limit) + 1)
        .read_to_end(&mut bytes)
        .map_err(read_source_error)?;
    charge_source_bytes(budget, bytes.len())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| read_source_error(io::Error::from(io::ErrorKind::InvalidData)))?;
    Ok(Some(Source::new(name, text)))
}

/// Constructs a missing-view diagnostic without including the requested name.
pub fn missing_view(_name: &str) -> crate::error::Error {
    crate::error::Error::new(crate::error::ErrorKind::Load, "view not found", None)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn marker_anonymous_path_view_checks_all_shared_prefix_roots_per_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir_all(first.join("panel")).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("panel/index.blade.html"), "FIRST-INDEX").unwrap();
        fs::write(second.join("panel.blade.html"), "SECOND-DIRECT").unwrap();

        let loader = FilesystemLoader::new(dir.path())
            .prefixed_anonymous_path("ui", first.clone())
            .prefixed_anonymous_path("ui", second.clone());
        let hash = xxhash_rust::xxh3::xxh3_128(b"ui");

        assert_eq!(
            loader.marker_anonymous_path_view("ui::panel"),
            Some(format!("{hash:032x}::panel"))
        );
        assert_eq!(
            loader.marker_anonymous_path_view("panel"),
            Some(format!("{hash:032x}::panel"))
        );
        let source = loader.find_component("ui::panel").unwrap().unwrap();
        assert_eq!(&*source.text, "SECOND-DIRECT");
    }

    #[test]
    fn marker_anonymous_path_view_keeps_distinct_unprefixed_hashes_in_path_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir_all(first.join("panel")).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("panel/index.blade.html"), "FIRST-INDEX").unwrap();
        fs::write(second.join("panel.blade.html"), "SECOND-DIRECT").unwrap();

        let loader = FilesystemLoader::new(dir.path())
            .anonymous_path(&first)
            .anonymous_path(&second);
        let first_hash = xxhash_rust::xxh3::xxh3_128(first.to_string_lossy().as_bytes());

        assert_eq!(
            loader.marker_anonymous_path_view("panel"),
            Some(format!("{first_hash:032x}::panel.index"))
        );
        let source = loader.find_component("panel").unwrap().unwrap();
        assert_eq!(&*source.text, "FIRST-INDEX");
    }
}
