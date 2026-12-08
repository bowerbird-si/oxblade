# oxblade

Oxblade matches Laravel 13's HTML byte for byte on all 1,025 paired conformance cases in CI.
Laravel 13.39.0 generates the expected bytes for every case.

Separate suites check 181 pagination fixtures, six Markdown emails in HTML and text, and
4,523 translation records. See [getting started](getting-started.md#when-something-renders-differently)
for documented differences such as component-prop escaping. Templates use Rust-style expressions.

## Start

| If you want to… | Read |
| --- | --- |
| Install oxblade and render your first template, standalone or in Laravel for Rust | [Getting started](getting-started.md) |

## Guides

| If you want to… | Read |
| --- | --- |
| Learn echoes, conditionals, loops, Rust-style expressions, collections and built-in helpers | [Templates and expressions](templates-and-expressions.md) |
| Build layouts, sections, stacks, includes, anonymous components and class components | [Layouts, stacks and components](layouts-and-components.md) |
| Wire routes, CSRF, method spoofing, validation errors, `old()`, auth, policies and translations | [Forms, auth and Laravel](forms-and-laravel.md) |
| Render Laravel pagination views and HTML/plain-text Markdown emails | [Pagination and Markdown mail](pagination-and-mail.md) |
| Derive `View` and `Shape` and check templates in CI with `blade:check` | [Typed views and checking](typed-views.md) |
| Compile static `.blade.html` views to Rust at build time with `oxblade::aot` | [Compile-to-Rust mode](compile-to-rust.md) |
| Write custom directives, helpers, component prefixes, replay recipes, budgets and regions | [Extending oxblade](extending.md) |

## Cookbook

| If you want to… | Read |
| --- | --- |
| Follow complete recipes for layouts, forms, pagination, mail, components, directives and policies | [Cookbook](cookbook.md) |

## Reference and operations

| If you want to… | Read |
| --- | --- |
| Understand compilation caching, `blade:cache`, `BladeEngine::warm` and render limits | [Performance and caching](performance.md) |
| Use escaped output, trusted markup, view allowlists and resource limits safely | [Template safety](template-safety.md) |
| Convert PHP views and language files, replay changes or read a migration report | [CLI reference](cli.md) |
| Diagnose common parse, type, escaping, config and migration errors | [Troubleshooting](troubleshooting.md) |

## Migrating

| If you want to… | Read |
| --- | --- |
| Move Blade views from a PHP Laravel app to Laravel for Rust, with a worked example | [Migrating from PHP](migrating-from-php.md) |

Community package, not affiliated with Laravel.
