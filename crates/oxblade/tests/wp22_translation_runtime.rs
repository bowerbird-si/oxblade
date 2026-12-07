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

#[test]
fn trans_and_dunder_return_structured_groups_and_reject_direct_echo() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("en")).unwrap();
    std::fs::create_dir_all(dir.path().join("nl")).unwrap();
    std::fs::write(
        dir.path().join("en/editor.json"),
        r#"{"first": "EN First :name", "second": "EN Second :Name"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("nl/editor.json"),
        r#"{"title": "Bewerker :name", "save": "Opslaan"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("en/settings.json"),
        r#"{"language_select": {"nl": "Nederlands", "en": "English"}}"#,
    )
    .unwrap();
    let translator = JsonTranslator::load(dir.path(), "nl")
        .unwrap()
        .with_fallback("en");

    let env = Environment::builder(Template(
        "@foreach((k, v) in trans('editor', {'name': 'ada'})){{ k }}={{ v }};@endforeach|@foreach((k, v) in __('settings.language_select')){{ k }}={{ v }};@endforeach|{{ trans('missing.group') }}",
    ))
    .translator(translator.clone())
    .build();
    assert_eq!(
        env.render("test", ValueMap::new()).unwrap(),
        "title=Bewerker ada;save=Opslaan;|nl=Nederlands;en=English;|missing.group"
    );

    // Echoing a translation map via {{ ... }} or @lang(...) must fail at render time.
    for source in ["{{ trans('editor') }}", "@lang('editor')"] {
        let env = Environment::builder(Template(source))
            .translator(translator.clone())
            .build();
        let error = env.render("test", ValueMap::new()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Render, "{source}");
        assert!(error.message.contains("cannot be printed"), "{error}");
    }
}

#[test]
fn checker_allows_iterating_and_indexing_translations_while_rejecting_raw_echo() {
    use oxblade::{
        check::{Checker, Scope},
        lexer::DirectiveTable,
        parser::parse,
        shape::TypeRegistry,
        span::SourceMap,
    };

    let source = r#"
        @foreach((k, v) in trans('editor'))
            {{ k }}: {{ v }}
        @endforeach
        {{ __('settings.language_select')['en'] ?? '' }}
        {{ trans('messages.welcome').len() }}
    "#;
    let mut sources = SourceMap::new();
    let file = sources.add("translation.blade.html", source).unwrap();
    let parsed = parse(file, source, &DirectiveTable::new());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &());
    let report = checker.check(&parsed.template, &Scope::new());
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);

    // Raw echo of a translation still requires trusted HTML.
    for raw in [
        "{!! __('messages.welcome') !!}",
        "{!! trans('messages.welcome') !!}",
        "{!! __('a') + '!' !!}",
    ] {
        let mut sources = SourceMap::new();
        let file = sources.add("raw.blade.html", raw).unwrap();
        let parsed = parse(file, raw, &DirectiveTable::new());
        let checker = Checker::new(&registry, &sources, &());
        let report = checker.check(&parsed.template, &Scope::new());
        assert_eq!(
            report
                .diagnostics
                .iter()
                .map(|d| d.code)
                .collect::<Vec<_>>(),
            ["untrusted-html"],
            "for {raw}"
        );
    }
}

#[test]
fn checker_allows_translation_string_operators_switch_and_collect_while_blocking_html_containers() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, Resolver, Scope},
        lexer::DirectiveTable,
        parser::parse,
        shape::{FieldDesc, Presence, SourceLocation, TypeDesc, TypeRegistry},
        span::SourceMap,
    };
    use std::collections::HashMap;

    struct Components {
        templates: HashMap<&'static str, Template>,
        fixed_list_props: TypeDesc,
    }
    impl Resolver for Components {
        fn include(&self, _: &str) -> Option<&Template> {
            None
        }
        fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
            if name == "fixed-list" {
                return Some(ComponentDefinition {
                    props: Some(self.fixed_list_props.clone()),
                    ..Default::default()
                });
            }
            self.templates
                .get(name)
                .map(|template| ComponentDefinition {
                    template: Some(template),
                    ..Default::default()
                })
        }
    }

    let registry = TypeRegistry::default();
    let mut sources = SourceMap::new();
    let table = DirectiveTable::new();
    let mut templates = HashMap::new();
    for (name, body) in [
        ("str-list", "@props(items: Vec<String>)\n"),
        ("str-map", "@props(items: Map<String, String>)\n"),
        (
            "nested-map",
            "@props(items: Map<String, Map<String, String>>)\n",
        ),
        ("raw-list", "@props(items: Vec<Html>)\n"),
        ("raw-map", "@props(items: Map<String, Html>)\n"),
        ("int-list", "@props(items: Vec<Int>)\n"),
        ("int-bool-map", "@props(items: Map<Int, Bool>)\n"),
    ] {
        let file = sources.add(format!("{name}.blade.html"), body).unwrap();
        let parsed = parse(file, body, &table);
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        templates.insert(name, parsed.template);
    }
    let resolver = Components {
        templates,
        fixed_list_props: TypeDesc::Struct(vec![FieldDesc {
            name: "items",
            aliases: Vec::new(),
            presence: Presence::Required,
            flatten: false,
            ty: TypeDesc::List {
                element: Box::new(TypeDesc::String),
                length: Some(3),
            },
            source: SourceLocation {
                file: "test.rs",
                line: 1,
                column: 1,
            },
        }]),
    };

    let valid = r#"
        @if(__('messages.welcome') == 'Hello' && 'Hello' == __('messages.welcome'))
            {{ __('a') + '!' }}
            {{ 'Hi ' + __('a') }}
        @endif
        @if(trans('a') != 'b' && __('a') < 'z' && 'a' <= __('z') && __('a') > 'b' && __('a') >= 'b')
            ok
        @endif
        @switch(__('status.label'))
            @case('Active')
                active
                @break
            @default
                other
        @endswitch
        {{ match __('status.label') { 'Active' => 'yes', _ => 'no' } }}
        @foreach((k, v) in collect(trans('editor')))
            {{ k }}: {{ v }}
        @endforeach
        {{ collect(trans('editor')).get('bold') ?? '' }}
        {{ collect(trans('editor')).only(['bold']).len() }}
        <x-str-list :items="trans('editor')" />
        <x-str-map :items="trans('editor')" />
        <x-nested-map :items="trans('editor')" />
    "#;
    let file = sources.add("valid.blade.html", valid).unwrap();
    let parsed = parse(file, valid, &table);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let checker = Checker::new(&registry, &sources, &resolver);
    let report = checker.check(&parsed.template, &Scope::new());
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);

    // Trust-line and inner-type checks must reject Html containers, numeric containers, and fixed arrays.
    for (index, rejected) in [
        "<x-raw-list :items=\"trans('editor')\" />",
        "<x-raw-map :items=\"trans('editor')\" />",
        "<x-int-list :items=\"trans('editor')\" />",
        "<x-fixed-list :items=\"trans('editor')\" />",
        "<x-int-bool-map :items=\"trans('editor')\" />",
    ]
    .into_iter()
    .enumerate()
    {
        let file = sources
            .add(format!("rejected-{index}.blade.html"), rejected)
            .unwrap();
        let parsed = parse(file, rejected, &table);
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let checker = Checker::new(&registry, &sources, &resolver);
        let report = checker.check(&parsed.template, &Scope::new());
        assert!(
            !report.diagnostics.is_empty(),
            "expected diagnostic rejecting {rejected}"
        );
    }
}
