# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

### Added

- The Blade engine: lexer, parser, compiler and renderer for Laravel 13's Blade with Rust-style
  expressions, template inheritance, stacks, components and slots, and output that matches Laravel's
  byte for byte on the conformance cases.
- Laravel's collection, string, number and date helpers, and explicit `php::` functions.
- Translations: Laravel's lookup, replacements and plural rules.
- `oxblade-laravel`: the view engine and service provider for Laravel for Rust, with routing, auth,
  CSRF, pagination views and `blade:check`.
- `oxblade-mail`: Laravel's mail Markdown components and themes.
- `oxblade-cli`: the `oxblade migrate` command for PHP Blade views.
- Render limits on output size, iterations, collection expansion and nesting depth.
