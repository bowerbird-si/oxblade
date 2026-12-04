#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use laravel::Application;
use laravel::config::Env;
use laravel::crypt::{Cipher, Encrypter};
use laravel::http::Request;
use laravel::mail::{self, Message};
use laravel::testing::MakesHttpRequests;
use laravel::view::{Engine, Html, Template, view};
use oxblade_laravel::{
    BladeServiceProvider, InjectedServices, RequestFacts, method_field, share_route_alias,
};
use serde_json::{Value, json};

struct Greeting(&'static str);

struct FactsProbe(InjectedServices);

impl Engine for FactsProbe {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let facts = RequestFacts::new(template);
        assert_eq!(template.source()?.trim(), "fixture");
        assert_eq!(facts.environment(), "staging");
        assert!(!facts.production());
        assert_eq!(self.0.get::<Greeting>("greeting")?.0, "Hi");
        assert!(self.0.get::<String>("greeting").is_err());
        assert!(self.0.get::<Greeting>("missing").is_err());

        if facts.session("status").is_none() {
            assert!(facts.csrf_token().is_err());
            assert!(facts.csrf_field().is_err());
            assert_eq!(facts.old("name"), None);
            return Ok(Html::raw("sessionless"));
        }

        assert_eq!(facts.session("status"), Some(json!("Saved")));
        assert_eq!(facts.old("name"), Some(json!("submitted")));
        assert_eq!(facts.old("cart.items.0"), Some(json!("flashed")));
        assert_eq!(facts.old("missing"), None);
        assert_eq!(facts.error("email", None), Some("Required"));
        assert_eq!(facts.error("email", Some("login")), Some("Invalid email"));
        assert_eq!(facts.error("email", Some("unknown")), None);
        assert_eq!(facts.context("tenant"), Some(json!("test")));
        assert_eq!(facts.context("private"), None);
        assert!(facts.authenticated(None, None));
        assert!(facts.authenticated(Some("guards"), Some("admin")));
        assert!(!facts.authenticated(Some("guards"), Some("guest")));
        assert!(facts.feature("compact_nav"));
        assert!(!facts.feature("missing"));
        assert!(facts.route_is("forms.*"));
        assert!(!facts.route_is("users.*"));
        assert!(!facts.csrf_token()?.is_empty());
        assert_eq!(
            method_field("DELETE").as_str(),
            r#"<input type="hidden" name="_method" value="DELETE">"#
        );

        Ok(Html::raw(facts.csrf_field()?.as_str()))
    }
}

#[tokio::test]
async fn provider_and_facts_use_framework_boot_and_request_state() {
    let app = Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "staging")]))
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_services(|services| {
            services.instance(Greeting("Hi"));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(FactsProbe).inject::<Greeting>("greeting"));
        })
        .with_views(|views, _| {
            views.namespace("probe", laravel::embed!("tests/wp11_views"));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.post("/form", |request: Request| async move {
                    share_route_alias("forms.entry");
                    laravel::view::share("auth_user", json!({"id": 1}));
                    laravel::view::share("guards", json!({"admin": {"id": 1}, "guest": null}));
                    laravel::view::share("features", json!({"compact_nav": true}));
                    laravel::context::add("tenant", "test");
                    laravel::context::add_hidden("private", "secret");
                    request.session()?.flash(
                        "_old_input",
                        json!({"name": "previous", "cart": {"items": ["flashed"]}}),
                    );
                    request.session()?.flash(
                        "errors",
                        json!({
                            "default": {"email": ["Required", "Another error"]},
                            "login": {"email": ["Invalid email"]},
                        }),
                    );
                    assert!(!request.session()?.token().is_empty());
                    let mail = mail::render(Message::new().html(view("probe::page", ())))?;
                    assert_eq!(mail.html(), Some("sessionless"));
                    Ok::<_, laravel::Error>(view("probe::page", ()).with_input(&request))
                });
            });
            routing.routes(|routes| {
                routes.get("/sessionless", || async {
                    view("probe::page.blade.html", Value::Null)
                });
            });
        })
        .create();

    app.get("/sessionless")
        .await
        .assert_ok()
        .assert_see("sessionless");
    app.post("/form")
        .with_session(json!({"status": "Saved"}))
        .form(json!({"name": "submitted"}))
        .await
        .assert_ok()
        .assert_see_html(r#"<input type="hidden" name="_token" value=""#);
}
