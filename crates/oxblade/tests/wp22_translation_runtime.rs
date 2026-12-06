#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{path::Path, sync::Arc};

use oxblade::{
    engine::{Environment, Limits, Options, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, Source},
    translate::JsonTranslator,
    value::{Value, ValueMap},
};

struct Template<'a>(&'a str);

impl Loader for Template<'_> {
    fn load(&self, name: &str) -> Result<Source> {
        Ok(Source::new(name, self.0))
    }
}

#[test]
fn explicit_and_request_locales_take_precedence_without_mutating_the_environment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/cases/translations/dictionary/lang");
    let translator = JsonTranslator::load(path, "en")
        .unwrap()
        .with_fallback("en");
    let env = Environment::builder(Template(
        "{{ __('Welcome, :name', {name: 'ana'}) }}|{{ trans('Welcome, :name', {name: 'ana'}, 'nl') }}",
    ))
    .translator(translator)
    .build();
    let dutch = RequestContext {
        locale: Some("nl".into()),
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(
            env.render("test", ValueMap::new()).unwrap(),
            "Welcome, ana|Welkom, Ana en ANA"
        );
        assert_eq!(
            env.render_layers("test", [], &dutch, None).unwrap(),
            "Welkom, Ana en ANA|Welkom, Ana en ANA"
        );
    }
}

#[test]
fn existing_helper_registrations_still_override_the_builtin() {
    let env = Environment::builder(Template("{{ __('x') }}|@lang('y')"))
        .helper("__", Arc::new(|_| Ok(Value::string("<custom>"))))
        .build();
    assert_eq!(
        env.render("test", ValueMap::new()).unwrap(),
        "&lt;custom&gt;|<custom>"
    );
}

#[test]
fn translation_replacement_expansion_is_bounded_even_inside_expressions() {
    let env = Environment::builder(Template(
        "{{ __(':word:word:word', {word: '12345678'}).len() }}",
    ))
    .options(Options {
        limits: Limits {
            output: 16,
            ..Limits::default()
        },
        ..Options::default()
    })
    .build();
    let error = env.render("test", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.limit_kind(), Some(oxblade::error::LimitKind::Output));
    assert!(error.message.contains("translation"));
    assert!(error.span.is_some());
}

#[test]
fn translation_arguments_report_errors_with_a_span() {
    for source in ["{{ trans_choice('x', '2') }}", "@lang('x', 'not a map')"] {
        let env = Environment::builder(Template(source)).build();
        let error = env.render("test", ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render);
        assert!(error.span.is_some());
    }
}

#[test]
fn checker_accepts_float_counts_and_an_explicit_none_locale() {
    use oxblade::{
        check::{Checker, Scope},
        lexer::DirectiveTable,
        parser::parse,
        shape::TypeRegistry,
        span::SourceMap,
    };

    let source = "{{ trans_choice('one|many', 1.5, {}, None) }}{{ __('hello', {}, None) }}";
    let mut sources = SourceMap::new();
    let file = sources.add("translation.blade.html", source).unwrap();
    let parsed = parse(file, source, &DirectiveTable::new());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &());
    let report = checker.check(&parsed.template, &Scope::new());
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

#[test]
fn matcher_construction_is_bounded_even_when_most_keys_are_unused() {
    let source = "{{ __(':cat unused padding', {cat: 'x', elephant: 'y', dolphin: 'z', giraffe: 'g', flamingo: 'f'}).len() }}";
    let env = Environment::builder(Template(source))
        .options(Options {
            limits: Limits {
                output: 24,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let error = env.render("test", ValueMap::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(
        error.limit_kind(),
        Some(oxblade::error::LimitKind::Expansion)
    );
    assert!(error.message.contains("translation matcher"));
    assert!(error.span.is_some());
}
