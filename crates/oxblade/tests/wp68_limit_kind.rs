//! Public classification of resource limits without changing the diagnostic.
#![allow(clippy::unwrap_used)]

use std::{
    mem::MaybeUninit,
    panic::{RefUnwindSafe, UnwindSafe},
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

#[test]
fn budget_kinds() {
    for (kind, expected) in [
        (LimitKind::Output, true),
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
