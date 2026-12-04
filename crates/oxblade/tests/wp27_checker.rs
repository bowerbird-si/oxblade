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
