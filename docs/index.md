# oxblade

Oxblade matches Laravel 13's HTML byte for byte on all 1004 conformance cases in CI.
Laravel 13.39.0 generates the expected bytes for every case.

Separate suites check 181 pagination fixtures, six Markdown emails in HTML and text, and
4,523 translation records. See [getting started](getting-started.md#when-something-renders-differently)
for documented differences such as component-prop escaping. Templates use Rust-style expressions.

| If you want to… | Read |
| --- | --- |
| Install oxblade and render a first template, on its own or in a Laravel for Rust app | [Getting started](getting-started.md) |
| Move Blade views from a PHP Laravel app to Laravel for Rust, with a worked example | [Migrating from PHP](migrating-from-php.md) |
| Convert PHP views and language files, replay changes or read a migration report | [CLI reference](cli.md) |
| Use escaped output, trusted markup and dynamic view names safely | [Template safety](template-safety.md) |

Community package, not affiliated with Laravel.
