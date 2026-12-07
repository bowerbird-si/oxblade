//! Stable JSON and Markdown representations of migration results.

use std::{collections::BTreeMap, fmt::Write};

use serde::{Deserialize, Serialize};

use crate::{
    analysis::CallSite,
    php::Config,
    work::{Sources, WorkItem},
};

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Report {
    pub(crate) files: Vec<FileReport>,
    pub(crate) by_kind: BTreeMap<String, usize>,
    pub(crate) converted: usize,
    pub(crate) pending: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) methods: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) work_list: BTreeMap<String, WorkItem>,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct FileReport {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) object_fallback: bool,
    pub(crate) file: String,
    pub(crate) converted: usize,
    pub(crate) pending: usize,
    pub(crate) by_kind: BTreeMap<String, usize>,
    pub(crate) todos: Vec<Todo>,
    pub(crate) warnings: Vec<Warning>,
    #[serde(default)]
    pub(crate) skeleton: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Todo {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) original: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Warning {
    pub(crate) line: usize,
    pub(crate) message: String,
}

impl Report {
    pub(crate) fn add(
        &mut self,
        file: FileReport,
        calls: Vec<CallSite>,
        sources: &Sources,
        config: &Config,
    ) {
        self.converted += file.converted;
        self.pending += file.pending;
        for (kind, count) in &file.by_kind {
            *self.by_kind.entry(kind.clone()).or_default() += count;
        }
        for call in calls {
            sources.add_call(&mut self.work_list, call, &file.file, config);
        }
        self.files.push(file);
    }

    pub(crate) fn markdown(&self) -> String {
        let mut out = format!(
            "# oxblade migration\n\n{} files, {} converted, {} pending.\n\n",
            self.files.len(),
            self.converted,
            self.pending
        );
        if !self.by_kind.is_empty() {
            out.push_str("| Kind | Pending |\n| --- | ---: |\n");
            for (kind, count) in &self.by_kind {
                let _ = writeln!(out, "| {} | {count} |", table_cell(kind));
            }
            out.push('\n');
        }
        out.push_str("| File | Converted | Pending | Warnings |\n| --- | ---: | ---: | ---: |\n");
        for file in &self.files {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                table_cell(&file.file),
                file.converted,
                file.pending,
                file.warnings.len()
            );
        }
        for file in &self.files {
            if file.todos.is_empty() && file.warnings.is_empty() {
                continue;
            }
            let _ = writeln!(out, "\n## {}\n", table_cell(&file.file));
            for todo in &file.todos {
                let _ = writeln!(
                    out,
                    "Line {} · **{}** · {}\n",
                    todo.line,
                    table_cell(&todo.kind),
                    todo.message
                );
                for line in todo.original.lines() {
                    let _ = writeln!(out, "    {line}");
                }
                out.push('\n');
            }
            for warning in &file.warnings {
                let _ = writeln!(out, "- Line {} · {}", warning.line, warning.message);
            }
        }
        if !self.methods.is_empty() {
            out.push_str("\n## App methods to review\n\n");
            for (method, example) in &self.methods {
                let _ = writeln!(out, "### {}\n", table_cell(method));
                for line in example.lines() {
                    let _ = writeln!(out, "    {line}");
                }
                out.push('\n');
            }
        }
        if !self.work_list.is_empty() {
            out.push_str("\n## App methods and classes to port\n\n");
            for (key, item) in &self.work_list {
                let _ = writeln!(
                    out,
                    "### {}\n\nRust function: `{}`\n",
                    table_cell(key),
                    table_cell(&item.rust_function)
                );
                if let Some(definition) = &item.definition {
                    let _ = writeln!(
                        out,
                        "Definition in {}, line {}\n",
                        table_cell(&definition.file),
                        definition.line
                    );
                    for line in definition.php.lines() {
                        let _ = writeln!(out, "    {line}");
                    }
                    out.push('\n');
                }
                for site in &item.sites {
                    let _ = writeln!(out, "{} · line {}\n", table_cell(&site.file), site.line);
                    for line in site.php.lines() {
                        let _ = writeln!(out, "    {line}");
                    }
                    out.push('\n');
                }
            }
        }
        out
    }
}

fn table_cell(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace('\n', " ")
}
