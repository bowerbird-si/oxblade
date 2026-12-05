#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    ast::Template,
    attributes::is_numeric_css_key,
    check::{Checker, ComponentDefinition, Resolver, Scope},
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::TypeRegistry,
    span::SourceMap,
};

struct CssComponent(Template);

impl Resolver for CssComponent {
    fn include(&self, _: &str) -> Option<&Template> {
        None
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        (name == "css").then_some(ComponentDefinition {
            template: Some(&self.0),
            ..Default::default()
        })
    }
}

#[test]
fn css_key_grammar_is_ascii_decimal_and_range_independent() {
    for key in [
        "0",
        "00",
        "-1",
        "1e3",
        " +.5E-2 ",
        "\u{b}\u{c}\n\r\t1.",
        "1e9999",
    ] {
        assert!(is_numeric_css_key(key), "{key:?}");
    }
    assert!(is_numeric_css_key(&"9".repeat(2048)));
    assert!(is_numeric_css_key(&format!("1e{}", "9".repeat(2048))));
    for key in [
        "", "+", ".", "1e+", "1 0", "١", "１", "0x10", "0b01", "NaN", "INF", "1\0", "\u{a0}1",
    ] {
        assert!(!is_numeric_css_key(key), "{key:?}");
    }
}

#[test]
fn checker_and_renderer_agree_on_numeric_css_keys_and_named_conditions() {
    let source = include_str!("../../../conformance/cases/wp44/bag-keys/template.blade.html");
    let view =
        include_str!("../../../conformance/cases/wp44/bag-keys/views/components/css.blade.html");
    let expected = include_str!("../../../conformance/cases/wp44/bag-keys/expected.html");
    let env = Environment::builder(MemoryLoader::new().view("components.css", view)).build();
    let mut sources = SourceMap::new();
    let registry = TypeRegistry::default();
    let parsed = |name, source, sources: &mut SourceMap| {
        env.parse_source(&Source::new(name, source), sources)
            .unwrap()
            .template
    };
    let resolver = CssComponent(parsed("components.css", view, &mut sources));
    for (template, expected) in [
        (source, expected),
        (
            "@let(k = '1e3')@class({ [k]: 'dynamic' })",
            "class=\"dynamic\"",
        ),
        ("@class({ [' +.5E-2 ']: true, '١': true })", "class=\"1 ١\""),
        (
            "@style({ '0': true, '1e3': 'top: 0', '١': true })",
            "style=\"1; top: 0; ١;\"",
        ),
        ("@class({ '00': '<&' })", "class=\"&lt;&amp;\""),
    ] {
        let root = parsed("page", template, &mut sources);
        Checker::new(&registry, &sources, &resolver)
            .check(&root, &Scope::new())
            .assert_clean(&sources);
        assert_eq!(
            env.render_str(template, Default::default()).unwrap(),
            expected
        );
    }
    let invalid = "@class({ '١': 'not-bool' })";
    let root = parsed("invalid", invalid, &mut sources);
    assert!(
        !Checker::new(&registry, &sources, &resolver)
            .check(&root, &Scope::new())
            .is_clean()
    );
    assert!(env.render_str(invalid, Default::default()).is_err());
}
