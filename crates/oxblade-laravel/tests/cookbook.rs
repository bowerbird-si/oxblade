//! Verified Laravel recipes from `docs/cookbook.md`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::{fs, path::Path};

use laravel::{
    Application,
    auth::{Authorizable, policy},
    crypt::{Cipher, Encrypter},
    http::Request,
    testing::{MakesConsoleRequests, MakesHttpRequests},
    url::RouteParam,
    view::{View, view},
};
use laravel_database::pagination::Paginator;
use oxblade_laravel::{Abilities, BladeEngine, BladeServiceProvider, routes};
use serde::Serialize;
use serde_json::json;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("profile.edit")]
struct EditProfile {
    display_name: String,
}

async fn update_profile() -> &'static str {
    "updated"
}

#[tokio::test]
async fn recipe_form_csrf_method_old_and_validation_errors() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/profile/edit.blade.html",
        r#"<form method="POST" action="{{ route('profile.update') }}">
    @csrf
    @method('PATCH')
    <label for="display_name">Display name</label>
    <input
        id="display_name"
        name="display_name"
        value="{{ old('display_name', display_name) }}"
    >
    @error('display_name')
        <p class="error">{{ message }}</p>
    @enderror
    <button type="submit">Save</button>
</form>"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().routes(routes! {
                    "profile.update" => update_profile,
                })
            }));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.patch("/profile", update_profile);
                routes.get("/profile/edit", |request: Request| async move {
                    request
                        .session()?
                        .flash("_old_input", json!({ "display_name": "Updated reader" }));
                    request.session()?.flash(
                        "errors",
                        json!({
                            "default": { "display_name": ["Display name is already taken."] }
                        }),
                    );
                    let page = oxblade_laravel::view(EditProfile {
                        display_name: "Reader".into(),
                    })?;
                    Ok::<_, laravel::Error>(page.with_input(&request))
                });
            });
        })
        .create();

    let response = app.get("/profile/edit").await;
    response
        .assert_ok()
        .assert_see_html(r#"name="_token""#)
        .assert_see_html(r#"name="_method" value="PATCH""#)
        .assert_see_html(r#"value="Updated reader""#)
        .assert_see_html(r#"<p class="error">Display name is already taken.</p>"#);
}

#[derive(Serialize)]
struct OrderRow {
    id: u64,
    status: &'static str,
}

#[tokio::test]
async fn recipe_paginated_list_with_preserved_filters() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/orders/index.blade.html",
        r#"<ul>
@foreach (order in orders)
    <li>#{{ order.id }} — {{ order.status }}</li>
@endforeach
</ul>
<p>Showing {{ orders.first_item() }} to {{ orders.last_item() }} of {{ orders.total() }}</p>
{{ orders.appends({ status: status_filter }).links('pagination::bootstrap-5') }}"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        let paginator = Paginator::new(
            vec![
                OrderRow {
                    id: 101,
                    status: "paid",
                },
                OrderRow {
                    id: 102,
                    status: "paid",
                },
            ],
            25,
            2,
            2,
        )
        .with_path("/orders");

        let rendered = view(
            "orders.index",
            json!({
                "orders": paginator,
                "status_filter": "paid",
            }),
        )
        .render()
        .unwrap();

        let html = rendered.as_str();
        assert!(html.contains("<li>#101 — paid</li>"));
        assert!(html.contains("Showing 3 to 4 of 25"));
        assert!(html.contains("status=paid"));
    })
    .await;
}

#[cfg(feature = "mail")]
#[tokio::test]
async fn recipe_markdown_email_html_and_text() {
    use laravel::mail::{Message, render};
    use oxblade_laravel::markdown_mail;

    #[derive(Serialize, oxblade::Shape, oxblade::View)]
    #[view("mail.order-shipped")]
    struct OrderShipped {
        order_number: u64,
        tracking: String,
        track_url: String,
    }

    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/mail/order-shipped.blade.html",
        r#"<x-mail::message>
# Order #{{ order_number }} shipped

Your parcel is on its way.

<x-mail::panel>
Tracking code: **{{ tracking }}**
</x-mail::panel>

<x-mail::button :url="track_url">
Track package
</x-mail::button>

<x-slot:subcopy>
If the button does not open, copy this link: {{ track_url }}
</x-slot:subcopy>
</x-mail::message>"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.app.name = "Acme Store".into();
        })
        .with_env("APP_URL", "https://example.test")
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();

    app.scope(async || {
        let mail_view = oxblade_laravel::view(OrderShipped {
            order_number: 4042,
            tracking: "BE-99210".into(),
            track_url: "https://example.test/track/BE-99210".into(),
        })
        .unwrap();

        let rendered = render(markdown_mail(
            Message::new().subject("Order #4042 shipped"),
            mail_view,
        ))
        .unwrap();

        let html = rendered.html().unwrap();
        let text = rendered.text().unwrap();
        assert!(html.contains("Order #4042 shipped"));
        assert!(html.contains("BE-99210"));
        assert!(html.contains("https://example.test/track/BE-99210"));
        assert!(text.contains("Order #4042 shipped"));
        assert!(text.contains("BE-99210"));
    })
    .await;
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("dashboard")]
struct Dashboard {
    account: String,
    open_tasks: usize,
}

async fn dashboard() -> laravel::Result<View> {
    oxblade_laravel::view(Dashboard {
        account: "Acme".into(),
        open_tasks: 3,
    })
}

fn blade_engine() -> BladeEngine {
    BladeEngine::new().routes(routes! {
        "dashboard" => dashboard,
    })
}

#[tokio::test]
async fn recipe_typed_view_and_blade_check() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/dashboard.blade.html",
        "<h1>{{ account }}</h1><p>{{ open_tasks }} open tasks</p>",
    );
    // Every `#[derive(oxblade::View)]` model linked in this test binary is discovered by `blade:check`.
    write(
        root.path(),
        "resources/views/profile/edit.blade.html",
        "<input name=\"display_name\" value=\"{{ old('display_name', display_name) }}\">",
    );
    write(
        root.path(),
        "resources/views/invoices/index.blade.html",
        "@foreach (invoice in invoices){{ invoice.id }} {{ invoice.owner_id }}@endforeach{{ abilities.len() }}",
    );
    #[cfg(feature = "mail")]
    write(
        root.path(),
        "resources/views/mail/order-shipped.blade.html",
        "<p>{{ order_number }} {{ tracking }} {{ track_url }}</p>",
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.app.debug = false;
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| blade_engine()));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/dashboard", dashboard);
            });
        })
        .create();

    app.command("blade:check").await.assert_successful();
    oxblade_laravel::check(&app)
        .engine(&blade_engine())
        .run()
        .unwrap()
        .assert_clean();
    app.get("/dashboard")
        .await
        .assert_ok()
        .assert_see_html("<h1>Acme</h1><p>3 open tasks</p>");
}

struct Member {
    id: u32,
    admin: bool,
}
impl Authorizable for Member {}

#[derive(Serialize, oxblade::Shape)]
struct Invoice {
    id: String,
    owner_id: u32,
}
impl RouteParam for Invoice {
    fn to_route_param(&self) -> String {
        self.id.clone()
    }
}

struct InvoicePolicy;

#[policy]
impl InvoicePolicy {
    fn before(user: &Member) -> Option<bool> {
        user.admin.then_some(true)
    }

    pub fn refund(user: &Member, invoice: &Invoice) -> bool {
        user.id == invoice.owner_id
    }

    pub fn view(_: &Member, _: &Invoice) -> bool {
        true
    }
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("invoices.index")]
struct InvoicesPage {
    invoices: Vec<Invoice>,
    abilities: Abilities,
}

#[tokio::test]
async fn recipe_auth_and_abilities_policy_snapshot() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/invoices/index.blade.html",
        r#"@auth
@foreach (invoice in invoices)
    @can('refund', invoice.id)
        <button>Refund {{ invoice.id }}</button>
    @elsecan('view', invoice.id)
        <span>View only {{ invoice.id }}</span>
    @endcan
@endforeach
@endauth"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/invoices", || async {
                    laravel::view::share("auth_user", json!({ "id": 7 }));
                    let member = Member {
                        id: 7,
                        admin: false,
                    };
                    let invoices = vec![
                        Invoice {
                            id: "inv-1".into(),
                            owner_id: 7,
                        },
                        Invoice {
                            id: "inv-2".into(),
                            owner_id: 99,
                        },
                    ];
                    let abilities = Abilities::for_user(&member)
                        .check("refund", InvoicePolicy::refund, &invoices)
                        .await?
                        .check("view", InvoicePolicy::view, &invoices)
                        .await?
                        .finish();
                    oxblade_laravel::view(InvoicesPage {
                        invoices,
                        abilities,
                    })
                });
            });
        })
        .create();

    app.get("/invoices")
        .await
        .assert_ok()
        .assert_see_html("<button>Refund inv-1</button>")
        .assert_see_html("<span>View only inv-2</span>");
}

#[tokio::test]
async fn ability_subject_model_and_auth_without_user_snapshot() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/invoices/summary.blade.html",
        r#"@auth<p>Signed in</p>@else<p>Sign in</p>@endauth
@foreach (invoice in invoices)
@can('view', invoice)<i>{{ invoice.id }}</i>@endcan
@endforeach"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/summary", || async {
                    let member = Member {
                        id: 7,
                        admin: false,
                    };
                    let invoices = vec![Invoice {
                        id: "inv-1".into(),
                        owner_id: 99,
                    }];
                    let abilities = Abilities::for_user(&member)
                        .check("view", InvoicePolicy::view, &invoices)
                        .await?
                        .finish();
                    Ok::<_, laravel::Error>(view(
                        "invoices.summary",
                        json!({ "invoices": invoices, "abilities": abilities }),
                    ))
                });
            });
        })
        .create();

    app.get("/summary")
        .await
        .assert_ok()
        .assert_see_html("<p>Sign in</p>")
        .assert_see_html("<i>inv-1</i>");
}

struct AppVersion(&'static str);

async fn posts_index() -> &'static str {
    "index"
}

async fn posts_store() -> &'static str {
    "stored"
}

async fn posts_update() -> &'static str {
    "updated"
}

#[tokio::test]
async fn forms_guide_provider_checkbox_csrf_and_inject() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/posts/edit.blade.html",
        r#"@inject(version: AppVersion)
<footer>{{ version }}|{{ config('app.laravel_cloud') }}</footer>
<form method="POST" action="{{ route('posts.update', { id: post.id }, false) }}">
    @csrf
    @method('PATCH')

    <label for="title">Title</label>
    <input
        id="title"
        name="title"
        value="{{ old('title', post.title) }}"
        @class(['input', 'input-error' => error('title').is_some()])
        @required(true)
    >
    @error('title')
        <p class="error">{{ message }}</p>
    @enderror

    <label>
        <input type="checkbox" name="published" @checked(php::boolval(old('published', post.published)))>
        Published
    </label>

    <button type="submit">Save</button>
</form>"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_services(|services| {
            services.instance(AppVersion("1.4.0"));
        })
        .with_providers(|providers| {
            providers.add(
                BladeServiceProvider::new(|services| {
                    BladeEngine::new()
                        .routes(routes! {
                            "posts.index" => posts_index,
                            "posts.store" => posts_store,
                            "posts.update" => posts_update,
                        })
                        .asset_resolver(|path| format!("/assets/{path}"))
                        .allow_config("app.laravel_cloud", |config| {
                            config.app.laravel_cloud.into()
                        })
                        .inject(services, "AppVersion", |version: &AppVersion| version.0)
                })
                .inject::<AppVersion>("AppVersion"),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/posts", posts_index);
                routes.post("/posts", posts_store);
                routes.patch("/posts/{id}", posts_update);
                routes.get("/posts/{id}/edit", |request: Request| async move {
                    request.session()?.flash(
                        "_old_input",
                        json!({ "title": "Edited title", "published": "on" }),
                    );
                    request.session()?.flash(
                        "errors",
                        json!({ "default": { "title": ["The title is too short."] } }),
                    );
                    let page = view(
                        "posts.edit",
                        json!({ "post": { "id": 1, "title": "Draft", "published": false } }),
                    );
                    Ok::<_, laravel::Error>(page.with_input(&request))
                });
            });
        })
        .create();

    app.get("/posts/1/edit")
        .await
        .assert_ok()
        .assert_see_html("<footer>1.4.0|false</footer>")
        .assert_see_html(r#"action="/posts/1""#)
        .assert_see_html(r#"autocomplete="off""#)
        .assert_see_html(r#"value="Edited title""#)
        .assert_see_html(r#"class="input input-error""#)
        .assert_see_html(r#"name="published" checked"#)
        .assert_see_html(r#"<p class="error">The title is too short.</p>"#);
}
