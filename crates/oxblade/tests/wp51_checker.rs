#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    ast::Template,
    check::{
        Checker, ClassComponentCheck, ComponentDefinition, DiagnosticKind, Report, Resolver, Scope,
    },
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::TypeRegistry,
    span::SourceMap,
    value::ValueMap,
};

fn check(source: &str) -> (Report, SourceMap) {
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("probe", source), &mut sources)
        .unwrap();
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &());
    let report = checker.check(&parsed.template, &Scope::new());
    (report, sources)
}

fn check_and_render(source: &str, expected: &str) {
    let (report, sources) = check(source);
    report.assert_clean(&sources);
    let env = Environment::builder(MemoryLoader::new()).build();
    assert_eq!(env.render_str(source, ValueMap::new()).unwrap(), expected);
}

#[test]
fn imported_paths_use_runtime_alias_syntax_and_resolve_signatures() {
    check_and_render(
        "@use(str as words){{ words::headline('my_example') }}|@use(str::{upper as loud}){{ loud('ok') }}",
        "My Example|OK",
    );
    let (report, _) = check("@use(str as words){{ words::headline() }}");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.code == "argument-count")
    );
    let (report, _) = check("@use(str as words){{ words::no_such_method('x') }}");
    assert!(report.diagnostics.iter().any(|diag| {
        diag.code == "unknown-helper" && diag.message == "unknown helper `str::no_such_method`"
    }));
}

#[test]
fn loop_control_accepts_depths_and_boolean_conditions() {
    check_and_render(
        "@for(n in 0..2)@for(m in 2..4){{ n }}@break(false)@break(2)@endfor\n@endfor tail",
        "0 tail",
    );
    check_and_render(
        "@for(n in 0..2)@for(m in 2..4){{ n }}@let(depth = 2)@continue(depth)@endfor skip @endfor tail",
        "01 tail",
    );
    check_and_render(
        "@switch(0)@case(0)@continue(1)@default skipped @endswitch tail",
        "tail",
    );
    check_and_render("@for(n in 1..3){{ n }}@break(1)<b>skipped</b>@endfor", "1");
    check_and_render(
        "@for(n in 1..3){{ n }}@continue(1)<b>skipped</b>@endfor",
        "12",
    );
    for source in [
        "@foreach(n in [0])@break(2)@endforeach",
        "@foreach(n in [0])@break(-2)@endforeach",
        "@foreach(n in [0])@continue(0)@endforeach",
        "@foreach(n in [0])@continue('bad')@endforeach",
    ] {
        let (report, _) = check(source);
        assert!(report.diagnostics.iter().any(|diag| {
            diag.kind == DiagnosticKind::Error && diag.code == "loop-control-depth"
        }));
        let env = Environment::builder(MemoryLoader::new()).build();
        assert!(env.render_str(source, ValueMap::new()).is_err());
    }
}

#[test]
fn collection_combinations_keep_both_element_types_and_select_known_positions() {
    check_and_render(
        "{{ [1].merge(['x']).last().upper() }}|{{ [1].concat(['x']).last().upper() }}|{{ ['x'].merge([1]).first().upper() }}",
        "X|X|X",
    );
    check_and_render(
        "{{ [1].union([2, 'x']).last().upper() }}|{{ [1].replace(['x']).first().upper() }}|{{ ['tag'].combine(['x']).get('tag', '').upper() }}",
        "X|X|X",
    );
    check_and_render("{{ [1].merge({tag: 'x'}).get('tag', '') }}", "x");
    check_and_render("{{ [1].concat(('x', 'y')).last().upper() }}", "Y");
    let (report, _) = check("{{ [1].concat(['x']).first().upper() }}");
    assert!(report.diagnostics.iter().any(|diag| {
        diag.kind == DiagnosticKind::Error && diag.message == "no method `upper` on Int"
    }));
    let (report, _) = check("{{ [1].concat(['x']).map(|item| item + 1).to_json() }}");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| { diag.kind == DiagnosticKind::Error && diag.code == "operator-types" })
    );
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct PackageBadge {
    title: String,
}

#[oxblade::component("package::badge")]
impl PackageBadge {}

struct OpaqueResolver(ClassComponentCheck);

impl Resolver for OpaqueResolver {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        Some(ComponentDefinition {
            props: Some(self.class_component(name)?.props().clone()),
            ..Default::default()
        })
    }

    fn class_component(&self, name: &str) -> Option<&ClassComponentCheck> {
        (name == "package::badge").then_some(&self.0)
    }
}

#[test]
fn an_opaque_default_class_view_is_reported_as_unchecked() {
    let source = r#"<x-package::badge title="OK" />"#;
    let env = Environment::builder(MemoryLoader::new().view("package::badge", "{{ title }}"))
        .component(PackageBadge::OXBLADE_COMPONENT)
        .build();
    let mut sources = SourceMap::new();
    let flow = env
        .parse_source(&Source::new("probe", source), &mut sources)
        .unwrap();
    let mut registry = TypeRegistry::default();
    let registration = env
        .class_component_checks(&mut registry)
        .remove("package::badge")
        .unwrap();
    let resolver = OpaqueResolver(registration);
    let report = Checker::new(&registry, &sources, &resolver).check(&flow.template, &Scope::new());
    report.assert_clean(&sources);
    let diagnostic = report
        .diagnostics
        .iter()
        .find(|diag| diag.code == "opaque-class-view")
        .unwrap();
    assert_eq!(diagnostic.kind, DiagnosticKind::Unchecked);
    assert_eq!(diagnostic.span.slice(source), Some(source));
    assert_eq!(env.render_str(source, ValueMap::new()).unwrap(), "OK");
}

#[test]
fn collection_callbacks_see_input_types_from_both_typed_lists() {
    let prefix = "@let(a: Vec<i64> = [1])@let(b: Vec<String> = ['x'])";
    check_and_render(
        &format!("{prefix}{{{{ a.merge(b).map(|item| format('{{}}', item)).join(',') }}}}"),
        "1,x",
    );
    let (report, _) = check(&format!(
        "{prefix}{{{{ a.merge(b).map(|item| item + 1).to_json() }}}}"
    ));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.kind == DiagnosticKind::Error
                && diag.message == "Add cannot combine Int | String and Int")
    );
}

#[test]
fn guarded_reads_after_unset_are_distinct_from_bare_reads() {
    check_and_render(
        "@let(value = 'x')@unset(value){{ value ?? 'fallback' }}",
        "fallback",
    );
    let (report, _) = check("@let(value = 'x')@unset(value){{ value }}");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.kind == DiagnosticKind::Error && diag.message == "`value` was unset")
    );
}

#[test]
fn the_migration_entry_helper_supplies_a_pair_to_list_destructuring() {
    let source = "@foreach([key, value] in php::collection_entries({tag: 'x'})){{ key }}:{{ value }}@endforeach";
    let (report, sources) = check(source);
    report.assert_clean(&sources);
    let (report, _) = check("@foreach([key] in php::collection_entries([])){{ key }}@endforeach");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.code == "pattern-length")
    );
}

struct AnonymousView(Template);

impl Resolver for AnonymousView {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        (name == "box").then_some(ComponentDefinition {
            template: Some(&self.0),
            ..Default::default()
        })
    }
}

#[test]
fn implicit_slots_and_untyped_prop_defaults_follow_the_call() {
    let source = r#"<x-box size="wide" href="/docs" :tone="None"><x-slot:heading>Heading</x-slot:heading></x-box><x-box :size="3.5" /><x-box />"#;
    let view = "@props(size = 40, href = None, tone = 'muted'){{ size }}:{{ href ?? 'none' }}:{{ tone.upper() }}:{{ heading ?? 'empty' }}|";
    let env = Environment::builder(MemoryLoader::new().view("components.box", view)).build();
    let mut sources = SourceMap::new();
    let parsed = env
        .parse_source(&Source::new("root", source), &mut sources)
        .unwrap();
    let parsed_view = env
        .parse_source(&Source::new("components.box", view), &mut sources)
        .unwrap();
    let resolver = AnonymousView(parsed_view.template);
    Checker::new(&TypeRegistry::default(), &sources, &resolver)
        .check(&parsed.template, &Scope::new())
        .assert_clean(&sources);
    assert_eq!(
        env.render_str(source, ValueMap::new()).unwrap(),
        "wide:/docs:MUTED:Heading|3.5:none:MUTED:empty|40:none:MUTED:empty|"
    );
}

#[test]
fn empty_each_list_checks_the_fallback_without_loading_the_item_view() {
    check_and_render(
        "@each('not-loaded', [], 'item', 'raw|No items')",
        "No items",
    );
}

#[test]
fn literal_match_guards_only_merge_reachable_result_types() {
    check_and_render(
        "@json(match () { _ if false => [], _ if true => ({ selected: [1, 2] }), _ => false })",
        r#"{"selected":[1,2]}"#,
    );
    let (report, _) = check("@let(choose = true){{ match () { _ if choose => 1, _ => 1.0 } }}");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.kind == DiagnosticKind::Error && diag.code == "branch-type")
    );
}

#[test]
fn rust_equality_rejects_mixed_types_while_strict_membership_compares_them() {
    let source = "{{ None == 'map' }}";
    let (report, _) = check(source);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.kind == DiagnosticKind::Error
                && diag.message == "Eq cannot combine Null and String")
    );
    let env = Environment::builder(MemoryLoader::new()).build();
    let error = env.render_str(source, ValueMap::new()).unwrap_err();
    assert!(error.message.contains("incompatible operand types"));
    check_and_render(
        "{{ if [None].contains_strict('map') { 'same' } else { 'different' } }}",
        "different",
    );
}
