# Cookbook

Complete, tested recipes for layouts and components, CSRF forms with validation errors, pagination, Markdown email, class components, custom directives, typed views and policies.

Complete runnable versions of these recipes are compiled and verified in `crates/oxblade/tests/cookbook.rs` and `crates/oxblade-laravel/tests/cookbook.rs` (the mail recipe runs with the `mail` feature).

## Layout, anonymous components and a head stack

Build a reusable page layout with `@yield`, a `@stack('head')` slot for page-specific metadata, and an anonymous component with `@props`, default values and a named slot.

```blade
{{-- layouts/app.blade.html --}}
<!doctype html>
<html>
<head>
    <title>@yield('title', 'Catalog')</title>
    @stack('head')
</head>
<body>@yield('content')</body>
</html>
```

```blade
{{-- components/panel.blade.html --}}
@props(tone: String = 'neutral')
<section {{ attributes.class(['panel', 'panel-' + tone]) }}>
    {{ slot }}
    @if (isset(footer))<footer>{{ footer }}</footer>@endif
</section>
```

```blade
{{-- books.blade.html --}}
@extends('layouts.app')
@section('title', 'Reading list')
@push('head')<meta name="description" content="Curated books">@endpush
@section('content')
<x-panel tone="warm" class="featured">
    <ul>
    @forelse (book in books)
        <li>{{ book.title }} ({{ book.year }})</li>
    @empty
        <li>No books yet.</li>
    @endforelse
    </ul>
    <x-slot:footer>{{ books.len() }} total</x-slot:footer>
</x-panel>
@endsection
```

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};
use serde_json::json;

let env = Environment::builder(
    MemoryLoader::new()
        .view("layouts.app", LAYOUT)
        .view("components.panel", PANEL)
        .view("books", BOOKS),
)
.build();

let html = env.render_json(
    "books",
    &json!({
        "books": [{ "title": "Pride & Prejudice", "year": 1813 }]
    }),
)?;
assert!(html.contains("<meta name=\"description\" content=\"Curated books\">"));
assert!(html.contains("class=\"panel panel-warm featured\""));
assert!(html.contains("<li>Pride &amp; Prejudice (1813)</li>"));
assert!(html.contains("<footer>1 total</footer>"));
```

Because `@extends` renders child sections before the layout body, `@push('head')` populates `@stack('head')` inside `<head>` on the same pass.

## Override nested views with a theme

Register theme directories on the Blade engine built by your service provider:

```rust
use oxblade_laravel::BladeEngine;

let engine = BladeEngine::new()
    .prepend_location("themes/base")
    .prepend_location("themes/active");
```

With `@include('account.summary')` in an app view, Blade first looks for
`themes/active/account/summary.blade.html`, then the same file under `themes/base`, then
under `resources/views`. A theme can override layouts and anonymous components the same way.
Keep the top-level page in `resources/views` and put the overridable pieces in nested templates.
A direct call to the framework's `view("account.summary", ...)` still uses its own finder.

## Form with CSRF, method spoofing, validation errors and `old()`

Render an edit form in Laravel for Rust that emits a session CSRF token, spoofs `PATCH`, displays the first validation error per field and repopulates submitted values after a failed submission.

```blade
{{-- resources/views/profile/edit.blade.html --}}
<form method="POST" action="{{ route('profile.update') }}">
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
</form>
```

```rust
use laravel::{http::Request, view::View};
use serde::Serialize;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("profile.edit")]
struct EditProfile {
    display_name: String,
}

async fn edit(request: Request) -> laravel::Result<View> {
    let page = oxblade_laravel::view(EditProfile {
        display_name: "Reader".into(),
    })?;
    Ok(page.with_input(&request))
}
```

When a POST fails validation and redirects back with flashed `_old_input` and `errors` bags in the session, `old('display_name', ...)` keeps the user's typed text and `@error('display_name')` renders the first message in the `default` error bag. Attach a second bag name (`@error('display_name', 'profile')`) when a page hosts more than one form.

## Paginated list with preserved query filters

Render a Laravel `Paginator` with `@foreach`, display its built-in Bootstrap 5 links and preserve active filter parameters with `.appends(...)`.

```blade
{{-- resources/views/orders/index.blade.html --}}
<ul>
@foreach (order in orders)
    <li>#{{ order.id }} — {{ order.status }}</li>
@endforeach
</ul>
<p>Showing {{ orders.first_item() }} to {{ orders.last_item() }} of {{ orders.total() }}</p>
{{ orders.appends({ status: status_filter }).links('pagination::bootstrap-5') }}
```

```rust
use laravel::view::view;
use laravel_database::pagination::Paginator;
use serde::Serialize;

#[derive(Serialize)]
struct OrderRow {
    id: u64,
    status: &'static str,
}

let paginator = Paginator::new(
    vec![
        OrderRow { id: 101, status: "paid" },
        OrderRow { id: 102, status: "paid" },
    ],
    25,
    2,
    2,
)
.with_path("/orders");

let page = view(
    "orders.index",
    serde_json::json!({
        "orders": paginator,
        "status_filter": "paid",
    }),
);
```

`orders.links('pagination::bootstrap-5')` returns trusted HTML directly, so you echo it with `{{ ... }}` rather than `{!! ... !!}`. To replace the markup across your app, drop a custom template at `resources/views/vendor/pagination/bootstrap-5.blade.html`.

## Transactional Markdown email with HTML and plain-text bodies

Enable the `mail` feature on `oxblade-laravel` and wrap a Blade mail view with `oxblade_laravel::markdown_mail` to render both an inline-CSS HTML body and a stripped plain-text fallback from one template.

```toml
[dependencies]
oxblade-laravel = { version = "0.3", features = ["mail"] }
```

```blade
{{-- resources/views/mail/order-shipped.blade.html --}}
<x-mail::message>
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
</x-mail::message>
```

```rust
use laravel::mail::{Message, render};
use oxblade_laravel::markdown_mail;
use serde::Serialize;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("mail.order-shipped")]
struct OrderShipped {
    order_number: u64,
    tracking: String,
    track_url: String,
}

let view = oxblade_laravel::view(OrderShipped {
    order_number: 4042,
    tracking: "BE-99210".into(),
    track_url: "https://example.test/track/BE-99210".into(),
})?;

let rendered = render(markdown_mail(
    Message::new().subject("Order #4042 shipped"),
    view,
))?;
// rendered.html() contains inline-styled table markup; rendered.text() contains plain text.
```

To override the email stylesheet on a message, attach trusted CSS with `.with_html("__oxblade_mail_theme", laravel::view::Html::raw(css))` on the view before passing it to `markdown_mail`.

## Class component with injected service and exposed method

Combine `#[derive(Deserialize, Shape)]`, `#[inject]`, `#[oxblade::component(...)]`, `#[expose]` and `should_render` to keep formatting logic in Rust while letting templates compose slots and attributes.

```rust
use std::sync::Arc;
use oxblade::{
    Shape,
    attributes::{AttributeBag, AttributeValue},
    engine::Environment,
    loader::MemoryLoader,
};
use serde::Deserialize;

#[derive(Clone, Default)]
struct BrandConfig {
    prefix: &'static str,
}

#[derive(Deserialize, Shape)]
struct StatusBadge {
    label: String,
    #[serde(default)]
    muted: bool,
    #[serde(skip)]
    #[inject]
    brand: Arc<BrandConfig>,
}

#[oxblade::component("status-badge", except = [muted])]
impl StatusBadge {
    fn should_render(&self) -> bool {
        !self.label.is_empty()
    }

    fn with_attributes(&self, attrs: &mut AttributeBag) {
        attrs.offset_set(
            "data-state",
            AttributeValue::Text(if self.muted { "muted" } else { "active" }.into()),
        );
    }

    #[expose]
    fn formatted(&self) -> String {
        format!("{}: {}", self.brand.prefix, self.label)
    }

    fn template() -> &'static str {
        "<span {{ attributes }}>{{ formatted() }}</span>"
    }
}

let env = Environment::builder(MemoryLoader::new())
    .component_service(Arc::new(BrandConfig { prefix: "ENV" }))
    .component(StatusBadge::OXBLADE_COMPONENT)
    .build();

let html = env.render_str(
    r#"<x-status-badge label="production" class="pill" />"#,
    Default::default(),
)?;
assert_eq!(
    html,
    r#"<span class="pill" data-state="active">ENV: production</span>"#
);
```

In a Laravel for Rust app, register the class component and its service inside `BladeEngine::new().extend(|b| b.component(StatusBadge::OXBLADE_COMPONENT).component_service(Arc::new(BrandConfig { prefix: "ENV" })))`.

## Custom inline, conditional and lazy-block directives

Register a formatted inline directive (`directive_fn`), a feature flag conditional (`condition`) and a lazy block (`block_directive_fn_lazy`) that skips evaluating its body when disabled.

```rust
use oxblade::{engine::Environment, extend::Body, loader::MemoryLoader};
use serde_json::json;

let env = Environment::builder(
    MemoryLoader::new().view(
        "billing",
        "@plan('pro')@euro(price)@endplan @memo('skip'){{ missing_var }}@endmemo",
    ),
)
    .directive_fn("euro", |args, out, _| {
        let cents = args.integer(0)?;
        out.escaped(&format!("EUR {}.{:02}", cents / 100, (cents % 100).abs()))
    })?
    .condition("plan", |tier: &str| tier == "pro")?
    .block_directive_fn_lazy("memo", "endmemo", |args, body: Body, out, _| {
        if args.string(0)? == "render" {
            let html = body.render()?;
            out.raw(html.as_str())?;
        }
        Ok(())
    })?
    .build();

let html = env.render_json("billing", &json!({ "price": 4900 }))?;
assert_eq!(html, "EUR 49.00 ");
```

Because `memo` uses `block_directive_fn_lazy`, `missing_var` is never evaluated when the opener argument is `'skip'`. Check `!body.interrupted() && !body.has_deferred_parent()` before caching captured HTML.

## Typed view models and a `blade:check` CI test

Verify every Blade template in your application against its `#[derive(oxblade::View)]` models and registered routes inside `cargo test`, failing CI on typos, missing props or stray `@dd` calls.

```rust
use laravel::{Application, testing::MakesConsoleRequests, view::View};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, routes, view};
use serde::Serialize;

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("dashboard")]
struct Dashboard {
    account: String,
    open_tasks: usize,
}

async fn dashboard() -> laravel::Result<View> {
    view(Dashboard {
        account: "Acme".into(),
        open_tasks: 3,
    })
}

fn blade_engine() -> BladeEngine {
    BladeEngine::new().routes(routes! {
        "dashboard" => dashboard,
    })
}

async fn check_templates(app_root: &std::path::Path) -> laravel::Result<()> {
    let app = Application::configure()
        .for_testing(app_root)
        .with_config(|config, _| {
            config.app.debug = false;
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| blade_engine()));
        })
        .create();

    app.command("blade:check").await.assert_successful();
    oxblade_laravel::check(&app)
        .engine(&blade_engine())
        .run()?
        .assert_clean();
    Ok(())
}
```

The `blade:check` command uses the engine registered by `BladeServiceProvider`. The `check(&app)` builder starts without one, so pass the same engine with `.engine(...)` to check `route()` calls and extensions.

Setting `config.app.debug = false` in your CI check test makes `@dump` and `@dd` fail the build rather than emit warnings.

## Authorize actions in templates with `@auth` and `Abilities`

Evaluate async Laravel policies once in your handler with `Abilities::for_user`, attach the snapshot to your view model and render conditional controls with `@auth`, `@can` and `@cannot`.

```rust
use laravel::{
    auth::{Authorizable, policy},
    url::RouteParam,
};
use oxblade_laravel::Abilities;
use serde::Serialize;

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

// In the async handler:
laravel::view::share("auth_user", serde_json::json!({ "id": member.id }));
let abilities = Abilities::for_user(&member)
    .check("refund", InvoicePolicy::refund, &invoices)
    .await?
    .check("view", InvoicePolicy::view, &invoices)
    .await?
    .finish();
let page = oxblade_laravel::view(InvoicesPage { invoices, abilities })?;
```

Templates read the snapshot from a data field named `abilities`, here a field of the view model. `@auth` reads the user snapshot shared as `auth_user` (rename that field with `BladeEngine::auth_user(field)`); without it, `@auth` renders its `@else` branch. `@can` takes a route key such as `invoice.id`, or the model itself, in which case oxblade reads its `id` field. Choose a different field for one ability with `BladeEngine::ability_key(ability, field)`.

```blade
@auth
    @foreach (invoice in invoices)
        @can('refund', invoice.id)
            <button>Refund {{ invoice.id }}</button>
        @elsecan('view', invoice.id)
            <span>View only {{ invoice.id }}</span>
        @endcan
    @endforeach
@endauth
```

Because policy decisions are evaluated upfront, template rendering stays synchronous and deterministic, and checking an ability for a route key that was never evaluated returns a render error instead of silently returning `false`.

## Next steps

- Review all template directives and expressions in [Templates and expressions](templates-and-expressions.md).
- Explore replay recipes, shared budgets and custom regions in [Extending oxblade](extending.md).
- Diagnose render or checker errors in [Troubleshooting](troubleshooting.md).

## Preflight before running actions

When an island update includes an action, check the saved bound selection before running the action. Call `oxblade_laravel::check_region_selection(&selection)` for a live selection. If you have an authenticated descriptor instead, `remint_region_selection(&descriptor)` does the same compile-only check and gives you a selection to render. Call `oxblade_laravel::warm()` at boot in Laravel’s `booted` callback so the worker can re-mint on its first island request. Log warm-up failures instead of failing boot if the worker can continue without early re-minting. Both use the current trusted catalogue and reject changed source or configuration without invoking the caller or the region.

If the preflight reports a stale selection, the host can return HTTP 419 and ask the client to remount without running the action. This check is not an authorization check or a source lock. Authenticate the mount and authorize the action as usual. A view can still change between preflight and rendering, so `render_region_with_request` remains authoritative and checks again. The preflight does not roll back an action that has already run.
