#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use laravel::{Application, config::Env};
use oxblade_laravel::{RouteArguments, asset, route_is, routes, url};
use serde_json::json;

async fn home() {}
async fn topic() {}
async fn declared() {}
async fn bound() {}
async fn four() {}

#[tokio::test]
async fn aliases_use_framework_encoding_and_only_explicit_model_keys() {
    let aliases = routes! {
        "home" => home,
        "topics.show" => topic { locale, topic: slug },
        "undeclared" => declared,
        "bound" => bound { post: id },
        "four" => four,
    };
    let app = Application::configure()
        .replace_env(Env::from_iter([("APP_URL", "https://example.test:8443")]))
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/", home);
                routes.get("/{locale}/topics/{topic}", topic);
                routes.get("/undeclared/{post}", declared);
                routes.get("/bound/{post:slug}", bound);
                routes.get("/four/{a}/{b}/{c}/{d}", four);
            });
        })
        .create();

    app.scope(async || {
        assert_eq!(url("/about").unwrap(), "https://example.test:8443/about");
        assert_eq!(
            asset("js/app.js", None).unwrap(),
            "https://example.test:8443/js/app.js"
        );
        assert_eq!(
            asset("js/app.js", Some(&|path| format!("/build/{path}?id=xyz"))).unwrap(),
            "/build/js/app.js?id=xyz"
        );
        assert_eq!(
            aliases.route("home", RouteArguments::None, false).unwrap(),
            "/"
        );
        let page = json!({"page": 2});
        assert_eq!(
            aliases
                .route(
                    "home",
                    RouteArguments::Named(page.as_object().unwrap()),
                    false
                )
                .unwrap(),
            "/?page=2"
        );

        let named =
            json!({"topic": {"id": 13, "slug": "one/two"}, "locale": "pt", "tab": "all posts"});
        assert_eq!(
            aliases
                .route(
                    "topics.show",
                    RouteArguments::Named(named.as_object().unwrap()),
                    true
                )
                .unwrap(),
            "https://example.test:8443/pt/topics/one%2Ftwo?tab=all+posts"
        );
        assert_eq!(
            aliases
                .route(
                    "topics.show",
                    RouteArguments::Positional(&[json!("pt"), named["topic"].clone()]),
                    false
                )
                .unwrap(),
            "/pt/topics/one%2Ftwo"
        );
        assert_eq!(
            aliases
                .route("bound", RouteArguments::One(&named["topic"]), false)
                .unwrap(),
            "/bound/one%2Ftwo"
        );
        assert_eq!(
            aliases
                .route(
                    "four",
                    RouteArguments::Positional(&[json!("a"), json!("b"), json!(3), json!("d")]),
                    false
                )
                .unwrap(),
            "/four/a/b/3/d"
        );
        assert!(
            aliases
                .route(
                    "four",
                    RouteArguments::Positional(&[json!(0), json!(1), json!(2), json!(3), json!(4)]),
                    false
                )
                .is_err()
        );
        assert!(
            aliases
                .route("undeclared", RouteArguments::One(&named["topic"]), false)
                .unwrap_err()
                .to_string()
                .contains("declared route key")
        );
        assert!(
            aliases
                .route(
                    "topics.show",
                    RouteArguments::Positional(&[json!("pt"), json!({"id": 13})]),
                    false
                )
                .unwrap_err()
                .to_string()
                .contains("no field 'slug'")
        );
        assert!(
            aliases
                .route("missing", RouteArguments::None, false)
                .is_err()
        );
    })
    .await;
    assert!(aliases.route("home", RouteArguments::None, true).is_err());
}

#[test]
fn route_patterns_match_the_whole_alias_in_order() {
    assert!(route_is(Some("forms.preview.index"), "forms.*.index"));
    assert!(route_is(Some("forms.preview.index"), "forms*preview*index"));
    assert!(route_is(Some("home"), "home"));
    assert!(route_is(Some("home"), "home**"));
    assert!(!route_is(Some("home"), "home*home"));
    assert!(!route_is(
        Some("forms.preview.index"),
        "forms*index*preview"
    ));
    assert!(!route_is(Some("Forms.preview"), "forms.*"));
    assert!(!route_is(None, "*"));
}

#[cfg(feature = "route-named")]
#[tokio::test]
async fn an_optional_named_resolver_runs_only_for_names_without_aliases() {
    let aliases = routes! {"home" => home}.with_named_router(|name, args| {
        assert_eq!(name, "module::home");
        assert!(matches!(args, RouteArguments::None));
        Ok(laravel::url::to("/fallback"))
    });
    let app = Application::configure()
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/", home);
            });
        })
        .create();

    app.scope(async || {
        assert_eq!(
            aliases.route("home", RouteArguments::None, false).unwrap(),
            "/"
        );
        assert_eq!(
            aliases
                .route("module::home", RouteArguments::None, false)
                .unwrap(),
            "/fallback"
        );
    })
    .await;
}
