# Security

What oxblade guarantees about the HTML, JavaScript and files a template touches, what it leaves to you, the
render limits, and how to report a problem. The design is in [`SPEC.md`](SPEC.md) ("Security", "Trusted
markup in view models", "Errors"); the proof is in `crates/oxblade/tests/wp17_*.rs`, the fuzz targets in
[`fuzz/`](../fuzz) and the conformance cases.

## The model

- **Templates are code you wrote.** oxblade isn't a sandbox for untrusted template authors: a template can
  loop, include, call helpers you registered and read every value you pass it. The limits below stop
  accidents, not an adversary who writes templates.
- **Data is untrusted.** A user's name, a forum post, a JSON column, a query string: whatever it holds, it
  must come out as the text it is and never as markup or code. Everything in "Guarantees" is about that.
- **View roots, the finder and the process are trusted.** A symlink inside a view root is followed. A custom
  `Loader` is as safe as its author makes it.

## Guarantees

Each line names the test that pins it. `wp17_output_safety.rs` runs every case against a table of tricky
inputs: quotes, angle brackets, ampersands, entities, backslashes, `</script>` in three spellings, `<!--`,
U+2028 and U+2029, NUL, control characters, attribute breakouts and template syntax inside data.

### Echoes

- `{{ expr }}` encodes `&` `<` `>` `"` `'` as `&amp;` `&lt;` `&gt;` `&quot;` `&#039;`, exactly as Laravel's
  `e()`, and encodes existing entities again (`&amp;` prints as `&amp;amp;`) unless the environment sets
  `double_encode: false`. Safe in element text and in double- or single-quoted attributes
  (`text_context_…`, `double_quoted_…`, `single_quoted_…`).
- Data never runs as template source: `{{ 1 + 1 }}`, `@if(…)` or `<x-card>` inside a value print as text
  (`data_never_runs_as_template_source`).
- A list or a map can't be echoed into markup; it is an error (`lists_and_maps_cannot_…`).
- Slot content, named slots, slot attributes, component attributes and props are encoded once, the same way
  (`slot_content_is_encoded_once`, `named_slots_…`, `component_attributes_and_props_…`,
  `the_attribute_bag_…`). As in Blade, slot content and attribute-bag values are `trim`med, so leading and
  trailing whitespace of user data disappears there. Merging a value read back from the bag
  (`attributes.merge({ x: attributes.get('y') })`) encodes it a second time, as Laravel does.
- `@class` and `@style` encode what they print.

### Trusted markup

- `{!! expr !!}` refuses a plain string with an error. Only `Html` values print raw: what `@json`/`@js`
  produce, slots, attribute bags, component output, `Value::html(…)` and (through the Laravel adapter)
  `oxblade::Html` fields (`raw_echo_refuses_every_plain_string_from_data`).
- **Trust can't be forged from data.** JSON carries no trust flag: no key, nested object or path record in
  `serde_json` data makes a string trusted (`trust_cannot_be_forged_from_json_data`). Trust is lost when a
  trusted value is rebuilt as a string (`trust_is_lost_when_…`). The adapter's per-view provenance record is
  covered by `crates/oxblade-laravel/tests/wp11_trust.rs`.

### JSON and JavaScript

- `@json(x)` uses Blade's default flags (`HEX_TAG | HEX_APOS | HEX_AMP | HEX_QUOT`): the output is ASCII, has
  no `<`, `>`, `&` or `'`, and decodes back to the input. `</script>` comes out as `<\/script>`.
  Safe in a `<script>` block, in `<script type="application/json">` and in a **single-quoted** attribute
  (`json_in_a_script_block_…`, `json_in_a_data_script_…`).
- `@js(x)` (Laravel's `Js::from`) prints a single-quoted JavaScript string, `JSON.parse('…')` or a bare
  literal. Its output has no `<`, `>`, `&`, no raw U+2028/U+2029 and no double quote, so it is safe in a
  `<script>` block and in a **double-quoted** attribute such as Alpine's `x-data="{ tab: @js(tab) }"`
  (`js_in_a_script_block_…`, `alpine_attributes_with_js_…`).
- Both decode back to the input for any JSON value; the fuzz target `json_js` checks this for arbitrary
  input.
- `@json` of a value nested deeper than 512 levels prints nothing, as Blade's non-throwing `@json` does on
  failure.

### Template names

- A view or component name is dot-separated segments of letters, digits, `-` and `_`; a namespace is one such
  segment. Slashes, backslashes, `..`, empty segments, NUL, spaces, drive letters, URLs and absolute paths are
  rejected before any file is touched, including names that come from data (`@include(name)`,
  `@each(name, …)`, `@extends(name)`, `<x-dynamic-component>`) and tag names (`<x-..secret>`)
  (`the_filesystem_loader_never_leaves_its_roots`, `view_names_chosen_by_data_…`,
  `component_tag_names_…`).
- A name resolves under a view root, a package namespace root or `vendor/<namespace>` under a view root,
  nowhere else.

### Environment, files, configuration

- The expression language has no function that reads the environment, the filesystem, the network or a
  process, and `php::` helpers are pure formatting. `env()`, `getenv()`, `file_get_contents()`, `std::env`,
  `std::fs`, `include_str!`, `shell_exec()`, `@php` blocks and `<?php` tags either fail to compile or print
  as plain text (`templates_cannot_read_the_environment_files_or_configuration`,
  `php_blocks_and_unknown_directives_never_execute`).
- In the Laravel adapter, `config(key)` reads only keys allowed with `BladeEngine::allow_config`. The default
  list is `app.name`, `app.env`, `app.url` and `app.debug`; `app.key` and everything else is an error.

### Limits

Every limit failure is an `oxblade::Error` of kind `ErrorKind::Limit` with the chain of views that led to it.
Set them through `Options { limits: Limits { .. }, .. }`.

| Limit | Default | Stops |
| --- | --- | --- |
| `depth` | 64 | Nested view renders: self-includes, mutual includes, recursive components and slots, `@extends` loops, `@each` recursion, includes by name from data |
| `output` | 8 MiB | Bytes written, including captured slots, sections and stacks nobody prints, and strings a method would build (`repeat`, `replace`) |
| `iterations` | 100,000 | Loop iterations across the whole render: endless `@while`, nested `@foreach`, huge ranges |
| `expansion` | 100,000 | Items in a collection a method creates or iterates (`sliding`, `cross_join`, `multiply`, `pad`, `flat_map`) |

Parser nesting needs no limit setting: 100,000 nested `@if`, loops, parentheses, lists, operators, prefixes,
method chains, components and `<div>`s end in a value or an error on a 2 MiB thread stack
(`crates/oxblade/tests/wp17_limits.rs`).

`oxblade` never panics on a template or on data: a failure is an `oxblade::Error` with a span and the view
chain. A panic is a bug; report it.

## What oxblade does not guarantee

- **HTML encoding isn't JavaScript encoding.** `@click="tab = '{{ key }}'"`, `x-data="{ a: '{{ a }}' }"` and
  `onclick="go('{{ id }}')"` are not safe: the browser decodes the entities before the script runs, so a value
  like `'; alert(1); '` escapes the string. Use `@js(key)`. The checker (`check`) warns (`script-attribute-echo`)
  for echoes in `x-*`, `:*`, `@*` and `on*` attributes (`an_html_echo_inside_a_javascript_attribute_…`,
  `the_checker_warns_…`).
- **`@json` in a double-quoted attribute breaks out**, because JSON's own quotes are `"`. Use a single-quoted
  attribute for `@json`, or `@js` in a double-quoted one. **`@js` in a single-quoted attribute breaks out** for
  the opposite reason.
- **Unquoted attribute values** (`<a title={{ v }}>`): markup is encoded, but a space ends the value and
  starts a new attribute (`onmouseover=…`). Always quote.
- **URLs.** `href="{{ url }}"` encodes the characters but doesn't check the scheme: `javascript:alert(1)`
  passes. Validate a URL from data before it reaches an `href`, `src` or `action`.
- **CSS and `<style>`.** Encoding doesn't make a value safe inside `style="…"` or a `<style>` block
  (`url(…)`, `expression(…)`, `}` closing a rule). Pass such values through an allow-list.
- **Raw output is yours.** `Html` built from untrusted text (`Value::html(user_input)`, `Html::new(…)`)
  is trusted by construction. Sanitize before wrapping.
- **Symlinks and custom loaders.** The filesystem loader follows symlinks inside a root. A custom `Loader`
  that builds paths from the name itself has to validate it.
- **Error pages.** Errors carry the template source, line and column, variable and field names. Show them
  only in debug mode.
- **Resource limits are approximate.** They bound output, iterations, depth and expansion, not wall-clock
  time or every intermediate value. The known gaps are listed next.

### Known issues

Found while writing the tests for WP17b. Each has an `#[ignore]`d test that fails today and passes once it is
fixed; remove the line when it is.

| Issue | Test |
| --- | --- |
| `pad_left`, `pad_right`, `pad_both` allocate the padded string before the output cap is checked: `'x'.pad_left(4000000000)` aborts the process (allocation failure), 10^10 takes minutes | `string_padding_is_checked_before_it_allocates` |
| `sprintf` widths and `number_format` precisions up to `i32::MAX` are built before the cap is checked: 1.5 GB takes 9 s and 24 s | `formatting_widths_are_checked_before_they_allocate` |
| `flat_map` and `flatten` build their whole result before the expansion limit is checked; a 100,000-item list aborts on allocation | `flat_map_and_flatten_are_checked_while_they_grow` |
| Operations that recurse over the data overflow a 2 MiB stack at about 2,000 levels of nesting: `flatten`, `dot`, `replace_recursive`, `==`, `contains`, `search`, `diff`, `intersect`, `sort`, `to_json`, `php::json_encode`. Parsed JSON is capped at 128 levels, so this needs a recursive Rust type | `*_over_deeply_nested_data` |
| The lexer scans to the end of the template for every unterminated opener: `{{ ` repeated n times costs O(n²) (24 KB takes 3.8 s in a debug build) | `unterminated_openers_are_lexed_in_linear_time` |

## Testing

- `cargo test -p oxblade --features dev-wp09,dev-wp12 --test wp17_output_safety --test wp17_limits`
- `cargo test … -- --ignored <name>` runs a known issue (some abort the test binary; cap memory with
  `ulimit -v` first).
- Fuzzing, on rz or in CI, never on the Pi: `fuzz/seed.py` fills `fuzz/corpus` from `conformance/cases`, then
  `RUSTC_BOOTSTRAP=1 cargo fuzz run <target> --fuzz-dir fuzz -- -max_len=16384 -timeout=30`. Targets:
  `lex_parse`, `expressions`, `render`, `escape`, `json_js`, `migrate_cli`. A crash lands in
  `fuzz/artifacts/<target>/`.
- An outside review of the escaping and the trusted-markup design is still due before 1.0.

## Reporting a problem

Report a vulnerability privately, not in a public issue: use "Report a vulnerability" under the repository's
Security tab on GitHub (`bowerbird-si/oxblade`). Send:

- the oxblade version or commit and, for the adapter, the Laravel for Rust version;
- the smallest template and data that show it, with the output you got and the output you expected;
- for a panic, abort or hang, the input and the limits in use.

A bug that only produces wrong HTML (not unsafe HTML) can go in a normal issue with a conformance case.
