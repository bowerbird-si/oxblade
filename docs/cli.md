# CLI reference

The `oxblade` command converts PHP Blade views and language files, replays later view changes
and summarizes migration reports.

```sh
cargo install --locked oxblade-cli --version 0.5.0
```

Run `oxblade --help` or `oxblade <command> --help` for the argument list.

Commands reject symbolic links in destination directory paths and at output files. Updated files
replace regular outputs atomically. An explicit `--report` path selects its own destination and
is subject to the same checks.

## Convert templates

```text
oxblade migrate <src> --out <directory> [--config <file>] [--preset livewire] [--report <file>] [--diff <old>..<new>]
```

Pass a `.blade.php` file or a directory of views as `<src>`. The command writes `.blade.html` files
and initial `.blade.rs` view-model skeletons beneath the output directory. Review the `TODO` comments
before using the converted views. Existing skeletons are kept.

`--config` specifies the TOML mappings file. If you omit it, the command uses
`oxblade-migrate.toml` in the current directory when present. `--report` writes a JSON report.

A prop default supplies its value when omitted. For example, `@props(['size' => 40])` becomes
`@props(size = 40)`, so `size="2rem"` remains valid. The report notes untyped defaults. To declare a
scalar type when all callers agree, set the prop's name under `[types]` in `oxblade-migrate.toml`.

Explicit `collect(...)` keeps its collection result when its input is null, scalar or untyped.
Methods that return another collection keep that type. Item lookups and other untyped values
in escaped echoes use PHP echo formatting. Declare view-model collections as `"collection"`
under `[types]` so the converter can distinguish them from arrays and scalars.

Migration keeps sparse and reordered PHP collection keys. For example, an escaped echo of
`collect(['a', 'b'])->skip(1)` prints the JSON object `{"1":"b"}` before HTML escaping.
Calling `values()` explicitly makes it a list. Unsupported collection calls and overloads such
as `random()` or sorting an unknown comparison type report a `collection-method` TODO.
Offset reads on an untyped receiver use `php::offset_get`. The quiet forms for `??`,
`isset` and `empty` distinguish missing values from present values without changing Rust indexing.
A string offset selects one byte. If the result would not be UTF-8, decode it or pass the
intended value from the view model.

Array literals follow PHP 8.4 when assigning implicit indices after negative integer keys.
CSS array literals preserve positional numeric string keys such as `'00'` and `'1e3'`, and treat
interpolated keys such as `"text-{$color}"` as named conditions. A computed CSS key whose role
cannot be inferred, or an implicit index that depends on a computed key, is reported as pending.
Session-object operations and paginator mutations also remain pending so their side effects can
be moved to application code.

The converter parenthesizes map-valued PHP `match` arms and normalizes interchangeable PHP closers for
`@if`, `@isset`, `@unless` and `@empty(...)` blocks. An unclosed conditional is reported as pending
when the view has no other pending migration work.
Blade echoes in quoted component attributes are converted without rewriting the surrounding
Alpine or JavaScript code. CSS at-rules and arguments to unregistered directives stay literal.
To translate arguments to application extensions, list their exact names without the leading
`@` in `oxblade-migrate.toml`:

```toml
[extensions]
directives = ["money"]
conditions = ["weekend"]
include_aliases = ["fixtureRow"]
closures = ["capture"]
```

Names are case-sensitive. A condition entry covers `@weekend`, `@unlessweekend`,
`@elseweekend` and `@endweekend`. A `closures` entry covers `@<name>(...)` through
`@end<name>`, translating PHP `$name` parameters and default expressions in the opener header
into oxblade identifiers (named PHP arguments in closure headers produce a `TODO`). This
configuration translates calls, not implementations. Register the corresponding extensions
separately in the Rust application. For a PHP directive that consumes custom syntax instead of
expressions, port its calls by hand.

A generated `php::` call must exist in the engine's built-in function table. Missing functions
produce a `php-function` TODO and count as pending. The built-in `php::preg_match(pattern, subject)`
returns PHP's match status. Calls that use PHP's by-reference captures argument also produce a
TODO so the match and its captures can be supplied by the view model. The current PCRE adapter
reports an error for the `A` and `D` modifiers.

```sh
oxblade migrate legacy/views --out resources/views --report migration.json
```

In a Git checkout, pass `--diff OLD..NEW` to replay the upstream PHP Blade changes between two
commits onto views you have already migrated. Use the source and output directories for that
migration. The command exits unsuccessfully if the replay has conflicts.

### Rename extension calls

Use `[extensions.rename]` to change extension names without editing templates by hand.

```toml
[extensions.rename.tag_namespaces]
legacy = "widgets"

[extensions.rename.directives]
oldBadge = { to = "badge", arguments = {} }
oldMount = { to = "mount", arguments = { maps = [2] } }
oldStyles = { to = "widgetStyles" }
```

Names are exact and case-sensitive. Tag renames change the namespace on opening, closing and
self-closing tags. Bound PHP attribute expressions are migrated as on Blade component tags.
Omit `arguments` to keep a directive's arguments as written. Set `arguments = {}` to translate
PHP expressions. Set `maps` to one-based argument positions whose literal arrays must become maps,
including empty arrays. Nested arrays use the ordinary expression rules. A nonliteral value at a
map position still needs to supply a map at runtime.

### Migrate from Livewire to Oxwire

```sh
oxblade migrate resources/views --out next/resources/views --preset livewire --report migration.json
```

You can instead set `preset = "livewire"` at the top level of `oxblade-migrate.toml`, before any
tables. An explicit `--preset` takes precedence. App entries in `[extensions.rename]` add to or
override individual preset entries. For `--diff`, a CLI preset applies to both revisions.
Without an explicit preset, the CLI does not look for Livewire or load its renames.

The preset renames `<livewire:…>` to `<oxwire:…>`, including `<livewire:slot>`. It converts
`@livewire('counter', ['count' => 5])` to `@oxwire('counter', { count: 5 })`, and renames the
asset directives to `@oxwireStyles`, `@oxwireScripts` and `@oxwireScriptConfig`.
Existing expression translation handles `$this->prop` as `this.prop`. The preset does not rename
`wire:` or Alpine `x-` attributes, or translate their JavaScript.

This only migrates templates. Register the target components and directives in your Rust
application and review the report alongside the
[Oxwire migration guide](https://github.com/bowerbird-si/oxwire/blob/main/docs/migrating-from-livewire.md).

## Export language files

```text
oxblade lang <src> --out <directory>
```

Pass the Laravel language directory as `<src>`. The command exports the PHP group files at
`<src>/<locale>/<group>.php` to JSON dictionaries and copies the top-level locale JSON files.
Each PHP group file must return a static array.

```sh
oxblade lang legacy/lang --out lang
```

## Read a migration report

```text
oxblade report <json>
```

Pass the JSON file produced by `migrate --report`. The command prints a Markdown summary to
standard output.

```sh
oxblade report migration.json
```

## Check untrusted templates in Laravel apps

Applications using `oxblade-laravel` expose `blade:check --restricted <file>...` to check explicit
template files against `RestrictedPolicy::v1()`:

```sh
cargo run -- blade:check --restricted templates/welcome.blade.html templates/receipt.blade.html
```

Each file is read up to the 64 KiB restricted source cap and validated through a standalone
`RestrictedEnvironment::check_str` instance that does not inherit the application's render engine,
view finder, callbacks or custom registrations. The command reports the first rejection per file
prefixed with a bounded file label and exits nonzero if any file fails. Passing proves policy
admission, not that a particular runtime JSON payload matches the template's expected types or
evaluation budget. Ordinary `blade:check` (without `--restricted`) continues to check the
application's linked view models.
