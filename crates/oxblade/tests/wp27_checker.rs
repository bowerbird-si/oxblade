#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    ast::Template,
    check::{Checker, ComponentDefinition, DiagnosticKind, Resolver, Scope},
    lexer::DirectiveTable,
    parser::parse,
    shape::TypeRegistry,
    span::SourceMap,
};

struct Panel(Template);

impl Resolver for Panel {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        (name == "panel").then_some(ComponentDefinition {
            template: Some(&self.0),
            ..Default::default()
        })
    }
}

#[test]
fn checks_component_attribute_and_slot_operations() {
    let source = r#"
        {{ attributes.merge() }}
        {{ attributes.merge({id: 'main'}, false).offset_set('role', 'group').offset_unset('id') }}
        {{ attributes.offset_exists('id') }}{{ attributes.offset_get('id') }}
        {{ attributes.first(|| 'value') }}{{ attributes.get('id', || 'value') }}
        {{ attributes.set_attributes({id: 'main'}).to_html() }}
        {{ attributes({id: 'main'}) }}
        {{ attributes.all().len() }}{{ attributes.all(['id']).len() }}
        {{ attributes.get_attributes().len() }}{{ attributes.to_array().len() }}
        {{ attributes.json_serialize().len() }}{{ attributes.get_iterator().len() }}
        {{ attributes.only(None).except(None).only_props({id: None}).except_props(['id']) }}
        {{ attributes.where_starts_with('data-').where_doesnt_start_with('wire:').that_start_with('aria-') }}
        {{ attributes.has({one: 'id'}) }}{{ attributes.has_any(['id']) }}{{ attributes.missing('id') }}
        {{ attributes.class(['box']).style(['display: block']).merge({id: attributes.prepends('one')}) }}
        {{ attributes.filter(|val, key| key.starts_with('data-')) }}
        {{ attributes.when(true, |bag| bag.only(['id'])) }}
        {{ attributes.unless(|bag| bag.has('id'), |bag, test| bag, |bag| bag) }}
        {{ attributes.is_empty() }}{{ attributes.is_not_empty() }}
        {{ slot.has_actual_content() }}{{ slot.has_actual_content(|value| value) }}{{ slot.has_actual_content(|| 'yes') }}
        {{ slot.is_empty() }}{{ slot.is_not_empty() }}{{ slot.to_html() }}
        {{ slot.attributes.to_html() }}{{ slot.trim() }}
    "#;
    let mut sources = SourceMap::new();
    let file = sources.add("panel", source).unwrap();
    let root = "<x-panel>content</x-panel>";
    let root_file = sources.add("root", root).unwrap();
    let directives = DirectiveTable::new();
    let panel = parse(file, source, &directives);
    assert!(panel.errors.is_empty(), "{:?}", panel.errors);
    let parsed = parse(root_file, root, &directives);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let resolver = Panel(panel.template);
    let types = TypeRegistry::default();
    let checker = Checker::new(&types, &sources, &resolver);
    let report = checker.check(&parsed.template, &Scope::new());
    let errors: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

#[test]
fn checks_typed_paginator_url_operations() {
    use oxblade::shape::TypeDesc;

    let source = r#"
        {{ p.url(2) }}
        {{ p.appends({q: 'x'}).fragment('top').url(2) }}
        @let(next = p.appends('q', 'x'))
        {{ next.url(2) }}
        {{ p.appends(['x']).url(2) }}
        {{ p.appends(None).url(2) }}
        @foreach (item in p.fragment('top').items()){{ item + 1 }}@endforeach
        {{ (p.fragment() ?? '').len() }}
        {{ (p.fragment(None) ?? '').len() }}
        @let(urls = p.get_url_range(1, 2))
        @if (isset(urls))
            @foreach ((page, url) in urls){{ page + 1 }}{{ url.len() }}@endforeach
        @endif
    "#;
    let mut sources = SourceMap::new();
    let file = sources.add("page", source).unwrap();
    let parsed = parse(file, source, &DirectiveTable::new());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let types = TypeRegistry::default();
    let mut checker = Checker::new(&types, &sources, &());
    checker.paginators.insert("Page".into(), TypeDesc::Int);
    let scope = Scope::from([("p".into(), TypeDesc::Ref("Page"))]);
    let report = checker.check(&parsed.template, &scope);
    assert!(report.diagnostics.is_empty(), "{:#?}", report.diagnostics);
}

#[test]
fn integer_selectors_produce_string_keys() {
    let env = oxblade::engine::Environment::builder(oxblade::loader::MemoryLoader::new()).build();
    let mut failures = Vec::new();
    for (expression, sorted) in [
        (
            "[10,2,10].group_by(|n| n)",
            "[&quot;10&quot;,&quot;2&quot;]",
        ),
        ("[10,2].key_by(|n| n)", "[&quot;10&quot;,&quot;2&quot;]"),
    ] {
        let source = format!("{{{{ {expression}.sort_keys().keys().to_json() }}}}");
        assert_eq!(env.render_str(&source, Default::default()).unwrap(), sorted);
        assert!(collection_errors(&source).is_empty(), "{source}");

        let source = format!("@foreach ((k, v) in {expression}){{{{ k + 1 }}}}@endforeach");
        let errors = collection_errors(&source);
        if !errors.iter().any(|error| error.message.contains("String")) {
            failures.push(format!("{source}: {errors:?}"));
        }
        let error = env.render_str(&source, Default::default()).unwrap_err();
        assert!(error.message.contains("string and i64"), "{error}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn map_chunks_check_against_their_runtime_keys() {
    fn case(flag: &str, body: &str) -> String {
        format!("@foreach (part in {{a:5,b:6}}.chunk(2{flag})){body}@endforeach")
    }

    let env = oxblade::engine::Environment::builder(oxblade::loader::MemoryLoader::new()).build();
    let mut failures = Vec::new();
    for (flag, body, expected) in [
        (
            ",false",
            "{{ part.get('a') ?? 99 }}",
            Err("expected integer, got string"),
        ),
        (",false", "{{ part.get(0) }}", Ok("5")),
        (",preserve_keys: false", "{{ part.get(0) }}", Ok("5")),
        (
            ",false",
            "@foreach ((key, value) in part){{ key.to_uppercase() }}@endforeach\n",
            Err("on i64"),
        ),
        ("", "{{ part.get('a') }}", Ok("5")),
        (",true", "{{ part.get('b') }}", Ok("6")),
        (
            ",keep",
            "{{ part.values().get(0) }}@foreach ((key, value) in part){{ key }}={{ value }};@endforeach\n",
            Ok("5a=5;b=6;"),
        ),
    ] {
        let source = case(flag, body);
        let errors = collection_errors(&source);
        if errors.is_empty() != expected.is_ok() {
            failures.push(format!("{source}: {errors:?}"));
        }
        for keep in [true, false] {
            let data = [("keep".into(), oxblade::value::Value::Bool(keep))].into();
            let rendered = env.render_str(&source, data);
            match expected {
                Ok(_) if flag == ",keep" && !keep => assert_eq!(rendered.unwrap(), "50=5;1=6;"),
                Ok(html) => assert_eq!(rendered.unwrap(), html, "{source}"),
                Err(message) => {
                    let error = rendered.unwrap_err();
                    assert!(error.message.contains(message), "{error}");
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn collection_errors(source: &str) -> Vec<oxblade::check::Diagnostic> {
    let mut sources = SourceMap::new();
    let file = sources.add("page", source).unwrap();
    let parsed = parse(file, source, &DirectiveTable::new());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let types = TypeRegistry::default();
    Checker::new(&types, &sources, &())
        .check(
            &parsed.template,
            &Scope::from([("keep".into(), oxblade::shape::TypeDesc::Bool)]),
        )
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
        .collect()
}
