#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    check::{Checker, Scope},
    engine::Environment,
    loader::{MemoryLoader, Source},
    shape::TypeRegistry,
    span::SourceMap,
};

#[test]
fn literal_none_and_false_conditions_both_skip_positional_css_entries() {
    let source = "<i @class(['a', None, 'hidden' => false, 'b']) @style(['top: 0', None, 'display: none' => false, 'left: 0'])></i>";
    let env = Environment::builder(MemoryLoader::new()).build();
    let mut sources = SourceMap::new();
    let root = env
        .parse_source(&Source::new("css", source), &mut sources)
        .unwrap();
    assert!(root.errors.is_empty());
    Checker::new(&TypeRegistry::default(), &sources, &())
        .check(&root.template, &Scope::new())
        .assert_clean(&sources);
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        r#"<i class="a b" style="top: 0; left: 0;"></i>"#
    );
}
