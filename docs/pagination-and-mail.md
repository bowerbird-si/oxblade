# Pagination and Markdown mail

Render Laravel pagination links with built-in Tailwind and Bootstrap views, and render dual HTML and plain-text Markdown emails with `oxblade-mail`.

## Pagination in Laravel for Rust

Pass a `laravel_database::pagination::Paginator` (or its serialized JSON shape) in your view model or view data:

```rust
use laravel_database::pagination::Paginator;
use serde_json::json;

let paginator = Paginator::new(items, total, per_page, current_page).with_path("/posts");
let page = laravel::view::view("posts.index", json!({
    "posts": serde_json::to_value(paginator)?,
}));
```

In your Blade template, iterate directly over the paginator and print its links:

```blade
<ul>
    @forelse (post in posts)
        <li>{{ post.title }}</li>
    @empty
        <li>No posts found.</li>
    @endforelse
</ul>

{{ posts.appends({ sort: current_sort }).fragment('results').links() }}
```

`posts.links()` returns trusted HTML, so render it with `{{ }}` (not `{!! !!}`). Inside a marked response (see [Extending oxblade](extending.md#structural-markers-slots-and-attribute-bag-methods)), `posts.links()` returns a `Value::marked_html` carrier so structural markers inside pagination views survive morphing while clean renders remain marker-free.

### Stock pagination views

Length-aware paginators default to `pagination::tailwind`; simple and cursor paginators default to `pagination::simple-tailwind`. Pass a view name (and optional extra data map) to switch styles:

```blade
{{ posts.links('pagination::bootstrap-5') }}
{{ posts.on_each_side(2).links('pagination::tailwind', { aria_label: 'Articles' }) }}
```

| View name | Style |
| --- | --- |
| `pagination::tailwind` / `pagination::simple-tailwind` | Tailwind CSS (default) |
| `pagination::bootstrap-5` / `pagination::simple-bootstrap-5` | Bootstrap 5 |
| `pagination::bootstrap-4` / `pagination::simple-bootstrap-4` | Bootstrap 4 |
| `pagination::default` (`bootstrap-3`) / `pagination::simple-default` (`simple-bootstrap-3`) | Bootstrap 3 |
| `pagination::semantic-ui` | Semantic UI |

Override any stock view by placing your own template at `resources/views/vendor/pagination/<name>.blade.html`.

### Paginator methods in templates

Templates can read `items()`, `count()` / `len()`, `total()`, `per_page()`, `current_page()`, `last_page()`, `first_item()`, `last_item()`, `has_pages()`, `has_more_pages()`, `on_first_page()`, `on_last_page()`, `previous_page_url()`, `next_page_url()`, `url(page)`, `get_url_range(start, end)`, `fragment(name)`, `appends(map)`, `on_each_side(n)` and `links([view[, data]])`. Inside custom pagination views, length-aware paginators also receive `elements` whose entries expose `.is_gap()` and `.pages()`.

In Rust code outside templates, `oxblade_laravel::pagination::PaginatorView::from_json(&value)` inspects pagination metadata; its `.links()` returns a `PaginationLinks` descriptor rather than rendered HTML.

## Markdown mail in Laravel for Rust

Enable the `mail` feature on `oxblade-laravel` to render one Blade template into both CSS-inlined HTML and clean plain text:

```toml
[dependencies]
oxblade = "0.6"
oxblade-laravel = { version = "0.6", features = ["mail"] }
```

Write your email view in `resources/views/mail/order-shipped.blade.html` using the built-in `<x-mail::*>` components:

```blade
<x-mail::message>
# Order #{{ order_number }} shipped

Your package is on the way.

<x-mail::panel>
Estimated delivery: {{ delivery_date }}
</x-mail::panel>

<x-mail::button :url="tracking_url" color="primary" align="center">
Track shipment
</x-mail::button>

<x-slot:subcopy>
If you have trouble clicking the button, copy this URL into your browser: {{ tracking_url }}
</x-slot:subcopy>
</x-mail::message>
```

Build and render the email with `oxblade_laravel::markdown_mail`:

```rust
use laravel::{mail::{self, Message}, view::view};
use oxblade_laravel::markdown_mail;
use serde_json::json;

let mail_view = view(
    "mail.order-shipped",
    json!({
        "order_number": "2026-1042",
        "delivery_date": "Monday, 8 Dec",
        "tracking_url": "https://example.test/orders/2026-1042",
    }),
);

let message = markdown_mail(
    Message::new().subject("Order #2026-1042 shipped"),
    mail_view,
);
let rendered = mail::render(message)?;
// rendered.html() has inlined CSS; rendered.text() has stripped-tag plain text
```

### Built-in mail components and overrides

`<x-mail::message>` wraps `<x-mail::layout>` with `header`, body, optional named `subcopy`, and `footer`. Available components are `message`, `layout`, `header` (requires `url`), `button` (requires `url`, optional `color` and `align`), `panel`, `table`, `subcopy` and `footer`. The Laravel adapter supplies `app_name`, `app_url`, `app_locale` and `year`.

- **Override mail components:** place custom templates under `resources/views/vendor/mail/html/<name>.blade.html` and `resources/views/vendor/mail/text/<name>.blade.html`.
- **Custom CSS theme:** attach trusted CSS via `.with_html("__oxblade_mail_theme", laravel::view::Html::raw(css))` on the view before passing it to `markdown_mail`.
- **Untrusted text in Markdown mail:** escaped Blade echoes (`{{ user_bio }}`) are still parsed as Markdown in HTML mail slots, so Markdown links or emphasis remain active. Escape Markdown syntax on untrusted user strings before passing them to mail views (see [Template safety](template-safety.md#choose-the-output-form-for-the-context)).
- **Standalone crate (`oxblade-mail`):** if you render emails without Laravel, `oxblade-mail` exposes `HTML_COMPONENTS`, `TEXT_COMPONENTS`, `engine::Format::{Html, Text}` (with `finish_bounded` for size-bounded CSS inlining), `render_html`, `render_html_with_theme`, `render_html_bounded`, `render_text`, `parse_markdown` and `strip_tags`.

## Next steps

- Check your pagination and mail templates statically in [Typed views and checking](typed-views.md).
- See tested pagination and Markdown mail recipes in the [Cookbook](cookbook.md).
- Tune render and CSS-inlining budgets in [Performance and caching](performance.md).
