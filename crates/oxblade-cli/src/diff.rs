//! Replay committed PHP changes on the migrated view directory.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::{
    destination::Destination,
    is_blade,
    merge::{self, Labels},
    migration,
    php::Config,
    renames::Preset,
    report::Report,
    work::{Sources, source_dirs},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(crate) fn replay(
    revisions: &str,
    source: &Path,
    out: &Path,
    config: Option<&Path>,
    preset: Option<Preset>,
    mut report: Option<&mut Report>,
) -> Result<usize> {
    let (old, new) = revisions
        .split_once("..")
        .filter(|(old, new)| !old.is_empty() && !new.is_empty() && !new.starts_with('.'))
        .ok_or("--diff requires two commit revisions in the form old..new")?;
    let existing = source
        .ancestors()
        .find(|ancestor| ancestor.exists())
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = if existing.is_dir() {
        existing
    } else {
        existing
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let source = if source.exists() {
        fs::canonicalize(source)?
    } else {
        let suffix = source.strip_prefix(existing).unwrap_or(source);
        fs::canonicalize(existing)?.join(suffix)
    };
    let root = String::from_utf8(checked(
        Command::new("git")
            .current_dir(dir)
            .args(["rev-parse", "--show-toplevel"]),
    )?)?;
    let root = Path::new(root.trim_end_matches('\n'));
    let git = Git { root };
    let old = git.revision(old)?;
    let new = git.revision(new)?;
    let source_path = source.strip_prefix(root)?;
    let single = is_blade(&source);
    let prefix = if single { Path::new("") } else { source_path };
    let filter = |path: &str| {
        let path = Path::new(path);
        is_blade(path) && path.starts_with(source_path)
    };
    let old_tree = git.views(&old, &filter)?;
    let new_tree = git.views(&new, &filter)?;
    let config_file = config.unwrap_or(Path::new("oxblade-migrate.toml"));
    let absolute_config = if config.is_none() && !config_file.exists() {
        root.join(config_file)
    } else {
        std::path::absolute(config_file)?
    };
    let (old_config, new_config) = if let Ok(path) = absolute_config.strip_prefix(root) {
        let old_contents = git.optional_file(&old, path)?;
        let new_contents = git.optional_file(&new, path)?;
        if old_contents.is_some() || new_contents.is_some() {
            (
                parse_config(old_contents.as_deref(), config_file)?,
                parse_config(new_contents.as_deref(), config_file)?,
            )
        } else {
            let config = working_config(&absolute_config, config.is_some())?;
            (config.clone(), config)
        }
    } else {
        let config = working_config(&absolute_config, config.is_some())?;
        (config.clone(), config)
    };

    let old_config = old_config.resolve(preset)?;
    let new_config = new_config.resolve(preset)?;

    let sources = if report.is_some() {
        git.sources(&new)?
    } else {
        Sources::default()
    };
    let changes = git
        .renames(&old, &new)?
        .into_iter()
        .filter(|(from, to)| {
            if single {
                (filter(from) || filter(to)) && is_blade(Path::new(from)) && is_blade(Path::new(to))
            } else {
                old_tree.contains_key(from) && new_tree.contains_key(to)
            }
        })
        .collect::<Vec<_>>();
    let renamed_from: BTreeSet<_> = changes.iter().map(|(from, _)| from.as_str()).collect();
    let renamed_to: BTreeSet<_> = changes.iter().map(|(_, to)| to.as_str()).collect();
    let mut merger = Merger::new(&old, &new, out)?;
    let receipt_path = out.join(".oxblade-diff").join(format!("{old}..{new}.json"));
    merger.applied = merger
        .read_output(&receipt_path)?
        .map(|source| serde_json::from_str(&source))
        .transpose()?
        .unwrap_or_default();
    for (from, to) in &changes {
        let base = translate(&git, &old, from, prefix, single, &old_config, None)?;
        let incoming = translate(
            &git,
            &new,
            to,
            prefix,
            single,
            &new_config,
            report.as_deref_mut().map(|report| (report, &sources)),
        )?;
        let from = destination(out, prefix, single, from)?;
        let to = destination(out, prefix, single, to)?;
        merger.rename(&from, &to, &base, &incoming)?;
    }
    for file in old_tree
        .keys()
        .chain(new_tree.keys())
        .collect::<BTreeSet<_>>()
    {
        if renamed_from.contains(file.as_str()) || renamed_to.contains(file.as_str()) {
            continue;
        }
        if old_config == new_config && old_tree.get(file) == new_tree.get(file) {
            continue;
        }
        let base = old_tree
            .contains_key(file)
            .then(|| translate(&git, &old, file, prefix, single, &old_config, None))
            .transpose()?;
        let incoming = new_tree
            .contains_key(file)
            .then(|| {
                translate(
                    &git,
                    &new,
                    file,
                    prefix,
                    single,
                    &new_config,
                    report.as_deref_mut().map(|report| (report, &sources)),
                )
            })
            .transpose()?;
        if base != incoming {
            let path = destination(out, prefix, single, file)?;
            let local = merger.read_output(&path)?;
            merger.apply(
                &path,
                local.as_deref(),
                base.as_deref(),
                incoming.as_deref(),
            )?;
        }
    }
    if !merger.applied.is_empty() {
        merger.output.write(
            receipt_path.strip_prefix(out)?,
            &serde_json::to_vec_pretty(&merger.applied)?,
            true,
        )?;
    }
    Ok(merger.conflicts)
}

fn relative_path<'a>(prefix: &Path, single: bool, file: &'a str) -> Result<&'a Path> {
    let path = Path::new(file);
    if single {
        Ok(Path::new(path.file_name().ok_or("input has no filename")?))
    } else {
        Ok(path.strip_prefix(prefix)?)
    }
}

fn destination(out: &Path, prefix: &Path, single: bool, file: &str) -> Result<PathBuf> {
    Ok(out
        .join(relative_path(prefix, single, file)?)
        .with_extension("html"))
}

fn working_config(path: &Path, required: bool) -> Result<Config> {
    match fs::read_to_string(path) {
        Ok(source) => parse_config(Some(&source), path),
        Err(error) if !required && error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

fn parse_config(source: Option<&str>, path: &Path) -> Result<Config> {
    source.map_or_else(
        || Ok(Config::default()),
        |source| {
            toml::from_str(source).map_err(|error| format!("{}: {error}", path.display()).into())
        },
    )
}

fn translate(
    git: &Git<'_>,
    revision: &str,
    path: &str,
    prefix: &Path,
    single: bool,
    config: &Config,
    report: Option<(&mut Report, &Sources)>,
) -> Result<String> {
    let source = git.file(revision, Path::new(path))?;
    let relative = relative_path(prefix, single, path)?.to_string_lossy();
    let (output, file, calls) = migration::migrate(&source, &relative, config);
    if let Some((report, sources)) = report {
        report.add(file, calls, sources, config);
    }
    Ok(output)
}

struct Git<'a> {
    root: &'a Path,
}

impl Git<'_> {
    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command.current_dir(self.root);
        command
    }

    fn revision(&self, revision: &str) -> Result<String> {
        let result = checked(self.command().args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ]))?;
        Ok(String::from_utf8(result)?.trim_end().to_owned())
    }

    fn file(&self, revision: &str, path: &Path) -> Result<String> {
        Ok(String::from_utf8(checked(
            self.command().arg("show").arg(object(revision, path)),
        )?)?)
    }

    fn optional_file(&self, revision: &str, path: &Path) -> Result<Option<String>> {
        let paths = checked(
            self.command()
                .args([
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    "--name-only",
                    revision,
                    "--",
                ])
                .arg(path),
        )?;
        if paths.is_empty() {
            Ok(None)
        } else {
            self.file(revision, path).map(Some)
        }
    }

    fn views(
        &self,
        revision: &str,
        filter: &impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, String>> {
        let tree = checked(self.command().args(["ls-tree", "-r", "-z", revision]))?;
        let mut files = BTreeMap::new();
        for entry in tree.split(|byte| *byte == 0) {
            let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) else {
                continue;
            };
            if filter(path) {
                let info = std::str::from_utf8(&entry[..tab])?;
                if !info.starts_with("120000 ") {
                    files.insert(path.to_owned(), info.to_owned());
                }
            }
        }
        Ok(files)
    }

    fn sources(&self, revision: &str) -> Result<Sources> {
        let manifest = self.optional_file(revision, Path::new("composer.json"))?;
        let dirs = source_dirs(manifest.as_deref());
        let paths = self.views(revision, &|path| {
            let path = Path::new(path);
            path.extension().is_some_and(|ext| ext == "php")
                && dirs.iter().any(|dir| path.starts_with(dir))
                && !path.components().any(|part| {
                    matches!(
                        part.as_os_str().to_str(),
                        Some("vendor" | "node_modules" | "storage")
                    )
                })
        })?;
        let mut sources = Sources::default();
        for path in paths.keys() {
            if let Ok(source) = self.file(revision, Path::new(path)) {
                sources.index(path, &source);
            }
        }
        Ok(sources)
    }

    fn renames(&self, old: &str, new: &str) -> Result<Vec<(String, String)>> {
        let paths = checked(self.command().args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "-z",
            "--find-renames",
            "-l0",
            "--diff-filter=R",
            old,
            new,
            "--",
        ]))?;
        let paths = String::from_utf8(paths)?;
        let mut fields = paths.split_terminator('\0');
        let mut pairs = Vec::new();
        while let Some(_status) = fields.next() {
            let from = fields.next().ok_or("missing Git rename source")?;
            let to = fields.next().ok_or("missing Git rename destination")?;
            pairs.push((from.to_owned(), to.to_owned()));
        }
        Ok(pairs)
    }
}

fn object(revision: &str, path: &Path) -> std::ffi::OsString {
    let mut object = std::ffi::OsString::from(format!("{revision}:"));
    object.push(path);
    object
}

fn checked(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(git_error(&output).into())
    }
}

fn git_error(output: &Output) -> String {
    format!(
        "Git exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim_end()
    )
}

struct Merger<'a> {
    out: &'a Path,
    output: Destination,
    labels: Labels,
    conflicts: usize,
    applied: BTreeMap<PathBuf, Applied>,
}

#[derive(PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Applied {
    base: Option<String>,
    incoming: Option<String>,
    output: Option<String>,
    conflicted: bool,
}

impl Applied {
    fn new(
        base: Option<&str>,
        incoming: Option<&str>,
        output: Option<&str>,
        conflicted: bool,
    ) -> Self {
        let hash = |text: &str| blake3::hash(text.as_bytes()).to_hex().to_string();
        Self {
            base: base.map(hash),
            incoming: incoming.map(hash),
            output: output.map(hash),
            conflicted,
        }
    }
}

impl<'a> Merger<'a> {
    fn new(old: &str, new: &str, out: &'a Path) -> Result<Self> {
        Ok(Self {
            out,
            output: Destination::open(out)?,
            labels: Labels {
                start: format!("<<<<<<< oxblade ({old}..{new})"),
                base: format!("PHP before {old} (translated)"),
                incoming: format!("PHP after {new} (translated)"),
            },
            conflicts: 0,
            applied: BTreeMap::new(),
        })
    }

    fn read_output(&self, path: &Path) -> Result<Option<String>> {
        self.output
            .read(path.strip_prefix(self.out)?)?
            .map(String::from_utf8)
            .transpose()
            .map_err(Into::into)
    }

    fn rename(&mut self, from: &Path, to: &Path, base: &str, incoming: &str) -> Result<()> {
        if from == to {
            let local = self.read_output(to)?;
            return self.apply(to, local.as_deref(), Some(base), Some(incoming));
        }
        let prior = self.read_output(from)?;
        let current = self.read_output(to)?;
        if let (Some(prior), Some(current)) = (&prior, &current) {
            // Recover if the destination was written before the source was removed.
            let (expected, _) = self.merge(Some(prior), Some(base), Some(incoming));
            if expected.as_deref() != Some(current) {
                // Both paths contain work. Keep both and make the collision visible.
                return self.apply(to, Some(current), None, expected.as_deref());
            }
        }
        self.apply(
            to,
            current.as_deref().or(prior.as_deref()),
            Some(base),
            Some(incoming),
        )?;
        if prior.is_some() {
            self.output.remove(from.strip_prefix(self.out)?)?;
        }
        Ok(())
    }

    fn apply(
        &mut self,
        path: &Path,
        local: Option<&str>,
        base: Option<&str>,
        incoming: Option<&str>,
    ) -> Result<()> {
        let key = path.strip_prefix(self.out)?;
        let recorded_input = Applied::new(base, incoming, local, false);
        let result = self.applied.get(key).filter(|last| {
            last.base == recorded_input.base && last.incoming == recorded_input.incoming
        });
        let (merged, conflicted) = match result {
            Some(last) if last.output == recorded_input.output => {
                (local.map(str::to_owned), last.conflicted)
            }
            Some(last) if last.conflicted && !merge::has_conflicts(local) => {
                (local.map(str::to_owned), false)
            }
            _ => self.merge(local, base, incoming),
        };
        if conflicted {
            self.conflicts += 1;
            eprintln!("merge conflict: {}", path.display());
        }
        let applied = Applied::new(base, incoming, merged.as_deref(), conflicted);
        match merged {
            Some(merged) => self.output.write(key, merged.as_bytes(), true)?,
            None => self.output.remove(key)?,
        }
        self.applied.insert(key.to_owned(), applied);
        Ok(())
    }

    fn merge(
        &self,
        local: Option<&str>,
        base: Option<&str>,
        incoming: Option<&str>,
    ) -> (Option<String>, bool) {
        merge::merge(local, base, incoming, &self.labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn replay_cannot_remove_a_file_in_a_redirected_directory() -> Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let out = temp.path().join("out");
        let outside = temp.path().join("outside");
        fs::create_dir(&out)?;
        fs::create_dir(&outside)?;
        fs::write(outside.join("view.blade.html"), "before")?;
        symlink(&outside, out.join("redirected"))?;
        let mut merger = Merger::new("base", "next", &out)?;
        let result = merger.apply(
            &out.join("redirected/view.blade.html"),
            Some("before"),
            Some("before"),
            None,
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(outside.join("view.blade.html"))?,
            "before"
        );
        Ok(())
    }

    #[test]
    fn replay_keeps_unrelated_edits_and_is_idempotent() -> Result<()> {
        let merge = Merger::new("base", "next", Path::new("."))?;
        let base = "heading\nline one\nline two\nfooter\n";
        let local = "handmade heading\nline one\nline two\nfooter\n";
        let incoming = "heading\nline one\nline two\nnew footer\n";
        let expected = "handmade heading\nline one\nline two\nnew footer\n";
        assert_eq!(
            merge.merge(Some(local), Some(base), Some(incoming)),
            (Some(expected.into()), false)
        );
        assert_eq!(
            merge.merge(Some(expected), Some(base), Some(incoming)),
            (Some(expected.into()), false)
        );
        Ok(())
    }

    #[test]
    fn adjacent_changes_merge_and_the_receipt_prevents_replaying_them() -> Result<()> {
        let out = tempfile::tempdir()?;
        let path = out.path().join("view.blade.html");
        let before = "heading\nfooter\n";
        let local = "handmade heading\nfooter\n";
        let incoming = "heading\nnew footer\n";
        fs::write(&path, local)?;
        let mut merge = Merger::new("base", "next", out.path())?;
        merge.apply(&path, Some(local), Some(before), Some(incoming))?;
        let combined = "handmade heading\nnew footer\n";
        assert_eq!(fs::read_to_string(&path)?, combined);
        let receipt = serde_json::to_string(&merge.applied)?;
        let mut repeated = Merger::new("base", "next", out.path())?;
        repeated.applied = serde_json::from_str(&receipt)?;
        repeated.apply(&path, Some(combined), Some(before), Some(incoming))?;
        assert_eq!(fs::read_to_string(&path)?, combined);
        assert_eq!(repeated.conflicts, 0);
        assert_eq!(receipt, serde_json::to_string(&repeated.applied)?);
        assert_eq!(
            merge.merge(
                Some("preface\nheading\nfooter\n"),
                Some(before),
                Some("new heading\nfooter\n")
            ),
            (Some("preface\nnew heading\nfooter\n".into()), false)
        );
        Ok(())
    }

    #[test]
    fn exact_rename_creates_the_target_even_when_the_merged_bytes_match_the_prior_file()
    -> Result<()> {
        let out = tempfile::tempdir()?;
        let from = out.path().join("old.blade.html");
        let to = out.path().join("new.blade.html");
        fs::write(&from, "hand edit\n")?;
        let mut merge = Merger::new("base", "next", out.path())?;
        for _ in 0..2 {
            merge.rename(&from, &to, "same\n", "same\n")?;
            assert!(!from.exists());
            assert_eq!(fs::read_to_string(&to)?, "hand edit\n");
        }
        Ok(())
    }

    #[test]
    fn rename_collision_preserves_both_versions() -> Result<()> {
        let out = tempfile::tempdir()?;
        let from = out.path().join("old.blade.html");
        let to = out.path().join("new.blade.html");
        fs::write(&from, "migrated old file\n")?;
        fs::write(&to, "unrelated destination\n")?;
        let mut merge = Merger::new("base", "next", out.path())?;
        merge.rename(&from, &to, "base file\n", "base file\n")?;
        assert_eq!(merge.conflicts, 1);
        assert_eq!(fs::read_to_string(&from)?, "migrated old file\n");
        insta::assert_snapshot!("diff_rename_collision", fs::read_to_string(to)?);
        Ok(())
    }

    #[test]
    fn marks_separate_conflicts_with_both_php_sides() -> Result<()> {
        let merge = Merger::new("base", "next", Path::new("."))?;
        let base = "title\na\nb\nc\nd\ncaption\n";
        let local = "rust title\na\nb\nc\nd\nrust caption\n";
        let incoming = "php title\na\nb\nc\nd\nphp caption\n";
        let (output, conflict) = merge.merge(Some(local), Some(base), Some(incoming));
        let output = output.unwrap();
        assert!(conflict);
        insta::assert_snapshot!("diff_conflicts", output);
        assert_eq!(
            merge.merge(Some(&output), Some(base), Some(incoming)),
            (Some(output), true)
        );
        Ok(())
    }

    #[test]
    fn handles_additions_and_deletions_including_empty_files() -> Result<()> {
        let merge = Merger::new("base", "next", Path::new("."))?;
        assert_eq!(merge.merge(None, None, Some("")), (Some("".into()), false));
        assert_eq!(merge.merge(Some(""), Some(""), None), (None, false));
        assert_eq!(merge.merge(None, Some("old\n"), None), (None, false));
        let (output, conflict) = merge.merge(Some("edited\n"), Some("old\n"), None);
        assert!(conflict);
        insta::assert_snapshot!("diff_deleted_edited_view", output.unwrap());
        Ok(())
    }

    #[test]
    fn rename_moves_hand_edits_and_merges_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let from = dir.path().join("old.blade.html");
        let to = dir.path().join("new.blade.html");
        fs::write(&from, "edited header\n\nbody\n")?;
        let mut merge = Merger::new("base", "next", dir.path())?;
        for _ in 0..2 {
            merge.rename(&from, &to, "header\n\nbody\n", "header\n\nnew body\n")?;
            assert!(!from.exists());
            assert_eq!(fs::read_to_string(&to)?, "edited header\n\nnew body\n");
        }
        assert_eq!(merge.conflicts, 0);
        Ok(())
    }

    #[test]
    fn merges_a_mapping_only_change() -> Result<()> {
        let merge = Merger::new("base", "next", Path::new("."))?;
        let before = parse_config(
            Some("[helpers]\n'App\\Icons::name' = 'icon_name'"),
            Path::new("settings.toml"),
        )?;
        let after = parse_config(
            Some("[helpers]\n'App\\Icons::name' = 'icon_label'"),
            Path::new("settings.toml"),
        )?;
        let source = "<header>Header</header>\n\n{{ \\App\\Icons::name($icon) }}\n";
        let (base, _, _) = migration::migrate(source, "index.blade.php", &before);
        let (incoming, _, _) = migration::migrate(source, "index.blade.php", &after);
        let local = base.replace("Header", "Hand edit");
        let (merged, conflict) = merge.merge(Some(&local), Some(&base), Some(&incoming));
        assert!(!conflict);
        insta::assert_snapshot!("diff_mapping_change", merged.unwrap());
        Ok(())
    }
}
