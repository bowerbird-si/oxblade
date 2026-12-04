# WP11b Laravel adapter

`BladeEngine` implements Laravel for Rust 0.2's public view engine contract. Register it with
`BladeServiceProvider::new(|services| …)` to also register the console commands, package directories
and boot-resolved services. It can also be registered directly with
`views.engine("blade.html", BladeEngine::new())`. Register it after MiniJinja when Blade should win
an extensionless lookup. Explicit `.html` and `.blade.html` names still select their own engines.

The adapter gets the entry source from `Template` and uses `find_with` for dependencies. Production caches
sources and compiled programs per finder. The lookup holds a weak finder identity and tests it with
`Weak::ptr_eq`. Debug requests resolve each dependency as it is used, including the filesystem override
of a namespaced package view. The compiler compares both a content hash and the bytes. A program is
keyed by resolved path and span file ID because spans belong to the render's source map. Source
precompilers run before the cache compares their output. Views that expand template directives use
the core's token compilation path and keep those expanded diagnostic spans together.

Framework JSON, request and markup layers retain their priority. The adapter reserves the validation
error binding for the Blade error bag and converts matching trusted nodes before evaluation. Isolated
includes and components see only shared layers, their own props and slots, and the explicit request
facts. Form and CSRF helpers use `Template::session()`. Authorization accepts a scalar subject key or
an object with the configured model key, which defaults to `id`. Missing decisions are errors.

Pagination uses one template object for Laravel's wire format and the conformance runner. The runner
translates the PHP fixture's length-aware paginator recipe to that format. `links()` renders the selected
view with the paginator and window and passes the result back as trusted HTML. The application finder
can override the built-in pagination views. The built-in numbered Tailwind view checks the optional
first item with `isset`, preserving the core's strict equality rules.

## Commands and framework boundaries

`blade:check` uses WP12 on the linked `#[derive(View)]` roots and their statically resolved dependencies.
The command uses the typed route table and package directories from the registered adapter. For a test
outside framework scope, `check(&app).routes(&aliases).namespace("package", path).run()?.assert_clean()`
supplies the same metadata when needed. Laravel 0.2 does not enumerate its view namespaces or embedded
files through the public application or finder API. The checker can scan the application view directory
and supplied package source directories. Embedded package source discovery and application-specific
checker signatures still require explicit integration.

`blade:cache` compiles views in the application and configured package directories and any additional
linked view-model names. The command uses the registered Laravel engine and its actual finder. The
programs are process-local. Use `BladeEngine::warm` in the serving application to retain the warmed cache.
Laravel's private request state for `ShareFeatures` also remains inaccessible. Share resolved flags via
the framework's public view data.

## Markdown mail

Use `oxblade_laravel::markdown_mail(Message::new(), view)` with the adapter's `mail` feature. The function
supplies an explicit text body using the same view data. The adapter identifies that body with a private
markup entry and selects the corresponding WP16 component set. Ordinary text views print escaped
echoes as plain text. Markdown text components retain HTML escaping until the text post-processing step.

Laravel 0.2 distinguishes HTML, an explicit text body and the generated text version internally.
A custom engine sees only `Template::is_plain_text()`, which returns false for both HTML and the
generated text version. `Message::view(blade_view)` will therefore use the HTML component set for
both renders and Laravel will derive its text from the rendered HTML. Propose a small upstream issue
to expose `Template::format()` and re-export the existing format enum through `laravel::view`.
