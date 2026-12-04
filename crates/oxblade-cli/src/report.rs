//! Stable JSON and Markdown representations of migration results.

use std::{collections::BTreeMap, fmt::Write};

use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Report {
    pub(crate) files: Vec<FileReport>,
    pub(crate) by_kind: BTreeMap<String, usize>,
    pub(crate) converted: usize,
    pub(crate) pending: usize,
    pub(crate) methods: BTreeMap<String, String>,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct FileReport {
    pub(crate) file: String,
    pub(crate) converted: usize,
    pub(crate) pending: usize,
    pub(crate) by_kind: BTreeMap<String, usize>,
    pub(crate) todos: Vec<Todo>,
    pub(crate) warnings: Vec<Warning>,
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
    pub(crate) fn add(&mut self, file: FileReport, methods: BTreeMap<String, String>) {
        self.converted += file.converted;
        self.pending += file.pending;
        for (kind, count) in &file.by_kind {
            *self.by_kind.entry(kind.clone()).or_default() += count;
        }
        for (method, example) in methods {
            self.methods.entry(method).or_insert(example);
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
