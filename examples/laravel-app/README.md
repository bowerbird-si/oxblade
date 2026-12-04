# Blade in Laravel for Rust

This reading list shows how to register the Blade engine, render a typed view and check its templates.

Run from the repository root:

```sh
cargo run --locked -p oxblade-example-app
```

Open [http://127.0.0.1:8000](http://127.0.0.1:8000). Follow the empty-list link to see the `@forelse`
fallback, or submit a title to preview it as the only book. The example uses Laravel's default
cookie sessions and generates an application key at startup when `APP_KEY` is unset.

```sh
cargo test --locked -p oxblade-example-app
cargo run --locked -p oxblade-example-app -- blade:check
```

The example is a non-publishable workspace member, so `scripts/kit ci` builds it and runs its tests.

| File | Purpose |
| --- | --- |
| [Cargo.toml](Cargo.toml) | Declares the example's Rust dependencies. |
| [src/main.rs](src/main.rs) | Registers the engine, route aliases, handlers and typed view model, and tests the app with Laravel's HTTP and console helpers. |
| [resources/views/layouts/app.blade.html](resources/views/layouts/app.blade.html) | Defines the title and content yields and a stack for head markup. |
| [resources/views/books.blade.html](resources/views/books.blade.html) | Extends the layout and renders the list, translations, route links and CSRF-protected form. |
| [resources/views/components/panel.blade.html](resources/views/components/panel.blade.html) | Takes a typed heading prop and renders the body and named footer slots. |
| [lang/en/books.json](lang/en/books.json) | Supplies the heading and book-count translations. |
| [README.md](README.md) | Explains how to run and check the example. |
