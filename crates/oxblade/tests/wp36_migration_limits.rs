//! Bound intermediate results of PHP helpers used by migrated templates.
#![allow(clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
};

#[test]
fn php_helpers_respect_render_limits() {
    for source in [
        "@let(a = php::array_fill(0, 1000000000, 'x'))",
        "@let(a = php::array_fill(0, 6, 'abcd'))",
        r#"@let(a = php::json_decode('[[[1]]]'))"#,
        r#"@let(a = php::json_decode('[0,0,0,0,0,0,0,0,0]'))"#,
        r#"@let(a = php::preg_match('/a/', 'abcdefghijklmnopqrstuvwxyz'))"#,
    ] {
        let mut views = MemoryLoader::new();
        views.insert("test", source);
        let env = Environment::builder(views)
            .options(Options {
                limits: Limits {
                    depth: 2,
                    output: 20,
                    expansion: 8,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
        let error = env.render("test", Default::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{source}: {error}");
    }
}
