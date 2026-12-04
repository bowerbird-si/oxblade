# WPfmt2 formatting bridge

- The bridge pins `laravel-rust-format-core` 0.1.0 at
  `0e1eaecd7b59f2a90cba3589518ed653161ec7f4` (originally `557cb5a`; the
  repository's history was rewritten, which changed only author and copyright
  metadata). Its default `markdown` and
  `random` APIs are enabled with `dev-wpfmt`. The bridge already adapts
  oxblade values through `AsPhpValue`, including borrowed JSON, so the core's
  optional `serde_json` integration is unnecessary. The non-default oxblade
  `carbon-locale-all` feature enables the full Carbon catalog. The bundled
  PCRE2 build is selected in CI with `PCRE2_SYS_STATIC=1`.
- The spec now names `php::ucfirst` for PHP’s ASCII operation. The fluent
  `.ucfirst()` and `str::ucfirst` use Laravel’s Unicode casing. Static
  search and regex functions preserve Laravel’s positional argument order. `str::match` and `.match()`
  delegate to the core's `match_first`. Regex replacements accept a string,
  parallel replacement strings for a list of patterns, or a closure taking
  the list of numbered captures. The pinned core exposes lookup by capture
  name to Rust callers but has no API to enumerate those names. Markdown
  supports the core's HTML, unsafe-link and soft-break options. Its results
  use the ordinary string escaping rules. The core documents remaining
  Comrak versus League CommonMark byte differences.
- The variadic `.append()` and `.prepend()` methods concatenate strings,
  character literals and Rust Display text for numbers in argument order.
  Booleans, nulls and containers return a render error. The core has no
  append or prepend API. Both operations accept zero arguments, and their
  signatures use the same Rust types in the checker.
- PHP byte results that cannot be represented as UTF-8 become render errors.
  `php::sprintf_bytes` remains available for templates that need a list of
  bytes. PHP array results preserve key order and use a list for sequential
  keys. Array-valued `str::substr_replace` uses the core's indexed
  `PhpArray::insert` to preserve PHP key normalization and ordering.
- Fallible Carbon and PHP operations propagate the core's errors and the
  evaluator adds the call span. Date arithmetic returns a new value with the
  original locale and clock. Random identifiers use system entropy. Time-based
  identifiers use the render clock unless they accept an explicit date.
- Number formatting and spellout keep the first bridge's positional options,
  including ICU major version selection. Parse and spellout remain within the
  core's supported locales. PHP HTML encoding arguments are limited to UTF-8,
  the core's native string encoding.
