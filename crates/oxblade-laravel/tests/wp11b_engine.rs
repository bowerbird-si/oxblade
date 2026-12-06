#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{fs, path::Path};

use laravel::{
    Application,
    auth::{Authorizable, policy},
    crypt::{Cipher, Encrypter},
    http::Request,
    testing::{MakesConsoleRequests, MakesHttpRequests},
    view::{Html, TemplateError, view},
};
use laravel_database::pagination::Paginator;
use oxblade_laravel::{Abilities, BladeEngine, BladeServiceProvider, routes, share_route_alias};
use serde::Serialize;
use serde_json::json;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

struct Greeting(&'static str);

struct Member;
impl Authorizable for Member {}

struct EditPolicy;
#[policy]
impl EditPolicy {
    pub fn edit(_: &Member, item: &i64) -> bool {
        *item == 12
    }

    pub fn delete(_: &Member, _: &i64) -> bool {
        false
    }
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("page")]
struct Page {
    post: Post,
    abilities: Abilities,
    pagination: serde_json::Value,
}

#[derive(Serialize, oxblade::Shape)]
struct Post {
    id: i64,
    body: oxblade::Html,
}

async fn destination() -> &'static str {
    "ok"
}

async fn home() -> &'static str {
    "home"
}

#[tokio::test]
async fn request_helpers_components_pagination_fragments_and_trust() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/page.html",
        "<p>MiniJinja {{ value }}</p>",
    );
    write(
        root.path(),
        "resources/views/components/panel.blade.html",
        "<article>{{ slot }}</article>",
    );
    write(
        root.path(),
        "resources/views/page.blade.html",
        r#"
@inject(greeting: Greeting)
<h1>{{ greeting }}</h1>
@fragment('main')
<x-panel>
<a href="{{ route('go', None, false) }}">{{ config('app.name') }}</a>
<a href="{{ route('home') }}" data-relative="{{ route('home', None, false) }}">Home</a>
<b>{{ asset('app.css') }}|{{ route_is('forms.*') }}|{{ csp_nonce() }}|{{ now().year }}</b>
<form>@csrf @method('DELETE')<input value="{{ old('name') }}:{{ old('cart.items.0') }}"></form>
@error('email', 'login')<em>{{ message }}</em>@enderror
<i>{{ errors.first('email') }}</i>
@auth('staff')<b>staff</b>@endauth
@guest('anon')<b>guest</b>@endguest
@can('edit', post)<b>edit</b>@endcan
@canany(['delete', 'edit'], post)<b>either</b>@endcanany
@cannot('delete', post)<b>cannot delete</b>@endcannot
@feature('compact_nav')<b>menu</b>@endfeature
@env('staging')<b>staging</b>@endenv
@production<b>wrong environment</b>@endproduction
@session('status')<b>{{ value }}</b>@endsession
@context('tenant')<b>{{ value }}</b>@endcontext
@context('private')<b>hidden leaked</b>@endcontext
<aside>{!! post.body !!} {!! snippet !!}</aside>
@foreach (item in pagination)<p>{{ item }}</p>@endforeach
{{ pagination.links() }}
</x-panel>
@endfragment
"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_env("APP_ENV", "staging")
        .with_config(|config, _| {
            config.app.name = "Oxblade".to_string();
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_services(|services| {
            services.instance(Greeting("view service"));
        })
        .with_providers(|providers| {
            providers.add(
                BladeServiceProvider::new(|services| {
                    BladeEngine::new()
                        .routes(routes! { "go" => destination, "home" => home })
                        .asset_resolver(|path| format!("/hashed/{path}"))
                        .inject(services, "Greeting", |service: &Greeting| service.0)
                })
                .inject::<Greeting>("Greeting"),
            );
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/go", destination);
                routes.get("/", home);
                routes.get("/jinja", || async {
                    view("page.html", json!({"value": "<x>"}))
                });
            });
            routing.web(|routes| {
                routes.post("/form", |request: Request| async move {
                    laravel::view::share("auth_user", json!({"staff": {"id": 1}, "anon": null}));
                    laravel::view::share("features", json!({"compact_nav": true}));
                    laravel::context::add("tenant", "tenant context");
                    laravel::context::add_hidden("private", "untouchable");
                    share_route_alias("forms.entry");
                    laravel::view::use_csp_nonce("view-nonce");
                    request
                        .session()?
                        .flash("_old_input", json!({"cart": {"items": ["flashed"]}}));
                    request.session()?.flash(
                        "errors",
                        json!({
                            "default": {"email": ["Required"]},
                            "login": {"email": ["Invalid address"]},
                        }),
                    );
                    let abilities = Abilities::for_user(&Member)
                        .check("edit", EditPolicy::edit, &[12])
                        .await?
                        .check("delete", EditPolicy::delete, &[12])
                        .await?
                        .finish();
                    let page = oxblade_laravel::view(Page {
                        post: Post {
                            id: 12,
                            body: oxblade::Html::new("<strong>trusted</strong>"),
                        },
                        abilities,
                        pagination: serde_json::to_value(
                            Paginator::new(vec!["Porto", "Lisbon"], 8, 2, 2).with_path("/places"),
                        )
                        .unwrap(),
                    })?;
                    Ok::<_, laravel::Error>(
                        page.with_input(&request)
                            .with_html("snippet", Html::raw("<span>markup</span>"))
                            .fragment("main"),
                    )
                });
            });
        })
        .create();

    app.get("/jinja")
        .await
        .assert_ok()
        .assert_see_html("<p>MiniJinja &lt;x&gt;</p>");
    app.travel_to(
        "2032-04-04T10:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    let response = app
        .post("/form")
        .with_session(json!({"status": "saved"}))
        .form(json!({"name": "J&J"}))
        .await;
    response.assert_ok();
    for html in [
        "<article>",
        "<a href=\"/go\">Oxblade</a>",
        "<a href=\"http://localhost\" data-relative=\"/\">Home</a>",
        "<b>/hashed/app.css|true|view-nonce|2032</b>",
        "name=\"_token\"",
        "name=\"_method\" value=\"DELETE\"",
        "value=\"J&amp;J:flashed\"",
        "<em>Invalid address</em>",
        "<i>Required</i>",
        "<b>staff</b>",
        "<b>guest</b>",
        "<b>edit</b>",
        "<b>either</b>",
        "<b>cannot delete</b>",
        "<b>menu</b>",
        "<b>staging</b>",
        "<b>saved</b>",
        "<b>tenant context</b>",
        "<strong>trusted</strong> <span>markup</span>",
        "<p>Porto</p><p>Lisbon</p>",
        "href=\"/places?page=3\"",
    ] {
        response.assert_see_html(html);
    }
    response
        .assert_dont_see("view service")
        .assert_dont_see("hidden leaked")
        .assert_dont_see("wrong environment");
}

#[tokio::test]
async fn cached_views_are_per_finder_and_debug_reloads_an_override_and_its_contents() {
    let root = tempfile::tempdir().unwrap();
    let package = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/home.blade.html",
        "<x-package::badge />",
    );
    write(package.path(), "badge.blade.html", "package");
    let engine = std::sync::Arc::new(BladeEngine::new());
    let app = |debug| {
        Application::configure()
            .for_testing(root.path())
            .with_config(move |config, _| {
                config.app.debug = debug;
            })
            .with_views({
                let engine = engine.clone();
                let package = package.path().to_owned();
                move |views, _| {
                    views
                        .engine("blade.html", engine)
                        .namespace("package", package);
                }
            })
            .create()
    };

    let prod = app(false);
    assert_eq!(render(&prod, "home").await, "package");
    write(
        root.path(),
        "resources/views/vendor/package/badge.blade.html",
        "one",
    );
    assert_eq!(render(&prod, "home").await, "package");
    drop(prod);
    let next = app(false);
    assert_eq!(render(&next, "home").await, "one");
    drop(next);

    let debug = app(true);
    assert_eq!(render(&debug, "home").await, "one");
    write(
        root.path(),
        "resources/views/vendor/package/badge.blade.html",
        "two",
    );
    assert_eq!(render(&debug, "home").await, "two");
    fs::remove_file(
        root.path()
            .join("resources/views/vendor/package/badge.blade.html"),
    )
    .unwrap();
    assert_eq!(render(&debug, "home").await, "package");
}

async fn render(app: &Application, name: &str) -> String {
    app.scope(async || view(name, ()).render().unwrap().into_string())
        .await
}

#[tokio::test]
async fn config_helper_rejects_keys_outside_the_allowlist() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/home.blade.html",
        "settings\n{{ config(key) }}",
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    let lookup_key = "private key
"
    .repeat(4_000);
    let result = app
        .scope(async || view("home", json!({"key": lookup_key})).render())
        .await;
    let Err(error) = result else {
        panic!("config must reject a private key");
    };
    let error = error.downcast_ref::<TemplateError>().unwrap();
    assert!(error.to_string().contains("config key is not allowed"));
    assert!(!format!("{error:?}").contains("private key"));
    assert_eq!(error.line_number(), Some(2));
}

#[tokio::test]
async fn template_errors_locate_a_nested_view_and_console_compiles_without_rendering() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/home.blade.html",
        "@include('child')",
    );
    write(
        root.path(),
        "resources/views/child.blade.html",
        "child\n{{ missing }}",
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    let error = app
        .scope(async || view("home", ()).render().unwrap_err())
        .await;
    let error = error.downcast_ref::<TemplateError>().unwrap();
    assert!(error.path().ends_with("child.blade.html"));
    assert_eq!(error.line_number(), Some(2));
    app.command("blade:check").await.assert_failed();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "{{ post.id }}",
    );
    app.command("blade:cache").await.assert_successful();
    oxblade_laravel::check(&app).run().unwrap().assert_clean();
    app.command("blade:check").await.assert_successful();
    write(
        root.path(),
        "resources/views/page.blade.html",
        "{{ post.typo }}",
    );
    assert!(!oxblade_laravel::check(&app).run().unwrap().is_clean());
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn a_markdown_mailable_uses_both_component_formats_and_plain_templates_stay_plain() {
    use laravel::mail::{self, Message};
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/receipt.blade.html",
        r#"<x-mail::message>
# Receipt

{{ title }}

<x-mail::button url="https://example.test/receipt">
Open receipt
</x-mail::button>
</x-mail::message>"#,
    );
    write(
        root.path(),
        "resources/views/text.blade.html",
        "{{ title }}",
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_views(|views, _| {
            views.engine("blade.html", BladeEngine::new());
        })
        .create();
    app.scope(async || {
        let data = json!({"title": "Q&A <safe>"});
        let mail = mail::render(oxblade_laravel::markdown_mail(
            Message::new(),
            view("receipt", &data),
        ))
        .unwrap();
        let html = mail.html().unwrap();
        assert!(html.contains("<h1"));
        assert!(html.contains("Q&amp;A &lt;safe&gt;"));
        assert!(html.contains("style=\""));
        let text = mail.text().unwrap();
        assert!(text.contains("Q&A <safe>"));
        assert!(text.contains("Open receipt"));
        assert!(text.contains("https://example.test/receipt"));
        assert!(!text.contains("<table"));
        let plain = mail::render(Message::new().text(view("text", data))).unwrap();
        assert_eq!(plain.text(), Some("Q&A <safe>"));
    })
    .await;
}

async fn city_show() -> &'static str {
    "city"
}

#[tokio::test]
async fn both_pagination_cases_match_the_php_oracle() {
    const DIRECTIVE: &str = "../../../conformance/cases/directives/paginated-links/";
    const EXAMPLE: &str = "../../../conformance/cases/examples/m02-pagination/";
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/directive.blade.html",
        include_str!("../../../conformance/cases/directives/paginated-links/template.blade.html"),
    );
    write(
        root.path(),
        "resources/views/pagination.blade.html",
        include_str!(
            "../../../conformance/cases/directives/paginated-links/views/pagination.blade.html"
        ),
    );
    write(
        root.path(),
        "resources/views/example.blade.html",
        include_str!("../../../conformance/cases/examples/m02-pagination/template.blade.html"),
    );
    let app = Application::configure()
        .for_testing(root.path())
        .with_env("APP_URL", "https://example.test")
        .with_views(|views, _| {
            views.engine(
                "blade.html",
                BladeEngine::new().routes(routes! {
                    "places.show" => city_show { country, city },
                }),
            );
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/places/{country}/{city}", city_show);
            });
        })
        .create();
    app.scope(async || {
        let cities = Paginator::new(vec!["Porto", "Lisbon"], 8, 2, 2)
            .with_path("https://example.test/places");
        let directive = view("directive", json!({"cities": cities}))
            .render()
            .unwrap();
        assert_eq!(
            directive.as_str(),
            include_str!("../../../conformance/cases/directives/paginated-links/expected.html"),
            "{DIRECTIVE}"
        );
        let cities = Paginator::new(vec![json!({"name": "Porto", "slug": "porto"})], 1, 15, 1)
            .with_path("https://example.test/places");
        let example = view("example", json!({"cities": cities})).render().unwrap();
        assert_eq!(
            example.as_str(),
            include_str!("../../../conformance/cases/examples/m02-pagination/expected.html"),
            "{EXAMPLE}"
        );
    })
    .await;
}

#[test]
fn adapter_projections_bound_data_before_conversion() {
    use std::error::Error as _;

    use oxblade::{
        engine::{Limits, Options},
        error::ErrorKind,
    };
    use serde_json::Value as Json;

    #[derive(Serialize)]
    #[serde(transparent)]
    struct Projection(Json);

    impl Projection {
        fn new(depth: usize) -> Self {
            Self((0..depth).fold(Json::Bool(true), |child, _| Json::Array(vec![child])))
        }
    }

    impl Drop for Projection {
        fn drop(&mut self) {
            let mut value = std::mem::take(&mut self.0);
            while let Json::Array(mut values) = value {
                value = values.pop().unwrap();
            }
        }
    }

    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let root = tempfile::tempdir().unwrap();
            write(
                root.path(),
                "resources/views/page.blade.html",
                "@inject(data: Projection)@json(data)",
            );
            write(
                root.path(),
                "resources/views/config-depth.blade.html",
                "@json(config('test.nested'))",
            );
            for depth in [100, 100_000] {
                let app = Application::configure()
                    .for_testing(root.path())
                    .with_services(move |services| {
                        services.instance(depth);
                    })
                    .with_providers(move |providers| {
                        providers.add(
                            BladeServiceProvider::new(move |services| {
                                BladeEngine::new()
                                    .options(Options {
                                        limits: Limits {
                                            depth: 128,
                                            ..Limits::default()
                                        },
                                        ..Options::default()
                                    })
                                    .inject(services, "Projection", |depth: &usize| {
                                        Projection::new(*depth)
                                    })
                                    .allow_config("test.nested", move |_| {
                                        std::mem::take(&mut Projection::new(depth).0)
                                    })
                            })
                            .inject::<usize>("Projection"),
                        );
                    })
                    .create();
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                for (name, message) in [
                    ("config-depth", "adapter JSON data depth limit exceeded"),
                    ("page", "view JSON data depth limit exceeded"),
                ] {
                    let result = runtime.block_on(app.scope(async || view(name, ()).render()));
                    if depth == 100 {
                        assert_eq!(
                            result.unwrap().as_str(),
                            Projection::new(depth).0.to_string(),
                            "{name}"
                        );
                    } else {
                        let error = result.unwrap_err();
                        let template = error.downcast_ref::<TemplateError>().unwrap();
                        let engine = template
                            .source()
                            .unwrap()
                            .downcast_ref::<oxblade::error::Error>()
                            .unwrap();
                        assert_eq!(engine.kind, ErrorKind::Limit, "{name}");
                        assert_eq!(
                            engine.limit_kind(),
                            Some(oxblade::error::LimitKind::NestingDepth),
                            "{name}"
                        );
                        assert!(engine.message.starts_with(message), "{name}: {engine:?}");
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
