#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    ast::Template,
    check::{Checker, ComponentDefinition, DiagnosticKind, Resolver, Scope, Signature},
    engine::Environment,
    lexer::DirectiveTable,
    loader::{MemoryLoader, Source},
    parser::parse,
    shape::{TypeDesc, TypeRegistry},
    span::SourceMap,
};

struct Views {
    panel: Template,
    debug: bool,
}

impl Resolver for Views {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        (name == "panel").then_some(ComponentDefinition {
            template: Some(&self.panel),
            ..Default::default()
        })
    }

    fn debug_directives(&self) -> bool {
        self.debug
    }
}

#[test]
fn the_core_checker_respects_the_render_debug_policy() {
    let source = Source::new("root", "@dump(some_missing_helper())");
    for debug in [false, true] {
        let env = Environment::builder(MemoryLoader::new())
            .debug_directives(debug)
            .build();
        let mut sources = SourceMap::new();
        let template = env.parse_source(&source, &mut sources).unwrap().template;
        let resolver = Views {
            panel: template.clone(),
            debug: env.debug_directives_enabled(),
        };
        let registry = TypeRegistry::default();
        let report = Checker::new(&registry, &sources, &resolver).check(&template, &Scope::new());
        assert_eq!(
            report
                .diagnostics
                .iter()
                .find(|d| d.code == "debug-directive")
                .unwrap()
                .kind,
            if debug {
                DiagnosticKind::Warning
            } else {
                DiagnosticKind::Error
            },
        );
        assert_eq!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "unknown-helper"),
            debug
        );
        assert_eq!(
            env.render_str(source.text.as_ref(), Default::default())
                .is_err(),
            debug
        );
    }
}

#[test]
fn checks_attribute_callbacks_when_their_arguments_or_results_have_the_wrong_type() {
    let panel_source = Source::new(
        "components.panel",
        concat!(
            "{{ attributes.first(|unexpected| unexpected) }}",
            "{{ attributes.get('id', |unexpected| unexpected) }}",
            "{{ attributes.filter(|_, key| key.trim()) }}",
            "{{ attributes.unless(|bag| bag.to_html(), |bag| bag) }}",
        ),
    );
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let panel = env
        .parse_source(&panel_source, &mut sources)
        .unwrap()
        .template;
    let root = env
        .parse_source(&Source::new("root", "<x-panel />"), &mut sources)
        .unwrap()
        .template;
    let resolver = Views { panel, debug: true };
    let registry = TypeRegistry::default();
    let report = Checker::new(&registry, &sources, &resolver).check(&root, &Scope::new());
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.code == "closure-arity")
            .count(),
        2
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "closure-result")
    );
    assert!(report.diagnostics.iter().any(|d| d.code == "argument-type"));
}

#[test]
fn uses_the_selected_attribute_callback_result_type() {
    let source = "{{ attributes.when(true, |_| 'yes').len() }}";
    let env = Environment::builder(MemoryLoader::new().view("components.panel", source)).build();
    let mut sources = SourceMap::new();
    let panel = env
        .parse_source(&Source::new("components.panel", source), &mut sources)
        .unwrap()
        .template;
    let root = env
        .parse_source(&Source::new("root", "<x-panel />"), &mut sources)
        .unwrap()
        .template;
    let resolver = Views { panel, debug: true };
    let registry = TypeRegistry::default();
    Checker::new(&registry, &sources, &resolver)
        .check(&root, &Scope::new())
        .assert_clean(&sources);
    assert_eq!(
        env.render_str("<x-panel />", Default::default()).unwrap(),
        "3"
    );
}

#[test]
fn checks_runtime_aliases_and_collection_arity() {
    let source = concat!(
        "{{ 'café'.ascii_with() }}|",
        "{{ date('2026-01-03T00:00:00Z').add_minutes(1).format('H:i') }}|",
        "{{ arr::where_not_null([1, None]).len() }}|",
        "{{ collection::range(1, 3).sum() }}",
    );
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let template = env
        .parse_source(&Source::new("root", source), &mut sources)
        .unwrap()
        .template;
    let registry = TypeRegistry::default();
    let report = Checker::new(&registry, &sources, &()).check(&template, &Scope::new());
    report.assert_clean(&sources);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "array-signature")
    );
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "cafe|00:01|1|6"
    );
}

#[test]
fn parser_only_directives_check_expressions_and_use_signatures_when_supplied() {
    let source = "@money(label) @money(missing)";
    let mut sources = SourceMap::new();
    let file = sources.add("page", source).unwrap();
    let mut directives = DirectiveTable::new();
    directives.register_directive("money", true);
    let parsed = parse(file, source, &directives);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let types = TypeRegistry::default();
    let mut checker = Checker::new(&types, &sources, &());
    let scope = Scope::from([("label".into(), TypeDesc::String)]);
    let untyped = checker.check(&parsed.template, &scope);
    assert!(untyped.diagnostics.iter().any(|d| d.code == "unknown-name"));
    assert_eq!(
        untyped
            .diagnostics
            .iter()
            .filter(|d| d.kind == DiagnosticKind::Unchecked)
            .count(),
        2,
    );
    assert!(
        !untyped
            .diagnostics
            .iter()
            .any(|d| d.code == "unknown-directive-helper")
    );

    checker.helpers.insert(
        "money".into(),
        Signature::new(vec![TypeDesc::Int], TypeDesc::Null),
    );
    let typed = checker.check(&parsed.template, &scope);
    assert!(typed.diagnostics.iter().any(|d| d.code == "argument-type"));
}

#[test]
fn css_maps_check_positional_text_and_named_conditions() {
    let source = concat!(
        "@let(index = 12)",
        "@class({ [index]: 'inline', '13': 'block', selected: true })|",
        "@style({ [index]: 'display: block;', 'color: red': true })",
    );
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let template = env
        .parse_source(&Source::new("root", source), &mut sources)
        .unwrap()
        .template;
    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &());
    checker
        .check(&template, &Scope::new())
        .assert_clean(&sources);
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "class=\"inline block selected\"|style=\"display: block; color: red;\"",
    );

    let bad = Source::new(
        "bad",
        "@class({ selected: 'inline', '01': 'block', [12]: true })",
    );
    let template = env.parse_source(&bad, &mut sources).unwrap().template;
    let report = Checker::new(&registry, &sources, &()).check(&template, &Scope::new());
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.kind == DiagnosticKind::Error)
            .count(),
        3
    );
    assert!(report.diagnostics.iter().any(|d| d.code == "css-text"));
}
