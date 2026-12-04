#![allow(dead_code)]
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.

use oxblade::ast::Template;
use oxblade::check::{
    Checker, ComponentDefinition, DiagnosticKind, Placeholder, Report, Resolver, Scope, Signature,
};
use oxblade::lexer::DirectiveTable;
use oxblade::parser::parse;
use oxblade::shape::{TypeDesc, TypeRegistry};
use oxblade::span::SourceMap;
use oxblade::{Html, Shape};
use std::collections::BTreeMap;

#[derive(Shape)]
struct Country {
    name: String,
}

#[derive(Shape)]
struct CityCard {
    name: String,
    rating: f64,
    country: Option<Country>,
    slug: String,
}

#[derive(Shape)]
struct Model {
    city: CityCard,
    cities: Vec<CityCard>,
    flags: Vec<bool>,
    title: String,
    count: i64,
    score: f64,
    shown: bool,
    untyped: serde_json::Value,
    bio: Html,
}

#[derive(Default)]
struct Views(BTreeMap<String, Template>);

impl Resolver for Views {
    fn include(&self, name: &str) -> Option<&Template> {
        self.0.get(name)
    }
    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        Some(ComponentDefinition {
            template: Some(self.0.get(name)?),
            ..Default::default()
        })
    }
}

fn template(sources: &mut SourceMap, name: &str, body: &str) -> Template {
    let file = sources.add(name, body).unwrap();
    let result = parse(file, body, &DirectiveTable::new());
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result.template
}

fn check(body: &str) -> (Report, SourceMap) {
    let mut sources = SourceMap::new();
    let mut registry = TypeRegistry::default();
    let model = Model::serialize_shape(&mut registry);
    let root = template(&mut sources, "root.blade.html", body);
    let checker = Checker::new(&registry, &sources, &());
    let report = checker.check(&root, &checker.scope(model));
    (report, sources)
}

fn errors(report: &Report) -> Vec<&str> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Error)
        .map(|d| d.code)
        .collect()
}

#[test]
fn checks_append_prepend_and_localized_calendar_calls() {
    let (report, _) = check(concat!(
        "{{ title.prepend('(', count).append(score, ')') }}",
        "{{ title.append().prepend() }}",
        "{{ date('2024-01-31').locale('fr').add_month_no_overflow().iso_format('LL') }}"
    ));
    assert!(errors(&report).is_empty(), "{:?}", report.diagnostics);

    let (report, _) = check("{{ title.append(true) }}{{ title.prepend([1]) }}");
    assert_eq!(errors(&report), ["argument-type", "argument-type"]);
}

#[test]
fn reports_spec_examples_and_preserves_caller_spans() {
    let mut sources = SourceMap::new();
    let mut registry = TypeRegistry::default();
    let model = Model::serialize_shape(&mut registry);
    let partial = template(
        &mut sources,
        "cities/partials/score.blade.html",
        "<b>{{ number_format(city.ratting, 1) }}</b>",
    );
    let component = template(
        &mut sources,
        "components/ui/kpi.blade.html",
        "@props(value: Text){{ value }}",
    );
    let index = template(
        &mut sources,
        "taxes/index.blade.html",
        "@include('score')\n<x-ui.kpi />\n{{ route('places.show', city.slug) }}",
    );
    let other = template(&mut sources, "cities/show.blade.html", "@include('score')");
    let views = Views(BTreeMap::from([
        ("score".into(), partial),
        ("ui.kpi".into(), component),
    ]));
    let mut checker = Checker::new(&registry, &sources, &views);
    checker.routes.insert(
        "places.show".into(),
        ["country", "city"]
            .map(|name| Placeholder {
                name: name.into(),
                ty: TypeDesc::String,
                optional: false,
                model_key: None,
            })
            .to_vec(),
    );
    let scope = checker.scope(model);
    let report = checker.check_views([(&index, &scope), (&other, &scope)]);
    assert_eq!(
        errors(&report),
        [
            "unknown-field",
            "missing-component-prop",
            "route-parameters"
        ]
    );
    let typo = &report.diagnostics[0];
    assert_eq!(
        typo.span.slice(sources.source(typo.span.file).unwrap()),
        Some("ratting")
    );
    assert_eq!(typo.callers.len(), 2);
    assert_eq!(report.templates, 4);
    let output = report.render(&sources);
    assert!(output.contains("no field `ratting` on `CityCard`; did you mean `rating`?"));
    assert!(output.contains("`<x-ui.kpi>` needs the prop `value`"));
    assert!(
        output.contains("placeholders {country} and {city}; this call passes one positional value")
    );
    let json = report.to_json(&sources);
    assert_eq!(
        json["diagnostics"][0]["callers"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        json["diagnostics"][0]["location"]["file"],
        "cities/partials/score.blade.html"
    );
}

#[test]
fn checks_each_distinct_include_scope_and_contracts() {
    let mut sources = SourceMap::new();
    let registry = TypeRegistry::default();
    let partial = template(&mut sources, "row", "{{ score + 1 }}");
    let typed = template(&mut sources, "typed", "@props(score: Int){{ score }}");
    let root = template(
        &mut sources,
        "root",
        "@include('row', {score: 1})@include('row', {score: 'bad'})@include('row', {score: 'bad'})@include('typed', {score: true})",
    );
    let views = Views(BTreeMap::from([
        ("row".into(), partial),
        ("typed".into(), typed),
    ]));
    let checker = Checker::new(&registry, &sources, &views);
    let report = checker.check(&root, &Scope::new());
    assert_eq!(
        errors(&report),
        ["operator-types", "include-prop-type"],
        "{}",
        report.render(&sources)
    );
    assert_eq!(report.diagnostics[0].callers.len(), 2);
}

#[test]
fn narrows_optional_places_through_guards_and_optional_access() {
    let (report, sources) = check(
        r#"
        {{ city.country?.name ?? 'Unknown' }}
        @isset(city.country){{ city.country.name }}@endisset
        @if (isset(city['country']) && city.country.name == 'Portugal'){{ city.country.name }}@endif
        @if (city.country.is_none())missing @else{{ city.country.name }}@endif
        {{ if city.country.is_some() { city.country.name } else { 'Unknown' } }}
    "#,
    );
    report.assert_clean(&sources);
}

#[test]
fn retains_type_errors_under_guards_and_invalidates_facts_after_mutation() {
    let (report, _) = check(
        r#"
        {{ city.country.name }}
        {{ count?.missing ?? 0 }}
        {{ cities['x'] ?? 'bad' }}
        @let(mut country: Option<Country> = city.country)
        @if (country.is_some())
            @code(country = None)
            {{ country.name }}
        @endif
    "#,
    );
    assert_eq!(
        errors(&report),
        [
            "optional-access",
            "unknown-field",
            "index-key",
            "optional-access"
        ]
    );
}

#[test]
fn fixes_bool_conditions_and_checks_numeric_operators_and_casts() {
    let (report, _) = check(
        r#"
        @if (title)@endif @if (count)@endif @if (score)@endif @if (city.country)@endif
        @checked(title) @class(['active' => count])
        {{ count + score }} {{ count == title }} {{ title as i64 }} {{ count / 0 }}
        {{ count / 2 }} {{ count as f64 + score }}
    "#,
    );
    let fixes: Vec<_> = report
        .diagnostics
        .iter()
        .filter_map(|d| d.fix.as_ref().map(|f| f.replacement.as_str()))
        .collect();
    assert_eq!(
        fixes,
        [
            "filled(title)",
            "count != 0",
            "score != 0.0",
            "city.country.is_some()",
            "filled(title)",
            "count != 0"
        ]
    );
    assert_eq!(
        errors(&report)
            .iter()
            .filter(|&&c| c == "operator-types")
            .count(),
        2
    );
    assert!(errors(&report).contains(&"division-by-zero"));
    assert!(errors(&report).contains(&"invalid-cast"));
}

#[test]
fn enforces_binding_lifetime_and_mutability() {
    let (report, _) = check(
        r#"
        {{ later }}
        @let(later = 1)
        @code(later += 1)
        @if (shown) @let(local = 4) @endif
        {{ local }}
        @unset(later) {{ later }}
        @code(cities.push(city))
    "#,
    );
    assert_eq!(
        errors(&report),
        [
            "unknown-name",
            "immutable-binding",
            "unknown-name",
            "unknown-name",
            "immutable-binding"
        ]
    );
}

#[test]
fn infers_collection_callbacks_tuple_literals_and_parent_loops() {
    let (report, sources) = check(
        r#"
        @let(crumbs: Vec<(String, Option<String>)> = [['Libraries', '/libraries'], ['Portugal', None]])
        @foreach ([label, url] in crumbs){{ label }}{{ url }}@endforeach
        @foreach ((slug, group) in cities.group_by(|c| c.slug))
            @foreach (card in group.filter(|c| c.rating >= 8.0))
                {{ slug }} {{ loop.parent.index }} {{ loop.index }} {{ card.name }}
            @endforeach
        @endforeach
        {{ cities.map(|c, i| format('{i}: {}', c.name)).join(', ') }}
        {{ cities.reduce(|total, c| total + c.rating, 0.0) }}
    "#,
    );
    report.assert_clean(&sources);
    let (report, _) = check(
        "{{ cities.filter(|c| c.name).len() }} {{ cities.pluck('ratting').len() }} {{ loop.index }} {{ (1, 'a')[2] }}",
    );
    assert_eq!(
        errors(&report),
        [
            "closure-result",
            "unknown-field",
            "unknown-name",
            "index-bounds"
        ]
    );
}

#[test]
fn checks_user_defined_helper_method_and_variadic_types() {
    let mut sources = SourceMap::new();
    let mut registry = TypeRegistry::default();
    let shape = Model::serialize_shape(&mut registry);
    let root = template(
        &mut sources,
        "root",
        "{{ label(title) }} {{ label(title, 1, 'ok', 'fine') }} {{ label(title, true) }} {{ label(title, 1, 2) }} {{ city.score_for('safety') }} {{ city.score_for(4) }}",
    );
    let mut checker = Checker::new(&registry, &sources, &());
    checker.helpers.insert(
        "label".into(),
        Signature {
            parameters: vec![TypeDesc::String, TypeDesc::Option(Box::new(TypeDesc::Int))],
            variadic: Some(TypeDesc::String),
            returns: TypeDesc::String,
        },
    );
    checker.methods.insert(
        (std::any::type_name::<CityCard>().into(), "score_for".into()),
        Signature::new(vec![TypeDesc::String], TypeDesc::Float),
    );
    let report = checker.check(&root, &checker.scope(shape));
    assert_eq!(
        errors(&report),
        ["argument-type", "argument-type", "argument-type"]
    );
}

#[test]
fn validates_component_literal_props_bound_props_and_slot_contracts() {
    let mut sources = SourceMap::new();
    let registry = TypeRegistry::default();
    let panel = template(
        &mut sources,
        "panel",
        "@props(heading_level: u8, body: Slot, footer: Option<Slot> = None){!! body !!}@isset(footer){!! footer !!}@endisset",
    );
    let root = template(
        &mut sources,
        "root",
        r#"
        <x-panel heading-level="3"><x-slot:body>OK</x-slot:body></x-panel>
        <x-panel heading-level="300"><x-slot:body>OK</x-slot:body></x-panel>
        <x-panel :heading-level="'3'"><x-slot:footre>Oops</x-slot:footre></x-panel>
        <x-panel heading-level="3">@if (show_body)<x-slot:body>Maybe</x-slot:body>@endif</x-panel>
    "#,
    );
    let views = Views(BTreeMap::from([("panel".into(), panel)]));
    let checker = Checker::new(&registry, &sources, &views);
    let report = checker.check(&root, &Scope::from([("show_body".into(), TypeDesc::Bool)]));
    assert_eq!(
        errors(&report),
        [
            "literal-prop-type",
            "component-prop-type",
            "unknown-component-slot",
            "missing-component-slot"
        ]
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "conditional-component-slot" && d.kind == DiagnosticKind::Unchecked)
    );
}

#[test]
fn lints_template_constructs_and_accepts_explicit_javascript_encoding() {
    let (report, sources) = check(
        r#"
        <button onclick="doThing('{{ title }}')" :class="'{{ title }}'" x-text="{{ title }}">{{ shown }}</button>
        <button data-title="{{ title }}" :class="{!! js(title) !!}">safe</button>
        @switch(count) @case(1) one @case(2) two @break @endswitch
        @dump(city) @dd(city)
        {{-- RUST-BLADE-TODO(io): replace this --}}
        {!! title !!} {!! bio !!}
    "#,
    );
    assert_eq!(errors(&report), ["migration-todo", "untrusted-html"]);
    let warnings: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Warning && d.code != "unused-view-field")
        .map(|d| d.code)
        .collect();
    assert_eq!(
        warnings,
        [
            "script-attribute-echo",
            "script-attribute-echo",
            "script-attribute-echo",
            "echo-bool",
            "switch-fallthrough",
            "debug-directive",
            "debug-directive"
        ],
        "{}",
        report.render(&sources)
    );
}

#[test]
fn checks_ability_argument_shape_and_lists_unchecked_paths() {
    let body = "@can('edit', city)ok @endcan @can(1)bad @endcan {{ flags[0] }} {{ route(title) }} {{ untyped.foo() }} {{ 1 / count }} <x-dynamic-component :component=\"title\" />";
    let (report, _) = check(body);
    let (shifted, _) = check(&format!("<!-- inserted line -->\n{body}"));
    assert_eq!(errors(&report), ["ability-name"]);
    let ids = |report: &Report| {
        report
            .diagnostics
            .iter()
            .filter(|d| d.kind == DiagnosticKind::Unchecked)
            .map(|d| (d.code, d.id.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let unchecked = ids(&report);
    assert_eq!(unchecked, ids(&shifted));
    for name in [
        "list-index",
        "dynamic-route",
        "any-value",
        "any-method",
        "nonzero-divisor",
        "dynamic-component",
    ] {
        assert!(unchecked.contains_key(name), "{name}");
    }
}

#[test]
fn checks_presence_after_nested_writes_and_on_later_loop_iterations() {
    let (report, sources) = check(
        r#"
        @let(mut country: Option<Country> = city.country)
        @isset(country)
            @if (shown)
                @code(country = None)
                @let(country = 'shadow')
            @endif
            {{ country.name }}
        @endisset
        @isset(country)
            @foreach (item in cities){{ country.name }} @code(country = None)@endforeach
        @endisset
    "#,
    );
    assert_eq!(
        errors(&report),
        ["optional-access", "optional-access"],
        "{}",
        report.render(&sources)
    );
}

#[test]
fn reports_unused_fields_without_counting_a_local_shadow_as_a_read() {
    let mut sources = SourceMap::new();
    let partial = template(&mut sources, "row", "@props(score: Int){{ score }}");
    let root = template(
        &mut sources,
        "root",
        "@include('row')@let(label = 'local'){{ label }}",
    );
    let views = Views(BTreeMap::from([("row".into(), partial)]));
    let registry = TypeRegistry::default();
    let checker = Checker::new(&registry, &sources, &views);
    let scope = Scope::from([
        ("label".into(), TypeDesc::String),
        ("score".into(), TypeDesc::Int),
    ]);
    let report = checker.check(&root, &scope);
    assert!(report.is_clean());
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(
        report.diagnostics[0].message,
        "view-model field `label` is never read"
    );
}

#[test]
fn checks_route_models_aliases_and_named_arguments() {
    let mut sources = SourceMap::new();
    let mut registry = TypeRegistry::default();
    let model = Model::serialize_shape(&mut registry);
    let root = template(
        &mut sources,
        "root",
        r#"
        {{ route('places.show', {city, tab: 'visas'}) }}
        {{ route('places::show', city) }}
        {{ route('places.show', {city: count}) }}
        {{ route('missing', city) }}
    "#,
    );
    let mut checker = Checker::new(&registry, &sources, &());
    let placeholders = vec![Placeholder {
        name: "city".into(),
        ty: TypeDesc::String,
        optional: false,
        model_key: Some("slug".into()),
    }];
    checker
        .routes
        .insert("places.show".into(), placeholders.clone());
    checker
        .routes
        .insert("handlers::places::show".into(), placeholders);
    let report = checker.check(&root, &checker.scope(model));
    assert_eq!(
        errors(&report),
        ["route-parameter-type", "unknown-route"],
        "{}",
        report.render(&sources)
    );
}

#[test]
fn checks_serialized_absence_and_registered_injection_methods() {
    #[derive(Shape)]
    struct Sparse {
        #[serde(skip_serializing_if = "String::is_empty")]
        subtitle: String,
    }
    let mut sources = SourceMap::new();
    let mut registry = TypeRegistry::default();
    let model = Sparse::serialize_shape(&mut registry);
    let root = template(
        &mut sources,
        "root",
        r#"
        @inject(rates: crate::money::Rates)
        {{ subtitle?.len() ?? 0 }}
        {{ subtitle.len() }}
        {{ rates.convert(17) }}
        {{ rates.convert('17') }}
        {{ region }}
    "#,
    );
    let mut checker = Checker::new(&registry, &sources, &());
    checker.methods.insert(
        ("crate::money::Rates".into(), "convert".into()),
        Signature::new(vec![TypeDesc::Int], TypeDesc::Float),
    );
    checker.shared.insert("region".into(), TypeDesc::String);
    checker.middleware.insert("region".into());
    let report = checker.check(&root, &checker.scope(model));
    assert_eq!(
        errors(&report),
        ["absent-access", "argument-type"],
        "{}",
        report.render(&sources)
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "middleware-value")
    );
}

#[test]
fn narrows_a_checked_index_until_its_key_changes() {
    let (report, sources) = check(
        r#"
        @let(mut index = 0)
        @isset(cities[index].country)
            {{ cities[index].country.name }}
            @code(index = 1)
            {{ cities[index].country.name }}
        @endisset
    "#,
    );
    assert_eq!(
        errors(&report),
        ["optional-access"],
        "{}",
        report.render(&sources)
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.code == "list-index")
            .count(),
        1
    );
}
