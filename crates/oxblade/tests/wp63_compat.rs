#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext},
    error::ErrorKind,
    loader::MemoryLoader,
    value::ValueMap,
};
use serde::Serialize;
use serde_json::json;

#[test]
fn implicit_callback_can_install_legacy_child_limits() {
    let child = Environment::builder(MemoryLoader::new().view("child", "12345")).build();
    let env = Environment::builder(MemoryLoader::new().view("parent", "@child()"))
        .directive_fn("child", move |_, _, cx| {
            assert!(cx.request().budget.is_none());
            let request = RequestContext {
                budget: Some(RenderBudget::new(Limits {
                    output: 3,
                    ..Limits::default()
                })),
                ..cx.request().clone()
            };
            child
                .render_layers("child", [ValueMap::new()], &request, None)
                .map(|_| ())
        })
        .unwrap()
        .build();
    let error = env.render("parent", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(error.message.starts_with("render output limit exceeded"));
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("show")]
struct Calendar {
    #[shape(display = "month")]
    month: String,
}

#[test]
fn join_uses_the_registered_object_display() {
    let env = Environment::builder(MemoryLoader::new().view("show", "{{ [month].join(', ') }}"))
        .stringable("month", |_| "December".into())
        .build();
    assert_eq!(
        env.render_model(&Calendar { month: "12".into() }).unwrap(),
        "December"
    );
}

#[test]
fn equal_length_swap_terms_keep_large_valid_text() {
    let env =
        Environment::builder(MemoryLoader::new().view("page", "{{ subject.swap(terms) }}")).build();
    let text = "x".repeat(552_000);
    let terms = (0..128)
        .map(|index| (format!("{index:04}"), json!("changed")))
        .collect::<serde_json::Map<_, _>>();
    assert_eq!(
        env.render_json("page", &json!({ "subject": text, "terms": terms }))
            .unwrap(),
        text
    );
}

#[test]
fn byte_regex_stages_can_rejoin_utf8() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "@for(i in 0..10){{ subject.replace_matches(patterns, '') }}@endfor",
    ))
    .build();
    let data = json!({ "subject": "é!", "patterns": [r"/\xC3/", r"/\xA9/"] });
    assert_eq!(env.render_json("page", &data).unwrap(), "!".repeat(10));
}

#[test]
fn byte_regex_stages_preserve_numbered_captures() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        "{{ subject.replace_matches(patterns, replacements) }}",
    ))
    .build();
    let data = json!({
        "subject": "éé!",
        "patterns": [r"/\xC3/", r"/(\xA9)(!?)/", r"/\xA9/"],
        "replacements": ["", r"[${2}\1]", ""]
    });
    assert_eq!(env.render_json("page", &data).unwrap(), "[][!]");
}

#[test]
fn string_precision_retains_legacy_output_ceiling() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "{{ php::sprintf('%.100s','Tea') }}"),
    )
    .options(Options {
        limits: Limits {
            output: 32,
            ..Limits::default()
        },
        ..Options::default()
    })
    .build();
    let error = env.render("page", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error
            .message
            .starts_with("render output limit exceeded while evaluating text")
    );
}

#[test]
fn string_precision_is_not_output_and_allocations_are_not_writes() {
    let env = Environment::builder(
        MemoryLoader::new()
            .view(
                "page",
                "@for(i in 0..1024){{ php::sprintf('%.65536s', 'Tea') }}@endfor",
            )
            .view(
                "repeat",
                "1234567890@code let s = str::repeat('x', 30); @endcode",
            ),
    )
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "Tea".repeat(1024)
    );

    let request = RequestContext {
        budget: Some(RenderBudget::new(Limits {
            output: 32,
            ..Limits::default()
        })),
        ..RequestContext::default()
    };
    assert_eq!(
        env.render_layers("repeat", [ValueMap::new()], &request, None)
            .unwrap(),
        "1234567890"
    );
}

#[test]
fn staged_string_helpers_preserve_output_and_empty_behavior() {
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "{{ str::replace('tEa', 'coffee', 'Tea tea TEA', false) }}|",
            "{{ 'abbb ♥♥'.deduplicate_with(['ab', '♥']) }}|",
            "{{ 'abc'.deduplicate_with(['', 'a']) }}|",
            "{{ 'abc'.deduplicate_with(['a', '']) }}|",
            "{{ str::contains_all('abc', []) }}|",
            "{{ str::starts_with('abc', ['', 'a']) }}"
        ),
    ))
    .build();
    assert_eq!(
        env.render("page", ValueMap::new()).unwrap(),
        "coffee coffee coffee|ab ♥|||false|true",
    );
}
