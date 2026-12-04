# oxblade

<!-- kit:badges -->
[![CI](https://img.shields.io/github/actions/workflow/status/bowerbird-si/oxblade/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=white&label=CI)](https://github.com/bowerbird-si/oxblade/actions/workflows/ci.yml) [![status: pre-release](https://img.shields.io/badge/status-pre--release-orange?style=flat)](#status-and-licence) [![docs](https://img.shields.io/badge/docs-guide-blue?style=flat&logo=readthedocs)](https://oss.bowerbird.si/oxblade/) [![MSRV 1.99](https://img.shields.io/badge/MSRV-1.99-blue?style=flat&logo=rust)](#compatibility) [![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue?style=flat)](LICENSE)
<!-- /kit:badges -->

Laravel's [Blade](https://laravel.com/docs/blade) templates for Rust. Layouts, sections, stacks,
components, slots and the directives work as they do in Blade, and the HTML comes out byte for byte the
same. The expressions inside `{{ }}` and `@if` are Rust-style instead of PHP: `user.name`, `items.len()`,
`|c| c.score >= 80`. oxblade is a library on its own and a view engine for
[Laravel for Rust](https://laravel.com/rust/docs).

**Status:** in development, not released yet.

## Quick start

```toml
[dependencies]
oxblade = { git = "https://github.com/bowerbird-si/oxblade" }
serde_json = "1"
```

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};
use serde_json::json;

fn main() -> Result<(), oxblade::error::Error> {
    let views = MemoryLoader::new()
        .view(
            "layouts.app",
            "<title>@yield('title')</title>\n<main>@yield('content')</main>\n",
        )
        .view(
            "components.badge",
            "@props(tone: String = 'info')\n<span class=\"badge badge-{{ tone }}\">{{ slot }}</span>",
        )
        .view(
            "books",
            "@extends('layouts.app')\n\
             @section('title', 'Books')\n\
             @section('content')\n\
             @foreach (book in books)\n\
             <p>{{ book.title }}@if (book.year < 1900) <x-badge tone=\"old\">classic</x-badge>@endif</p>\n\
             @endforeach\n\
             @endsection\n",
        );

    let env = Environment::builder(views).build();
    let html = env.render_json(
        "books",
        &json!({
            "books": [
                { "title": "Middlemarch", "year": 1871 },
                { "title": "Tom & Jerry's <Guide>", "year": 2026 },
            ]
        }),
    )?;
    print!("{html}");
    Ok(())
}
```

It prints:

```html
<title>Books</title>
<main><p>Middlemarch <span class="badge badge-old">classic</span></p>
<p>Tom &amp; Jerry&#039;s &lt;Guide&gt;</p>
</main>
```

The same program is [`crates/oxblade/examples/quickstart.rs`](crates/oxblade/examples/quickstart.rs); CI
builds and runs it. In a Laravel for Rust app, `oxblade-laravel` registers the engine and views load from
`resources/views`; see the [guide](docs/index.md).

## Blade, with Rust expressions

The markup is Blade's; only the expressions change.

| PHP Blade | oxblade |
| --- | --- |
| `{{ $user->name }}` | `{{ user.name }}` |
| `@foreach ($posts as $post)` | `@foreach (post in posts)` |
| `@if ($posts->isEmpty())` | `@if (posts.is_empty())` |
| `{{ $items->count() }}` | `{{ items.len() }}` |
| `<x-alert :type="$level" />` | `<x-alert :type="level" />` |
| `@php … @endphp` | `@code … @endcode`, with Rust statements |
| `{{ number_format($price, 2) }}` | `{{ number_format(price, 2) }}` |

Conditions must be `bool`, nothing converts implicitly, and integer division is Rust's. Where a template
needs PHP's exact behaviour, the `php::` functions from
[laravel-rust-format](https://github.com/bowerbird-si/laravel-rust-format) provide it. Laravel's
collection, string, number and date helpers are available under their Laravel names.

## What it covers

- Laravel 13's Blade: its directives, template inheritance, components (anonymous, class and inline),
  slots, `@aware`, stacks, `@once`, `@verbatim`, `@json`, `@js`, custom directives and conditions, view
  composers, pagination views and the mail Markdown components. `@fonts` waits on the framework. The
  [parity matrix](design/SPEC.md#blade-parity) lists every feature and how
  oxblade handles it.
- **Translations:** `__()`, `trans()`, `trans_choice()`, `@lang` and `@choice`, with Laravel's replacements
  and plural rules for 280 locales. The adapter loads the app's `lang/` directory and uses the request's
  locale.
- **Laravel for Rust integration** in `oxblade-laravel`: a view engine and service provider, `route()`,
  `url()`, `asset()`, `@auth`/`@can`, CSRF and method fields, and `blade:check`.
- **Type checking:** `check` validates templates against the Rust view models that render them, in CI.
- **Migration from PHP Blade:** the `oxblade` command (`oxblade-cli`) converts `.blade.php` views,
  marks what needs a person with `TODO` comments, replays later PHP changes as diffs, and converts PHP
  language files with `oxblade lang`.
- **Limits:** output size, loop iterations, collection expansion and nesting depth are bounded per render,
  and templates can't read files, environment variables or configuration.

## How output is checked

A Laravel 13 app renders every case in [`conformance/cases`](conformance/cases) with PHP, and CI compares
oxblade's output with those bytes. A Rust-only difference, such as stricter types, is a separate case with
its reason written down.

<!-- kit:counts -->
302 tests · 6 fuzz targets (counted by `kit readme`)
<!-- /kit:counts -->

## Installation and configuration

See the [guide](docs/index.md).

## Compatibility

<!-- kit:compatibility -->
| Crate | Framework | MSRV |
| --- | --- | --- |
| `oxblade` | none | 1.99 |
| `oxblade-macros` | none | 1.99 |
| `oxblade-laravel` | `laravel-rust` 0.2 | 1.99 |
| `oxblade-cli` | none | 1.99 |
| `oxblade-mail` | none | 1.99 |
<!-- /kit:compatibility -->

## Contributing

Issues and pull requests are welcome, of any size: bug reports, failing test cases, docs fixes, new
features. A template that renders differently from Laravel is the most useful bug report: send the
`.blade.php` file, its data and both outputs. Contributions written with AI coding agents are welcome too;
please say what you checked. Run `scripts/kit ci` before opening a pull request, and see
[CONTRIBUTING.md](CONTRIBUTING.md). If you aren't sure, open an issue first.

## Credits

- [Laravel's Blade](https://github.com/illuminate/view) (MIT): the syntax, directives and behaviour, measured
  against Laravel itself. Laravel's pagination views and mail components and themes are adapted as files and
  keep Laravel's licence notice.
- [laravel-rust-format](https://github.com/bowerbird-si/laravel-rust-format): Laravel's string, number and
  date helpers and the `php::` functions.
- [rustblade](https://github.com/Arsalan-Khan17/RustBlade) (MIT OR Apache-2.0): ideas such as trusted HTML only
  in `{!! !!}`, `format` as Rust's `format!`, and migration with `TODO` markers.
- [blade-syntax](https://github.com/roderio/blade-rs) (MIT OR Apache-2.0): lexing rules for Blade's edge
  cases.
- [MiniJinja](https://github.com/mitsuhiko/minijinja): the speed baseline.

## Status and licence

Maintenance status: active. MIT licensed, see [LICENSE](LICENSE).

Community package, not affiliated with Laravel.
