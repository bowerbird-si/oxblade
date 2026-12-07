//! The migration command's translator never panics on arbitrary PHP Blade, and what it prints lexes and
//! parses without panicking.
//!
//! The CLI is a binary crate, so its modules are included by path; the same module names keep their
//! `crate::` references working. `diff` and `merge` (git replay, file writes) are not part of the
//! source-to-source translation and stay out.

#![no_main]
#![allow(dead_code, unused_imports)]

#[path = "../../crates/oxblade-cli/src/analysis.rs"]
mod analysis;
#[path = "../../crates/oxblade-cli/src/calls.rs"]
mod calls;
#[path = "../../crates/oxblade-cli/src/flow.rs"]
mod flow;
#[path = "../../crates/oxblade-cli/src/lang_parser.rs"]
mod lang_parser;
#[path = "../../crates/oxblade-cli/src/object_sources.rs"]
mod object_sources;
#[path = "../../crates/oxblade-cli/src/migration.rs"]
mod migration;
#[path = "../../crates/oxblade-cli/src/php.rs"]
mod php;
#[path = "../../crates/oxblade-cli/src/proxies.rs"]
mod proxies;
#[path = "../../crates/oxblade-cli/src/reader.rs"]
mod reader;
#[path = "../../crates/oxblade-cli/src/renames.rs"]
mod renames;
#[path = "../../crates/oxblade-cli/src/report.rs"]
mod report;
#[path = "../../crates/oxblade-cli/src/statements.rs"]
mod statements;
#[path = "../../crates/oxblade-cli/src/work.rs"]
mod work;

use libfuzzer_sys::fuzz_target;
use oxblade::{
    lexer::{self, DirectiveTable, Mode},
    parser,
    span::FileId,
};

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(dictionary) = lang_parser::parse(source) {
        assert!(dictionary.is_object() || dictionary.is_array());
    }
    let (output, report, _calls) =
        migration::migrate(source, "views/fuzz.blade.php", &php::Config::default());
    let table = DirectiveTable::new();
    let _ = lexer::lex(FileId(0), &output, &table, Mode::Template);
    let _ = parser::parse(FileId(0), &output, &table);
    let _ = (report.skeleton.len(), report.pending);
});
