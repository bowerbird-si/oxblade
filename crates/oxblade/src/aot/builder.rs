//! Build-script driver (`build.rs`) for ahead-of-time Blade template compilation.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use crate::error::{Error, ErrorKind, Result};

const DEFAULT_OUT_FILE: &str = "oxblade_compiled.rs";
const VIEW_SUFFIX: &str = ".blade.html";

/// Configures and runs ahead-of-time Blade template compilation from `build.rs`.
///
/// ```no_run
/// // build.rs
/// oxblade::aot::Builder::new("resources/views")
///     .compile()
///     .expect("compile Blade templates");
/// ```
#[derive(Clone, Debug)]
pub struct Builder {
    views_dir: PathBuf,
    out_file: Option<PathBuf>,
    include: BTreeSet<String>,
    exclude: BTreeSet<String>,
    emit_rerun: bool,
}

impl Builder {
    /// Starts a build-script compiler rooted at `views_dir`.
    pub fn new(views_dir: impl Into<PathBuf>) -> Self {
        Self {
            views_dir: views_dir.into(),
            out_file: None,
            include: BTreeSet::new(),
            exclude: BTreeSet::new(),
            emit_rerun: true,
        }
    }

    /// Overrides the output Rust file path (defaults to `$OUT_DIR/oxblade_compiled.rs`).
    pub fn out_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.out_file = Some(path.into());
        self
    }

    /// Restricts codegen to the named view (can be called multiple times).
    ///
    /// Referenced layouts, includes, and anonymous components in the views directory are still
    /// loaded so selected views can inline them.
    pub fn include_view(mut self, name: impl Into<String>) -> Self {
        self.include.insert(name.into());
        self
    }

    /// Excludes a view from AOT codegen (for example, a view that uses dynamic runtime features).
    pub fn exclude_view(mut self, name: impl Into<String>) -> Self {
        self.exclude.insert(name.into());
        self
    }

    /// Controls whether `cargo:rerun-if-changed=...` lines are printed to stdout (default `true`).
    pub fn emit_rerun_if_changed(mut self, enabled: bool) -> Self {
        self.emit_rerun = enabled;
        self
    }

    /// Discovers all `.blade.html` files under `views_dir`, compiles selected views to Rust, and
    /// writes the generated file.
    pub fn compile(&self) -> Result<PathBuf> {
        let root = fs::canonicalize(&self.views_dir).map_err(|err| {
            Error::new(
                ErrorKind::Load,
                format!(
                    "cannot access views directory `{}`: {err}",
                    self.views_dir.display()
                ),
                None,
            )
        })?;
        if !root.is_dir() {
            return Err(Error::new(
                ErrorKind::Load,
                format!("views path `{}` is not a directory", root.display()),
                None,
            ));
        }

        self.emit_rerun_path(&root)?;

        let mut views = BTreeMap::new();
        let mut active_dirs = BTreeSet::new();
        active_dirs.insert(root.clone());
        self.collect_views(&root, &root, Path::new(""), &mut active_dirs, &mut views)?;

        let selected: Option<BTreeSet<String>> =
            if !self.include.is_empty() || !self.exclude.is_empty() {
                for name in &self.include {
                    if !views.contains_key(name) {
                        return Err(Error::new(
                            ErrorKind::Load,
                            format!(
                                "included view `{name}` not found under `{}`",
                                root.display()
                            ),
                            None,
                        ));
                    }
                }
                let mut set = if self.include.is_empty() {
                    views.keys().cloned().collect()
                } else {
                    self.include.clone()
                };
                for ex in &self.exclude {
                    set.remove(ex);
                }
                Some(set)
            } else {
                None
            };

        let generated = super::codegen::compile_selected_views(&views, selected.as_ref())?;

        let out_path = match &self.out_file {
            Some(path) => path.clone(),
            None => {
                let out_dir = std::env::var_os("OUT_DIR").ok_or_else(|| {
                    Error::new(
                        ErrorKind::Load,
                        "OUT_DIR is not set; call Builder::out_file(...) outside build.rs",
                        None,
                    )
                })?;
                PathBuf::from(out_dir).join(DEFAULT_OUT_FILE)
            }
        };

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!(
                        "cannot create output directory `{}`: {err}",
                        parent.display()
                    ),
                    None,
                )
            })?;
        }

        // Write only when contents changed so incremental builds stay fast.
        let unchanged = fs::read_to_string(&out_path)
            .ok()
            .is_some_and(|existing| existing == generated);
        if !unchanged {
            fs::write(&out_path, generated).map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!("cannot write `{}`: {err}", out_path.display()),
                    None,
                )
            })?;
        }

        Ok(out_path)
    }

    fn emit_rerun_path(&self, path: &Path) -> Result<()> {
        if !self.emit_rerun {
            return Ok(());
        }
        let text = path.to_str().ok_or_else(|| {
            Error::new(
                ErrorKind::Compile,
                format!("non-UTF-8 template path `{}`", path.display()),
                None,
            )
        })?;
        if text.contains(['\n', '\r']) {
            return Err(Error::new(
                ErrorKind::Compile,
                format!(
                    "template path `{}` contains newline characters",
                    path.display()
                ),
                None,
            ));
        }
        println!("cargo:rerun-if-changed={text}");
        Ok(())
    }

    fn collect_views(
        &self,
        root: &Path,
        dir: &Path,
        logical_prefix: &Path,
        active_dirs: &mut BTreeSet<PathBuf>,
        out: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!("cannot read directory `{}`: {err}", dir.display()),
                    None,
                )
            })?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!("cannot list directory `{}`: {err}", dir.display()),
                    None,
                )
            })?
            .into_iter()
            .map(|e| e.path())
            .collect();
        entries.sort();

        for path in entries {
            let Some(file_name) = path.file_name() else {
                continue;
            };
            let logical_rel = logical_prefix.join(file_name);

            let meta = fs::symlink_metadata(&path).map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!("cannot inspect `{}`: {err}", path.display()),
                    None,
                )
            })?;
            let is_symlink = meta.file_type().is_symlink();
            let canonical = fs::canonicalize(&path).map_err(|err| {
                Error::new(
                    ErrorKind::Load,
                    format!("cannot resolve `{}`: {err}", path.display()),
                    None,
                )
            })?;
            if !canonical.starts_with(root) {
                let kind_word = if is_symlink {
                    "template symlink"
                } else {
                    "template path"
                };
                return Err(Error::new(
                    ErrorKind::Compile,
                    format!(
                        "{kind_word} `{}` escapes views root `{}`",
                        path.display(),
                        root.display()
                    ),
                    None,
                ));
            }
            if canonical.is_dir() {
                if !active_dirs.insert(canonical.clone()) {
                    return Err(Error::new(
                        ErrorKind::Compile,
                        format!("directory symlink cycle detected at `{}`", path.display()),
                        None,
                    ));
                }
                self.emit_rerun_path(&path)?;
                let res = self.collect_views(root, &canonical, &logical_rel, active_dirs, out);
                active_dirs.remove(&canonical);
                res?;
            } else if canonical.is_file() {
                // Skip non-.blade.html files before UTF-8 validation so unrelated assets do not fail builds.
                if !file_name
                    .as_encoded_bytes()
                    .ends_with(VIEW_SUFFIX.as_bytes())
                {
                    continue;
                }
                let rel_str = logical_rel.to_str().ok_or_else(|| {
                    Error::new(
                        ErrorKind::Compile,
                        format!("non-UTF-8 template path `{}`", logical_rel.display()),
                        None,
                    )
                })?;
                let Some(stem) = rel_str.strip_suffix(VIEW_SUFFIX) else {
                    continue;
                };
                self.emit_rerun_path(&path)?;
                if is_symlink && canonical != path {
                    self.emit_rerun_path(&canonical)?;
                }
                let view_name = stem.replace([std::path::MAIN_SEPARATOR, '/'], ".");
                let source = fs::read_to_string(&canonical).map_err(|err| {
                    Error::new(
                        ErrorKind::Load,
                        format!("cannot read template `{}`: {err}", canonical.display()),
                        None,
                    )
                })?;
                if out.insert(view_name.clone(), source).is_some() {
                    return Err(Error::new(
                        ErrorKind::Compile,
                        format!("duplicate view name `{view_name}` at `{}`", path.display()),
                        None,
                    ));
                }
            }
        }
        Ok(())
    }
}
