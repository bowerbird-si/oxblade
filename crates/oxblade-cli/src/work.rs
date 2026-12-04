//! Resolve call-site evidence to application classes and PHP definitions.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

use mago_span::HasSpan;
use mago_syntax::cst::*;
use serde::{Deserialize, Serialize};

use crate::{
    analysis::{CallSite, Findings, Target},
    calls::is_builtin_method,
    php::{Config, Translator, name, parse},
};

#[derive(Deserialize, Serialize)]
pub(crate) struct WorkItem {
    pub(crate) class: Option<String>,
    pub(crate) php_method: String,
    pub(crate) rust_function: String,
    pub(crate) definition: Option<Definition>,
    pub(crate) sites: BTreeSet<Site>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Definition {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) php: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Site {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) php: String,
}

#[derive(Default)]
pub(crate) struct Sources {
    classes: BTreeMap<String, ClassSource>,
    leaves: BTreeMap<String, Option<String>>,
}

struct ClassSource {
    name: String,
    declaration: Definition,
    methods: BTreeMap<String, Definition>,
    inherited: Vec<String>,
}

impl Sources {
    pub(crate) fn project(source: &Path) -> io::Result<Self> {
        let absolute = fs::canonicalize(source)?;
        let Some(root) = absolute
            .ancestors()
            .find(|p| p.join("composer.json").is_file() || p.join("app").is_dir())
        else {
            return Ok(Self::default());
        };
        let manifest = fs::read_to_string(root.join("composer.json")).ok();
        let dirs = source_dirs(manifest.as_deref());
        let mut sources = Self::default();
        for dir in dirs {
            let mut queue = vec![root.join(dir)];
            while let Some(dir) = queue.pop() {
                let entries = match fs::read_dir(dir) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                for entry in entries {
                    let entry = entry?;
                    let ty = entry.file_type()?;
                    if ty.is_dir() {
                        if !matches!(
                            entry.file_name().to_str(),
                            Some("vendor" | "node_modules" | ".git" | "storage")
                        ) {
                            queue.push(entry.path());
                        }
                    } else if ty.is_file()
                        && entry.path().extension().is_some_and(|ext| ext == "php")
                    {
                        let path = entry.path();
                        if let Ok(source) = fs::read_to_string(&path) {
                            sources.index(
                                &path.strip_prefix(root).unwrap_or(&path).to_string_lossy(),
                                &source,
                            );
                        }
                    }
                }
            }
        }
        Ok(sources)
    }

    pub(crate) fn index(&mut self, file: &str, source: &str) {
        let _ = parse(source, |statements| {
            self.index_statements(file, source, "", statements);
            Ok(())
        });
    }

    fn index_statements(
        &mut self,
        file: &str,
        source: &str,
        namespace: &str,
        statements: &[Statement<'_>],
    ) {
        let mut imports = Findings::default();
        imports.scan_imports(source, statements);
        for statement in statements {
            let (class, members, opening, extends) = match statement {
                Statement::Namespace(node) => {
                    let namespace = node.name.as_ref().map_or("", |n| raw(source, n));
                    let statements = match &node.body {
                        NamespaceBody::Implicit(n) => &n.statements,
                        NamespaceBody::BraceDelimited(n) => &n.statements,
                    };
                    self.index_statements(file, source, namespace, statements.as_slice());
                    continue;
                }
                Statement::Class(node) => (
                    &node.name,
                    &node.members,
                    node.left_brace,
                    node.extends.as_ref(),
                ),
                Statement::Enum(node) => (&node.name, &node.members, node.left_brace, None),
                Statement::Trait(node) => (&node.name, &node.members, node.left_brace, None),
                Statement::Interface(node) => (
                    &node.name,
                    &node.members,
                    node.left_brace,
                    node.extends.as_ref(),
                ),
                _ => continue,
            };
            let leaf = raw(source, class);
            let name = if namespace.is_empty() {
                leaf.into()
            } else {
                format!("{namespace}\\{leaf}")
            };
            let key = name.to_ascii_lowercase();
            if self.classes.contains_key(&key) {
                continue;
            }
            self.leaves
                .entry(leaf.to_ascii_lowercase())
                .and_modify(|leaf| *leaf = None)
                .or_insert_with(|| Some(key.clone()));
            let methods = members
                .iter()
                .filter_map(|member| {
                    let ClassLikeMember::Method(method) = member else {
                        return None;
                    };
                    Some((
                        raw(source, &method.name).to_ascii_lowercase(),
                        definition(
                            file,
                            source,
                            method.span().start.offset as usize,
                            method.span().end.offset as usize,
                        ),
                    ))
                })
                .collect();
            let inherited = members
                .iter()
                .filter_map(|member| {
                    if let ClassLikeMember::TraitUse(usage) = member
                        && matches!(usage.specification, TraitUseSpecification::Abstract(_))
                    {
                        Some(usage.trait_names.iter())
                    } else {
                        None
                    }
                })
                .flatten()
                .chain(extends.into_iter().flat_map(|node| node.types.iter()))
                .map(|name| {
                    imports
                        .resolve_class(raw(source, name), namespace)
                        .to_ascii_lowercase()
                })
                .collect();
            let start = statement.span().start.offset as usize;
            let declaration = definition(file, source, start, opening.start.offset as usize);
            self.classes.insert(
                key,
                ClassSource {
                    name,
                    declaration,
                    methods,
                    inherited,
                },
            );
        }
    }

    fn class(&self, class: &str) -> Option<&ClassSource> {
        let class = class.trim_start_matches('\\').to_ascii_lowercase();
        self.classes.get(&class).or_else(|| {
            self.leaves
                .get(&class)
                .and_then(Option::as_ref)
                .and_then(|key| self.classes.get(key))
        })
    }

    fn method<'a>(
        &'a self,
        class: &'a ClassSource,
        method: &str,
        seen: &mut BTreeSet<&'a str>,
    ) -> Option<(&'a ClassSource, &'a Definition)> {
        if !seen.insert(&class.name) {
            return None;
        }
        class
            .methods
            .get(method)
            .map(|body| (class, body))
            .or_else(|| {
                class
                    .inherited
                    .iter()
                    .filter_map(|name| self.classes.get(name))
                    .find_map(|parent| self.method(parent, method, seen))
            })
    }

    pub(crate) fn add_call(
        &self,
        items: &mut BTreeMap<String, WorkItem>,
        call: CallSite,
        file: &str,
        config: &Config,
    ) {
        let php_method = call.method.to_ascii_lowercase();
        let (subject, origin) = match &call.target {
            Target::Class(class) => {
                let source = self.class(class);
                if source.is_none() && builtin_class(class) {
                    return;
                }
                if class.starts_with('$') || class.contains(['(', ')']) {
                    return;
                }
                (Some(class.as_str()), source)
            }
            Target::Receiver(receiver) => {
                let mapped = config.models.get(receiver).map(String::as_str);
                let leaf = receiver.rsplit('.').next().unwrap_or(receiver);
                let inferred = leaf.replace('_', "");
                let origin = mapped
                    .or(Some(&inferred))
                    .and_then(|class| self.class(class));
                let declared = origin.is_some_and(|class| {
                    self.method(class, &php_method, &mut BTreeSet::new())
                        .is_some()
                });
                if !declared
                    && mapped.is_none()
                    && (is_builtin_method(&name(&call.method))
                        || matches!(receiver.as_str(), "attributes" | "loop" | "errors" | "slot"))
                {
                    return;
                }
                (mapped, origin)
            }
        };
        let located = origin.and_then(|origin| {
            if php_method.is_empty() {
                Some((origin, &origin.declaration))
            } else {
                self.method(origin, &php_method, &mut BTreeSet::new())
            }
        });
        let class = located
            .map(|(class, _)| class)
            .or(origin)
            .map(|class| class.name.clone())
            .or_else(|| subject.map(str::to_owned));
        let definition = located.map(|(_, definition)| definition.clone());
        let owner = class.as_deref().unwrap_or_else(|| match &call.target {
            Target::Class(class) | Target::Receiver(class) => class,
        });
        let key = if call.method.is_empty() {
            owner.to_ascii_lowercase()
        } else {
            format!("{}::{}", owner.to_ascii_lowercase(), php_method)
        };
        let rust_function = match call.method.as_str() {
            "" | "__construct" => {
                format!("new_{}", name(owner.rsplit('\\').next().unwrap_or(owner)))
            }
            method => {
                let rust = name(method);
                if let Target::Class(called) = &call.target {
                    Translator::mapped(&config.helpers, &format!("{called}::{method}"))
                        .map(str::to_owned)
                        .or_else(|| {
                            Translator::mapped(&config.classes, called)
                                .map(|path| format!("{path}::{rust}"))
                        })
                        .unwrap_or(rust)
                } else {
                    rust
                }
            }
        };
        let item = items.entry(key).or_insert_with(|| WorkItem {
            class,
            rust_function,
            php_method: call.method,
            definition,
            sites: BTreeSet::new(),
        });
        item.sites.insert(Site {
            file: file.into(),
            line: call.line,
            php: call.php,
        });
    }
}

pub(crate) fn source_dirs(manifest: Option<&str>) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::from([PathBuf::from("app")]);
    if let Some(manifest) = manifest.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        && let Some(prefixes) = manifest
            .pointer("/autoload/psr-4")
            .and_then(serde_json::Value::as_object)
    {
        for directory in prefixes
            .values()
            .flat_map(|value| {
                value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(value))
            })
            .filter_map(serde_json::Value::as_str)
        {
            let directory = Path::new(directory);
            if directory.components().all(|c| {
                matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            }) {
                dirs.insert(directory.to_owned());
            }
        }
    }
    dirs
}

fn raw<'a>(source: &'a str, node: &impl HasSpan) -> &'a str {
    let span = node.span();
    source
        .get(span.start.offset as usize..span.end.offset as usize)
        .unwrap_or_default()
}

fn definition(file: &str, source: &str, start: usize, end: usize) -> Definition {
    Definition {
        file: file.into(),
        line: source.as_bytes()[..start]
            .iter()
            .filter(|b| **b == b'\n')
            .count()
            + 1,
        php: source[start..end].trim_end().into(),
    }
}

fn builtin_class(class: &str) -> bool {
    class.starts_with("Illuminate\\")
        || class.starts_with("Carbon\\")
        || class == "Laravel\\Pennant\\Feature"
        || matches!(
            class,
            "Str"
                | "Number"
                | "Arr"
                | "Js"
                | "Carbon"
                | "CarbonImmutable"
                | "Auth"
                | "Gate"
                | "Request"
                | "Feature"
                | "DB"
                | "Cache"
                | "Http"
                | "Storage"
                | "File"
                | "Redis"
                | "Mail"
                | "Log"
                | "Artisan"
                | "Queue"
                | "Schema"
        )
}
