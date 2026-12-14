# Layouts, stacks and components

Structure reusable pages in oxblade with layout inheritance, stacks, includes, typed anonymous components, slots, attribute bags and Rust class components.

## Layouts and sections

Define a base layout in `resources/views/layouts/app.blade.html` with `@yield` placeholders and `@stack` slots:

```blade
<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>@yield('title', 'My App')</title>
    @stack('head')
</head>
<body>
    <main>
        @yield('content')
    </main>
    @stack('scripts')
</body>
</html>
```

Extend it from any page with `@extends('layouts.app')` (or `@extendsFirst(['layouts.custom', 'layouts.app'])`):

```blade
@extends('layouts.app')

@section('title', 'Dashboard')

@section('content')
    <h1>Welcome back</h1>
@endsection
```

- Inline `@section('title', expr)` and `@yield('title', default)` use escaped-echo semantics.
- Block sections close with `@endsection`, `@stop`, `@show` (closes and yields immediately, useful in base layouts for default content), `@append`, or `@overwrite`.
- Inside a child `@section`, write `@parent` to include the layout's default `@section … @show` body.
- Check whether a child provided a section with `@hasSection('sidebar') … @endif` or `@sectionMissing('sidebar') … @endif`.

## Stacks and `@once`

Stacks let child views, partials and components contribute `<meta>`, `<link>` or `<script>` tags to a parent layout:

```blade
@push('head')
    <meta name="description" content="Latest articles">
@endpush

@pushOnce('scripts', 'charts')
    <script src="/js/charts.js"></script>
@endPushOnce
```

- `@push(name) … @endpush` appends to a stack; `@prepend(name) … @endprepend` inserts at the front. Both also have inline `(name, content)` forms.
- `@pushIf(cond, name) … @elsePushIf(cond2, name) … @elsePush(name) … @endpushIf` pushes conditionally.
- `@once[(key)] … @endonce`, `@pushOnce(name[, key]) … @endPushOnce`, and `@prependOnce(name[, key]) … @endPrependOnce` run once per render. Omit `key` for source-site deduplication, or pass an explicit key when several call sites share one asset.
- `@hasStack('scripts') … @endif` checks whether anything has been pushed to that stack before `@stack('scripts')` runs. Because `@extends` evaluates child sections before rendering the layout, pushes inside sections appear in `<head>@stack('head')</head>`.

## Includes

| Directive | Behaviour |
| --- | --- |
| `@include('partials.nav'[, { active: 'home' }])` | Renders a partial sharing the caller's locals plus optional extra data |
| `@includeIf('partials.banner'[, data])` | Skips silently if the view does not exist |
| `@includeWhen(cond, view[, data])` / `@includeUnless(cond, view[, data])` | Conditional include |
| `@includeFirst(['custom.nav', 'partials.nav'][, data])` | Renders the first view that exists |
| `@includeIsolated('partials.card', { item: item })` | Renders without inheriting caller locals |
| `@each('partials.row', items, 'item'[, 'partials.empty'])` | Renders one isolated view per item (`key` and `item` bound); optional fallback view name or `'raw|No items'` string literal |

## Anonymous components, `@props`, slots and attribute bags

Place an anonymous component in `resources/views/components/alert.blade.html`:

```blade
@props(tone: String = 'info', dismissible: bool = false)
<div {{ attributes.class(['alert', 'alert-' + tone, 'alert-dismissible' => dismissible]).merge({ role: 'status' }) }}>
    @isset(heading)
        <h3 {{ heading.attributes.class(['alert-heading']) }}>{{ heading }}</h3>
    @endisset
    <div class="alert-body">{{ slot }}</div>
</div>
```

Render it with `<x-alert>` — literal HTML attributes pass strings, `:attr="expr"` binds a Rust-style expression, and `<x-slot:name>` passes named slots:

```blade
<x-alert tone="warning" :dismissible="true" id="billing-notice">
    <x-slot:heading class="fw-bold">Card expiring soon</x-slot:heading>
    Update your payment method before renewal.
</x-alert>
```

- **Typed props:** `@props(name: Type = default)` declares prop types that `blade:check` verifies at call sites (`String`, `bool`, `i64`, `f64`, etc.). Props are removed from `attributes` automatically.
- **Inherited props with `@aware`:** Inside a nested child component (such as `<x-menu-item>` inside `<x-menu color="dark">`), write `@aware(color: String = 'light')` to read the nearest ancestor component's prop without threading it through every tag.
- **Attribute bag methods:** `attributes` supports `.merge(defaults[, escape])`, `.class(css)`, `.style(css)`, `.prepends(value)`, `.only(keys)`, `.except(keys)`, `.where_starts_with(prefix)`, `.where_doesnt_start_with(prefix)`, `.has(key)`, `.has_any(keys)`, `.missing(key)`, `.get(key[, default])`, `.is_empty()`, `.is_not_empty()` and `.to_html()`.
- **Slot methods:** Default `slot` and named slots expose `.attributes`, `.is_empty()`, `.is_not_empty()`, `.has_actual_content([closure])`, `.len()` and `.to_html()` (HTML mode only).
- **Dynamic and namespaced components:** Use `<x-dynamic-component :component="widget_name" :item="item" />` for runtime tag names, and `<x-pkg::badge />` for namespaced package components registered with `component_namespace` or `anonymous_component_namespace`.
- **Legacy block components:** Existing Blade templates using `@component('components.alert', { tone: 'info' })`, `@componentFirst(['custom.alert', 'components.alert'], data)`, and named `@slot('heading') … @endslot … @endcomponent` (or `@endcomponentFirst`) remain supported alongside `<x-...>` tags.

### Inspecting spread-attribute provenance (`ForwardedKeys`)

In class components and direct `component_prefix` handlers, `ComponentContext::forwarded_keys()` returns `oxblade::extend::ForwardedKeys` (`Recorded(&BTreeSet<String>)` or `Unavailable`). Recorded keys identify the exact post-merge keys in `attributes` contributed by spread (`{{ attributes }}`) or `:attributes` bags — including template tags generated by custom directives, and excluding the routing `"component"` key stripped by `<x-dynamic-component>`. Legacy `@component` blocks and direct Rust invocations without a template tag return `ForwardedKeys::Unavailable`. See the [Cookbook](cookbook.md#validate-spread-attributes-with-forwarded_keys) for a tested example.

## Class components in Rust (`#[oxblade::component]`)

When a component needs Rust logic, injected services or exposed helper methods, derive `Deserialize` and `oxblade::Shape` on a struct and annotate its inherent `impl` with `#[oxblade::component("tag-name")]`:

```rust
use std::sync::Arc;

use oxblade::{
    Shape,
    attributes::{AttributeBag, AttributeValue},
    render::components::Slots,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default)]
pub struct Theme(pub &'static str);

#[derive(Deserialize, Shape)]
pub struct Card {
    pub level: u8,
    #[serde(default = "Card::default_title")]
    pub title: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(skip)]
    #[inject]
    pub theme: Arc<Theme>,
}

#[derive(Serialize)]
pub struct CardData {
    pub heading_text: String,
}

#[oxblade::component("card", except = [hidden])]
impl Card {
    fn default_title() -> String {
        "Notice".into()
    }

    fn should_render(&self) -> bool {
        !self.hidden
    }

    fn with_attributes(&self, attrs: &mut AttributeBag) {
        attrs.offset_set("data-theme", AttributeValue::Text(self.theme.0.into()));
    }

    #[expose]
    fn heading_badge(&self, suffix: &str) -> String {
        format!("{}{}", self.title, suffix)
    }

    fn view(&self, slots: &Slots<'_, '_>, theme: &Arc<Theme>) -> CardData {
        CardData {
            heading_text: format!("{} {}", theme.0, slots.text("heading")),
        }
    }

    fn template() -> &'static str {
        "<section {{ attributes }}><h{{ level }}>{{ heading_text }}: {{ heading_badge('!') }}</h{{ level }}>{{ slot }}</section>"
    }
}
```

Register the component and any injected service on `EnvironmentBuilder` (or inside `BladeEngine::extend` in Laravel):

```rust
let env = Environment::builder(loader)
    .component_service(Arc::new(Theme("light")))
    .component(Card::OXBLADE_COMPONENT)
    .build();
```

Key rules for `#[oxblade::component]`:

- Tag name defaults to kebab-case of the struct name if omitted (`#[oxblade::component]`); pass a literal string (`#[oxblade::component("card")]`) to choose the tag name, and optional `except = [field, method]` to hide members from the template.
- Props are normal Serde-deserializable fields (`#[serde(default)]`, `#[serde(rename = "...")]`). Mark injected services with both `#[serde(skip)]` and `#[inject]`.
- Without `template()` or `render(...)`, a class component renders the view `components.<tag>` (or the exact namespaced view for `"pkg::tag"`). Provide either `template() -> &'static str` or a `render(...)` method, not both.
- Mark synchronous `&self` methods with `#[expose]` to call them directly from the component's view (`{{ heading_badge('!') }}`).
- Use `alias_component("components.alert", "notice")` on `EnvironmentBuilder` to alias an existing view or class under another `<x-...>` tag name.

## Next steps

- Add forms, routes, policies and translations in [Forms, auth and Laravel](forms-and-laravel.md).
- See anonymous and class component recipes in the [Cookbook](cookbook.md).
- Register component prefix families in [Extending oxblade](extending.md#register-component-families).
