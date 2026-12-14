# Forms, auth and Laravel

Wire oxblade into a Laravel for Rust app with named routes, CSRF forms, validation errors, auth and policy checks, session data and translations.

## Provider and engine configuration

Register `BladeServiceProvider` inside `Application::configure().with_providers(...)` after MiniJinja so `.blade.html` views take precedence when an extensionless view name has both files:

```rust
use laravel::Application;
use oxblade_laravel::{BladeEngine, BladeServiceProvider, routes};

struct AppVersion(&'static str);

let app = Application::configure()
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
                    .allow_config("app.laravel_cloud", |config| config.app.laravel_cloud.into())
                    .inject(services, "AppVersion", |version: &AppVersion| version.0)
            })
            .inject::<AppVersion>("AppVersion"),
        );
    })
    .create();
```

- `routes(routes! { "name" => handler, ... })` registers named routes for `route('name', params, absolute)` in templates. Call `share_route_alias("posts.index")` in a handler or middleware when templates test `route_is('posts.*')`.
- `allow_config(key, closure)` exposes additional public config values to `config(key)`. Only `app.name`, `app.env`, `app.url` and `app.debug` are exposed by default; unknown keys return a render error.
- `asset_resolver` customizes `asset(path)` (for example hashed build assets or a CDN prefix).
- `BladeServiceProvider::inject::<T>(name)` resolves a container service at boot, and `BladeEngine::inject(services, name, project)` exposes a serializable projection to templates using `@inject(version: AppVersion)`. Register the service in the container first, for example with `with_services(|services| { services.instance(...); })`; boot fails if it cannot be resolved.
- Core `EnvironmentBuilder` registrations (`component`, `directive*`, `helper_with_signature`, `work_limit`, `stringable`) go inside `BladeEngine::extend(|builder| ...)`.
- `namespace("admin", dir)` registers a package's Blade views. `location(dir)` adds an
  unnamespaced fallback after the app's view directory.
- `prepend_location(dir)` adds an unnamespaced override directory, like Laravel's
  `View::prependLocation`. The last directory prepended wins, followed by earlier prepends,
  the app's view directory and then any fallbacks.

Prepended locations apply to nested Blade lookups, including `@include`, `@extends` and
anonymous components, and to console discovery. Namespaced views keep their normal search
paths. The framework's top-level `view(...)` entry point uses its own finder and is not
affected. See the [theme override recipe](cookbook.md#override-nested-views-with-a-theme).

View directories are trusted application configuration. Like Laravel's renderer, Blade
rendering follows file and directory symlinks, including links to shared templates
outside the configured view directories.

Both console commands check shadowed files across configured view roots, as Laravel’s
`view:cache` does. Unlike Laravel, oxblade also scans `vendor` override directories
and descends directory symlinks. Discovery stops a branch when it revisits one of its
ancestors. Includes still use the renderer’s search order, so a finite lookup through
a cycle can resolve normally. Paths that cannot be represented in UTF-8 are diagnosed
instead of being silently dropped.

Both commands use the same targets. They walk the configured roots and the live
finder's roots for known namespaces, even if a namespace was rebound after the Blade
provider registered it. They also follow statically resolvable includes, layouts and
components through the live finder, including dependencies outside the initial roots.
For discovery, both commands try string literals from the authored template and
its expanded form as view and component names. That includes echoes, directive arguments, component attributes,
code blocks and prop defaults. A literal that resolves pulls that template into the
check, even when the literal is used as display text, such as a component title.
A broken template in a registered location fails both commands when discovered, just
as a broken template under a registered root fails Laravel's `view:cache`. A literal
that does not resolve adds no diagnostic of its own. Quoted names in opaque PHP
blocks can seed discovery too, but Oxblade still rejects PHP blocks and never
executes them.

Laravel 0.3 does not expose a namespace list, so a template in an externally
registered namespace may first be discovered through a literal. Class components
and prefix callbacks can also compute a view name at runtime, which cannot be
discovered statically. Use `BladeEngine::catalogue_view` to seed discovery for
those views or for externally registered namespaces that no template references.

The commands count files by device and inode on Unix and by canonical path elsewhere.
`blade:check` checks each file once. `blade:cache` compiles the same files and warms
additional finder-selected path aliases.

## Forms, CSRF, method spoofing and validation errors

In Laravel web routes, oxblade reads the session's CSRF token, flashed `_old_input`, attached request input (`page.with_input(&request)`), and flashed `errors` bags automatically:

```blade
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
</form>
```

A submitted checkbox comes back from `old()` as the string `"on"`, not a Boolean, and `@checked` requires a `bool`. `php::boolval(...)` converts either form the way PHP does.

| Directive or helper | Output / behaviour |
| --- | --- |
| `@csrf` | Emits `<input type="hidden" name="_token" value="..." autocomplete="off">`; fails if no CSRF token exists in the request/session |
| `@method('DELETE')` | Emits `<input type="hidden" name="_method" value="DELETE">` |
| `old('email', fallback)` | Checks attached request input (`with_input(&request)`) first, then flashed `_old_input`, resolving exact keys before dotted paths and array indexes (`old('cart.items.0')`) |
| `@error('email'[, 'login']) … @enderror` | Renders when the default (or named `'login'`) error bag has an error for `'email'`, binding `message` to the first message |
| `errors.first('email')` | Reads the first error message from the default bag |
| `@checked(bool)`, `@selected(bool)`, `@disabled(bool)`, `@readonly(bool)`, `@required(bool)` | Emits the HTML boolean attribute when `true`, nothing when `false` |
| `@class(...)` / `@style(...)` | Builds conditional `class="..."` / `style="..."` attributes following Laravel's numeric-string key rule (see [Migrating from PHP](migrating-from-php.md#what-changes-and-what-doesnt)) |

In Rust handlers, `oxblade_laravel::method_field("PATCH")` returns an `oxblade::Html` value if you assemble form markup in host code.

## Authentication and policies

Because Blade rendering is synchronous while Laravel policies and guards may be async, prepare authorization snapshots in your async handler before rendering:

```rust
use oxblade_laravel::Abilities;

let abilities = Abilities::for_user(&current_user)
    .check("edit", PostPolicy::edit, &[post.id])
    .await?
    .check("view", PostPolicy::view, &[post.id])
    .await?
    .check("comment", PostPolicy::comment, &[post.id])
    .await?
    .check("share", PostPolicy::share, &[post.id])
    .await?
    .check("archive", PostPolicy::archive, &[post.id])
    .await?
    .check("delete", PostPolicy::delete, &[post.id])
    .await?
    .finish();
```

Include `abilities` in your view model or view data, and share guard snapshots with `laravel::view::share("auth_user", ...)` (or configure `BladeEngine::auth_user`). Pass the model's route key (`post.id`), or pass the model itself: oxblade then reads its `id` field, or the field chosen for that ability with `BladeEngine::ability_key(ability, field)`. Either way, the value must match the key recorded in `Abilities`:

```blade
@auth
    <p>Signed in</p>
@else
    <a href="/login">Sign in</a>
@endauth

@auth('admin')
    <a href="/admin">Admin console</a>
@elseauth('editor')
    <a href="/editor">Editor console</a>
@endauth

@guest('admin')
    <a href="/admin/login">Admin sign in</a>
@elseguest
    <a href="/register">Create account</a>
@endguest

@can('edit', post.id)
    <a href="/posts/{{ post.id }}/edit">Edit</a>
@elsecan('view', post.id)
    <a href="/posts/{{ post.id }}">View</a>
@endcan

@canany(['edit', 'delete'], post.id)
    <div class="actions">…</div>
@elsecanany(['comment', 'share'], post.id)
    <a href="/posts/{{ post.id }}#discuss">Discuss</a>
@endcanany

@cannot('delete', post.id)
    <span class="muted">Read-only</span>
@elsecannot('archive', post.id)
    <span class="muted">Active</span>
@endcannot
```

## Session, context, environment and CSP nonces

- `@session('status') <div class="flash">{{ value }}</div> @endsession` renders when session key `'status'` is non-null and binds `value`.
- `@context('tenant') <span>{{ value }}</span> @endcontext` reads public Laravel context keys (hidden keys added with `laravel::context::add_hidden` are never exposed).
- `@env('local') … @endenv`, `@env(['local', 'staging']) … @endenv` and `@production … @endproduction` match `APP_ENV`.
- `{{ csp_nonce() }}` prints the nonce registered with `laravel::view::use_csp_nonce(...)`.
- `@vite(['resources/css/app.css', 'resources/js/app.js'])` (or `@vite('resources/js/app.js', 'build')`) and `@viteReactRefresh` emit Vite asset and React refresh tags via `oxblade-laravel`'s built-in Vite integration. `@fonts(...)` dispatches to a registered `fonts` helper when an application or package supplies one.

## Translations

Place flat dictionaries in `lang/<locale>.json` and grouped dictionaries in `lang/<locale>/<group>.json` (export existing PHP language files with `oxblade lang lang --out lang`). Configure default and fallback locales with `TranslationConfig` (or `TranslationConfig::from_env(&env)` for `APP_LOCALE` and `APP_FALLBACK_LOCALE`), and switch per-request locale with `oxblade_laravel::translation::set_locale("nl")?`:

```blade
<h1>{{ __('books.heading') }}</h1>
<p>{{ trans_choice('books.count', titles.len()) }}</p>
<p>{{ __('Hello, :name', { name: user.name }) }}</p>
```

Dictionaries are cached by directory and locale configuration, and stock pagination labels are supplied automatically if your app does not define them.

When a translation key points to a nested PHP/JSON group array rather than a single string, `Translator::get_value_for_template` returns `oxblade::translate::TranslationValue` (`Text`, `Trusted`, `Null`, `Bool`, `Int`, `Float`, `Map`, or `List`) with placeholder replacements applied across leaves within the configured byte budget.

### Inspecting request locale and route alias in Rust

Extension hooks and middleware in Laravel for Rust can query the same locale and route metadata that Blade templates see:

- `oxblade_laravel::effective_locale(&request)` resolves the active locale string for `request` (falling back to the application locale when no request override is set).
- `oxblade_laravel::current_route_alias()` returns `Option<String>` with the current request's named route alias, matching `route_is(...)` inside templates.

## Next steps

- Render pagination views and Markdown email in [Pagination and Markdown mail](pagination-and-mail.md).
- Link Rust view models and check templates in CI in [Typed views and checking](typed-views.md).
- Copy tested form and policy recipes from the [Cookbook](cookbook.md).
