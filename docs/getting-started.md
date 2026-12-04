# Getting started

oxblade is not on crates.io yet. Add it from GitHub:

```toml
[dependencies]
oxblade = { git = "https://github.com/bowerbird-si/oxblade" }
```

## Render a template on its own

An `Environment` renders views from a loader. `MemoryLoader` holds views in memory; `FilesystemLoader` reads
`.blade.html` files from a directory, where the view `layouts.app` is the file `layouts/app.blade.html`.

```rust
use oxblade::{engine::Environment, loader::FilesystemLoader};
use serde_json::json;

let env = Environment::builder(FilesystemLoader::new("resources/views")).build();
let html = env.render_json("welcome", &json!({ "name": "Ada" }))?;
```

Build the environment once and reuse it: it caches compiled templates between renders.

The [quick start](https://github.com/bowerbird-si/oxblade#quick-start) shows a layout, a loop and a component
in one program.

## Use it in a Laravel for Rust app

Add the adapter next to the engine:

```toml
[dependencies]
oxblade = { git = "https://github.com/bowerbird-si/oxblade" }
oxblade-laravel = { git = "https://github.com/bowerbird-si/oxblade" }
```

Register the service provider after the framework's default view engine, so that views with a
`.blade.html` file render through oxblade:

```rust
use oxblade_laravel::{BladeEngine, BladeServiceProvider};

providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
```

Views live in `resources/views`, as `.blade.html` files. `route()`, `url()`, `asset()`, `@csrf`, `@method`,
`@auth`, `@can` and the other Laravel helpers read the current request.

## Move PHP Blade views across

The `oxblade` command converts `.blade.php` views to `.blade.html`, rewriting PHP expressions as Rust ones
and marking anything that needs a person with a `TODO` comment:

```sh
cargo install --git https://github.com/bowerbird-si/oxblade oxblade-cli
oxblade migrate resources/views --out resources/views
oxblade lang lang --out lang
```

`oxblade lang` converts PHP language files (`lang/{locale}/{group}.php`) into the JSON files the adapter
loads.

## When something renders differently

oxblade's output is compared with Laravel's on every case in `conformance/cases`. If a template renders
differently from Laravel, please [open an issue](https://github.com/bowerbird-si/oxblade/issues) with the
`.blade.php` file, its data and both outputs.
