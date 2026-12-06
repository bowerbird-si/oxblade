//! Public classification of resource limits without changing the diagnostic.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    mem::MaybeUninit,
    panic::{RefUnwindSafe, UnwindSafe},
    path::Path,
};

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget},
    error::{Error, ErrorKind, LimitKind},
    loader::MemoryLoader,
    span::{FileId, Span},
    value::{Value, ValueMap},
};

fn render(template: &str, limits: Limits, data: ValueMap<'_>) -> Error {
    Environment::builder(MemoryLoader::new())
        .options(Options {
            limits,
            ..Options::default()
        })
        .build()
        .render_str(template, data)
        .unwrap_err()
}

fn assert_limit(error: Error, kind: LimitKind, message: &str, span: Option<Span>) {
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(kind));
    assert_eq!(error.message, message);
    assert_eq!(error.span, span);
}

#[test]
fn output_limit_kind() {
    let budget = RenderBudget::new(Limits {
        output: 1,
        ..Limits::default()
    });
    assert_limit(
        budget.charge_output(2).unwrap_err(),
        LimitKind::Output,
        "render output limit exceeded",
        None,
    );
}

#[test]
fn iterations_limit_kind() {
    let error = render(
        "@foreach(n in [1]){{ n }}@endforeach",
        Limits {
            iterations: 0,
            ..Limits::default()
        },
        ValueMap::new(),
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(LimitKind::Iterations));
    assert_eq!(
        error.message,
        "loop iteration limit exceeded at <inline>:1:1"
    );
}

#[test]
fn expansion_limit_kind() {
    let budget = RenderBudget::new(Limits {
        expansion: 1,
        ..Limits::default()
    });
    assert_limit(
        budget.charge_expansion(2).unwrap_err(),
        LimitKind::Expansion,
        "collection expansion limit exceeded",
        None,
    );
}

#[test]
fn work_limit_kind() {
    let budget = RenderBudget::new(Limits::default()).with_work_limit(1);
    assert_limit(
        budget.charge_work(2).unwrap_err(),
        LimitKind::Work,
        "render work limit exceeded",
        None,
    );
}

#[test]
fn depth_limit_kind() {
    let env = Environment::builder(MemoryLoader::new().view("page", "@include('page')"))
        .options(Options {
            limits: Limits {
                depth: 1,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    assert_limit(
        env.render("page", ValueMap::new()).unwrap_err(),
        LimitKind::Depth,
        "view render depth limit exceeded at page:1:1",
        Some(Span::new(FileId(0), 0, 16)),
    );
}

#[test]
fn directive_expansion_limit_kind() {
    let env = Environment::builder(MemoryLoader::new())
        .directive("again", "@again")
        .unwrap()
        .build();
    let error = env.render_str("@again", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(LimitKind::DirectiveExpansion));
    assert!(
        error
            .message
            .starts_with("template directive expansion depth exceeded at <inline>:"),
        "{error:?}"
    );
}

#[derive(serde::Serialize, oxblade::Shape)]
struct DeepViewData {
    value: serde_json::Value,
}

fn deep_view_data() -> DeepViewData {
    DeepViewData {
        value: (0..129).fold(serde_json::Value::Null, |value, _| {
            serde_json::Value::Array(vec![value])
        }),
    }
}

#[test]
fn nested_composer_preserves_the_prefixed_and_located_limit() {
    let source = "@include('child')";
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", source)
            .view("child", "unused"),
    )
    .composer(["child"], |_| deep_view_data())
    .build();

    assert_limit(
        env.render("page", ValueMap::new()).unwrap_err(),
        LimitKind::NestingDepth,
        "invalid view data: view JSON data depth limit exceeded at page:1:1",
        Some(Span::new(FileId(0), 0, source.len() as u32)),
    );
}

#[test]
fn component_forwarding_preserves_the_nested_creator_limit() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", "<x-card />")
            .view("components.card", "@include('child')")
            .view("child", "unused"),
    )
    .creator(["child"], |_| deep_view_data())
    .build();

    let error = env.render("page", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(LimitKind::NestingDepth));
    assert!(
        error
            .message
            .starts_with("invalid view data: view JSON data depth limit exceeded at "),
        "{error:?}"
    );
    assert!(error.span.is_some());
    assert!(
        error
            .chain
            .iter()
            .any(|frame| frame.name == "components.card")
    );
}

#[test]
fn compile_views_preserves_a_located_directive_limit() {
    let env = Environment::builder(MemoryLoader::new().view("page at author:source", "@again"))
        .directive("again", "@again")
        .unwrap()
        .build();
    let errors = env.compile_views(["page at author:source"]);
    assert_eq!(errors.len(), 1);
    let error = &errors[0];
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(LimitKind::DirectiveExpansion));
    assert!(
        error
            .message
            .starts_with("template directive expansion depth exceeded at page at author:source:"),
        "{error:?}"
    );
    assert!(error.span.is_some());
}

#[test]
fn combined_decorations_and_separator_in_names_are_normalized() {
    for message in [
        "invalid view data: invalid view data: view JSON data depth limit exceeded at page at root:entry:1:2",
        "view 'page at stage:aux': could not serialize override 'field at stage:alt': view JSON data depth limit exceeded at page at root:entry:1:2",
        "invalid view data: view 'page': could not serialize model: view JSON data depth limit exceeded at page:1:2",
        "invalid view data: view JSON data depth limit exceeded at :1:2",
        "invalid view data: view JSON data depth limit exceeded at child:1:2 at page:3:4",
    ] {
        assert_eq!(
            Error::new(ErrorKind::Limit, message, None).limit_kind(),
            Some(LimitKind::NestingDepth),
            "{message}"
        );
    }
    assert_eq!(
        Error::new(
            ErrorKind::Limit,
            "view 'page': application policy: view JSON data depth limit exceeded",
            None
        )
        .limit_kind(),
        None
    );
}

#[test]
fn nesting_depth_limit_kind() {
    let env = Environment::builder(MemoryLoader::new()).build();
    let value = (0..129).fold(Value::Null, |value, _| Value::List(vec![value]));
    assert_limit(
        env.render_when(false, "unused", ValueMap::from([("data".into(), value)]))
            .unwrap_err(),
        LimitKind::NestingDepth,
        "owned render data depth limit exceeded",
        None,
    );
}

fn dump_error(limits: Limits) -> Error {
    Environment::builder(MemoryLoader::new())
        .debug_directives(true)
        .options(Options {
            limits,
            ..Options::default()
        })
        .build()
        .render_str("@dump(123)", ValueMap::new())
        .unwrap_err()
}

#[test]
fn dump_value_allowance_limit_kind() {
    assert_limit(
        dump_error(Limits {
            expansion: 0,
            ..Limits::default()
        }),
        LimitKind::Dump,
        "debug dump limit exceeded at <inline>:1:1",
        Some(Span::new(FileId(0), 0, 10)),
    );
}

#[test]
fn dump_byte_allowance_limit_kind() {
    assert_limit(
        dump_error(Limits {
            output: 2,
            ..Limits::default()
        }),
        LimitKind::Dump,
        "debug dump limit exceeded at <inline>:1:1",
        Some(Span::new(FileId(0), 0, 10)),
    );
}

#[test]
fn pcre_limits_keep_their_forwarded_diagnostics() {
    let source = "@let(a = php::preg_match(pattern, subject))";
    let pcre_error = |pattern: &str, subject: &str, limits| {
        render(
            source,
            limits,
            ValueMap::from([
                ("pattern".into(), Value::string(pattern)),
                ("subject".into(), Value::string(subject)),
            ]),
        )
    };
    let subject = "a".repeat(32);
    let error = pcre_error(
        "/a/",
        &subject,
        Limits {
            output: 16,
            ..Limits::default()
        },
    );
    assert_eq!(error.limit_kind(), Some(LimitKind::Work), "{error:?}");
    assert!(
        error
            .message
            .starts_with("PCRE subject bytes limit exceeded at ")
    );

    let error = pcre_error(
        "/(*NO_JIT)(*NO_START_OPT)(*LIMIT_MATCH=1)(a+)+$/",
        "aaaaaaaaaaaa!",
        Limits::default(),
    );
    assert_eq!(error.limit_kind(), Some(LimitKind::Work), "{error:?}");
    assert!(
        error
            .message
            .starts_with("PCRE2: error matching: match limit exceeded at ")
    );
}

#[test]
fn unrelated_pcre_messages_are_not_limit_diagnostics() {
    for message in [
        "PCRE2: application policy",
        "PCRE2: error matching: match limit exceeded by application policy",
        "PCRE2: error matching: match limit exceeded at application policy",
    ] {
        assert_eq!(
            Error::new(ErrorKind::Limit, message, None).limit_kind(),
            None
        );
    }
}

fn bypasses_limit_table(source: &str) -> bool {
    let separator = |ch: char| !ch.is_alphanumeric() && ch != '_';
    let tokens: Vec<_> = source
        .split_inclusive(separator)
        .flat_map(|chunk| {
            let (word, punctuation) = chunk.split_at(chunk.trim_end_matches(separator).len());
            [word, punctuation.trim()]
        })
        .filter(|token| !token.is_empty())
        .collect();
    // Reserve the variant token itself, rather than trying to resolve the name
    // of its enum. An alias, a re-export, and a glob all have to obtain `Limit`
    // somewhere. Only direct discriminator checks may refer to it in production.
    tokens
        .iter()
        .enumerate()
        .filter(|&(_, token)| *token == "Limit")
        .any(|(index, _)| {
            let Some(prefix) = tokens[..index].strip_suffix(&["ErrorKind", ":", ":"]) else {
                return true;
            };
            let context = prefix
                .strip_suffix(&["crate", ":", ":", "error", ":", ":"])
                .or_else(|| prefix.strip_suffix(&["oxblade", ":", ":", "error", ":", ":"]))
                .unwrap_or(prefix);
            !matches!(
                context,
                [.., "=" | "!", "="] | [.., "assert_eq", "!", "(", _, ".", "kind", ","]
            )
        })
}

fn check_production_source(root: &Path, path: &Path, source: &str) -> bool {
    if path == root.join("crates/oxblade/src/error.rs") {
        // Exempt the existing public variant declaration, not uses in this file.
        let (before, tail) = source.split_once("pub enum ErrorKind {").unwrap();
        let (variants, after) = tail.split_once("\n}").unwrap();
        return [before, &variants.replacen("\n    Limit,\n", "\n", 1), after]
            .into_iter()
            .any(bypasses_limit_table);
    }
    if path == root.join("crates/oxblade/src/formatting/string_prefix.rs") {
        // This is the formatter's bounded buffer type, not an engine error.
        return bypasses_limit_table(&source.replacen("laravel::Limit::new(", "buffer(", 1));
    }
    bypasses_limit_table(source)
}

#[test]
fn production_limits_are_constructed_only_by_the_table() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join("crates/oxblade").is_dir() {
        // The published crate does not include its sibling workspace packages.
        return;
    }
    let table = root.join("crates/oxblade/src/error/limits.rs");
    let mut pending = [
        "crates",
        "conformance/runner",
        "benches",
        "examples",
        "fuzz/fuzz_targets",
    ]
    .map(|name| root.join(name))
    .to_vec();
    let mut violations = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                if !["target", "tests", "vendor"]
                    .iter()
                    .any(|name| entry.file_name() == *name)
                {
                    pending.push(path);
                }
            } else if kind.is_file()
                && path != table
                && path.extension().is_some_and(|ext| ext == "rs")
                && check_production_source(&root, &path, &fs::read_to_string(&path).unwrap())
            {
                violations.push(path);
            }
        }
    }
    assert!(
        violations.is_empty(),
        "use LimitDiagnostic::error instead: {violations:?}"
    );
}

#[test]
fn limit_source_guard_detects_raw_constructors_and_imports() {
    for source in [
        "Error::new(crate::error::ErrorKind :: Limit, message, span)",
        "Error { kind: ErrorKind::Limit, message, span, help, chain }",
        "let kind = ErrorKind::Limit;",
        "use crate::error::ErrorKind::Limit as Exhausted;",
        "use crate::error::ErrorKind::{Limit};",
        "use crate::error::ErrorKind::*; let kind = Limit;",
        "use crate::error::ErrorKind as Kind; Error::new(Kind::Limit, text, span)",
        "use crate::error::{ErrorKind as Kind}; use Kind as Alias; error.kind = Alias::Limit;",
        "type PublicKind = crate::error::ErrorKind; let kind = PublicKind::Limit;",
        "impl ErrorKind { fn diagnostic() -> Self { Self::Limit } }",
        "use crate::error::ErrorKind as Kind; use Kind::*; Error::new(Limit, text, span)",
        "use crate::error::ErrorKind as Kind; use Kind::Limit as Exhausted;",
        "pub use crate::error::ErrorKind as Kind; use Kind::{Limit as Exhausted};",
    ] {
        assert!(bypasses_limit_table(source), "{source}");
    }
    assert!(!bypasses_limit_table(
        "if error.kind == crate :: error :: ErrorKind :: Limit {}"
    ));
    assert!(!bypasses_limit_table("LimitDiagnostic::Output.error(None)"));
}

#[test]
fn budget_kinds() {
    for (kind, expected) in [
        (LimitKind::Output, true),
        (LimitKind::Dump, true),
        (LimitKind::Iterations, true),
        (LimitKind::Expansion, true),
        (LimitKind::Work, true),
        (LimitKind::Depth, true),
        (LimitKind::SourceSize, false),
        (LimitKind::DirectiveExpansion, false),
        (LimitKind::NestingDepth, false),
    ] {
        assert_eq!(kind.is_budget(), expected, "{kind:?}");
    }
}

#[test]
fn non_limit_and_unknown_diagnostics() {
    for kind in [
        ErrorKind::Lex,
        ErrorKind::Parse,
        ErrorKind::Syntax,
        ErrorKind::Load,
        ErrorKind::Compile,
        ErrorKind::Check,
        ErrorKind::Render,
        ErrorKind::DebugAbort,
    ] {
        assert_eq!(
            Error::new(kind, "render output limit exceeded", None).limit_kind(),
            None,
        );
    }
    assert_eq!(
        Error::new(ErrorKind::Limit, "application-specific limit", None).limit_kind(),
        None,
    );
}

// Inline interior mutability would prevent this constant promotion.
const ERROR_SLOT: &MaybeUninit<Error> = &MaybeUninit::uninit();

#[test]
fn error_keeps_struct_literals_and_auto_traits() {
    fn assert_traits<T: Send + Sync + Unpin + RefUnwindSafe + UnwindSafe>() {}
    assert_traits::<Error>();
    let error = Error {
        kind: ErrorKind::Limit,
        message: "render output limit exceeded".into(),
        span: None,
        help: None,
        chain: Vec::new(),
    };
    assert_eq!(error.limit_kind(), Some(LimitKind::Output));
    assert!(!ERROR_SLOT.as_ptr().is_null());
}
