# Templates and expressions

Learn oxblade's template syntax, control-flow directives, Rust-style expression rules, built-in collections and string, number, date and translation helpers.

## Echoes, comments and literal blocks

| Syntax | Behaviour |
| --- | --- |
| `{{ expr }}` | HTML-escapes ordinary text (double-encoding controlled by `Options::double_encode`, on by default). Passes trusted `oxblade::Html` through unescaped. `None` prints nothing; booleans print `true` or `false`. In a plain-text render, such as a mail text body, ordinary text is written without HTML escaping. |
| `{{{ expr }}}` | Legacy escaped echo; always double-encodes ordinary text even when `double_encode` is disabled. Like `{{ }}`, it skips HTML escaping in a plain-text render. |
| `{!! expr !!}` | Raw echo. Accepts **only trusted values or `None`**: `Html`, and markup the engine itself produced, such as rendered slots and attribute bags. Passing an ordinary `String` fails at render time. |
| `{{-- comment --}}` | Stripped from rendered output and never sent to the browser. |
| `@verbatim … @endverbatim` | Emits the body untouched (useful for Vue, Mustache or client-side template braces). |
| `@{{ expr }}` / `@@if` | Escapes a single echo or directive so Blade leaves it literal. |

To echo trusted markup in `{!! body !!}`, construct `oxblade::Html::new(...)` on a typed view model or call `view.with_html("body", laravel::view::Html::raw(...))` in Laravel. Plain strings are never accepted by `{!! !!}`.

## Conditionals and switches

Conditions in `@if`, `@elseif` and `@unless` require a strict `bool`; integers, strings and `None` do not coerce implicitly.

```blade
@if (user.verified && posts.len() > 0)
    <p>{{ posts.len() }} published posts</p>
@elseif (user.verified)
    <p>No posts yet.</p>
@else
    <p>Verify your email first.</p>
@endif

@unless (account.suspended)
    <a href="/billing">Manage billing</a>
@endunless
```

- `@isset(a, b) … @endisset` runs when every listed operand is defined and non-null.
- `@empty(x) … @endempty` uses Blade's emptiness test (null, empty string, empty list/map, `false`, `0`), not strict boolean evaluation.
- `@switch(expr)` matches `@case(expr)` using engine equality and falls through until `@break` or `@endswitch`:

```blade
@switch (order.status)
    @case ('paid')
    @case ('shipped')
        <span class="badge-ok">Confirmed</span>
        @break
    @case ('cancelled')
        <span class="badge-err">Cancelled</span>
        @break
    @default
        <span class="badge-muted">Pending</span>
@endswitch
```

`@break` and `@continue` accept no argument, a `bool` (`false` skips the jump, `true` leaves one enclosing loop or switch), or a positive integer depth (`@break(2)`).

## Loops and the `loop` variable

```blade
@foreach (post in posts)
    <article>{{ loop.iteration }}. {{ post.title }}</article>
@endforeach

@foreach ((key, value) in metadata)
    <dt>{{ key }}</dt><dd>{{ value }}</dd>
@endforeach

@forelse (item in items)
    <li>{{ item.name }}</li>
@empty
    <li>Nothing here yet.</li>
@endforelse

@for (i in 0..5)
    <span>{{ i }}</span>
@endfor

@let(mut remaining = count)
@while (remaining > 0)
    <span>{{ remaining }}</span>
    @code(remaining -= 1)
@endwhile
```

View data is read-only, so copy a value into a mutable local with `@let(mut ...)` before a loop changes it.

In `@foreach` and `@forelse`, a two-element tuple `(key, item)` binds the map key or list index and the item value. Both loops bind `loop` with ten properties (`@for` and `@while` do not create a new `loop`):

| Field | Meaning |
| --- | --- |
| `loop.index` | Zero-based iteration index (`0`, `1`, …) |
| `loop.iteration` | One-based iteration count (`1`, `2`, …) |
| `loop.remaining` | Items left after the current item |
| `loop.count` | Total number of items |
| `loop.first` / `loop.last` | `true` on the first or last item |
| `loop.even` / `loop.odd` | Parity based on `loop.iteration` |
| `loop.depth` | Nesting level (`1` for the outer loop) |
| `loop.parent` | Outer `loop` value, or `None` at depth 1 |

## Rust-style expression language

Expressions between `{{ }}` and inside directives follow Rust syntax rather than PHP:

- **Literals:** `true`, `false`, `None`, `Some(expr)`, integer literals (`42`, `1_000`, `0xff`, `0b1010`), finite floats (`3.14`), single- or double-quoted strings, lists `[1, 2]`, tuples `(a, b)`, maps `{ title: 'Hi', 'aria-label': label, [dynamic_key]: val }`.
- **Access and optionals:** `user.name`, `items[0]`, `pair.0`, optional chaining `user?.profile?.bio`, `user?.avatar()`, `items?.[0]`, null coalescing `user?.name ?? 'Guest'`, checked unwrap `value?`, numeric parsing `raw.parse::<i64>()`.
- **Operators:** `!`, `-`, `as` numeric casts (`count as f64`), `* / %` (integer division stays integer), `+ -`, Boolean exclusive-OR `^`, `== != < <= > >=` (non-chaining), `&&`, `||`, right-associative `??`, ranges `0..n` and `0..=n`.
- **Conditionals and closures:** PHP's `cond ? a : b`, `?:` and infix pipes are not part of the expression grammar. Use Rust `if`/`else`, `match`, and closures `|x| expr` or `|a, b| { ... }`:

```blade
{{ if post.published { 'Live' } else { 'Draft' } }}
{{ match role { 'admin' | 'owner' => 'Full access', _ => 'Member' } }}
{{ scores.filter(|s| s >= 80).len() }}
```

- **Local bindings and `@code`:** Use `@let(total = price * qty)`, `@let(mut n: i64 = 0)`, `@unset(tmp)`, `@code(n += 1)` or `@code … @endcode` for local Rust-style statements (`let`, `let mut`, assignments, `for`, `while`, `break`, `continue`). `@php` and raw PHP tags are rejected with a parse error.
- **Imports and services:** `@use(str::limit as truncate)` aliases registered paths (it does not import arbitrary Rust crates). `@inject(clock: Clock)` resolves a service registered on the engine.

## Native methods, collections and built-in namespaces

Every value supports `.is_some()`, `.is_none()`, `.unwrap_or(default)` and `.to_string()`.

- **Strings:** `.len()` (UTF-8 bytes), `.is_empty()`, `.is_not_empty()`, `.to_lowercase()`, `.to_uppercase()`, `.to_ascii_lowercase()`, `.to_ascii_uppercase()`, `.trim()`, `.trim_start()`, `.trim_end()`, `.starts_with(...)`, `.ends_with(...)`, `.contains(...)`, `.split(...)`, `.split_once(...)`, `.replace(...)`, `.cmp(...)`, plus Laravel string methods (`str::limit`, `str::slug`, `str::headline`, `str::camel`, `str::snake`, `str::plural`, and more from [laravel-rust-format](https://oss.bowerbird.si/format/)).
- **Numbers:** `.abs()`, `.floor()`, `.ceil()`, `.round()`, `.min(...)`, `.max(...)`, `.clamp(...)`, `.pow(...)`, `.cmp(...)`, plus `number::` helpers (`number::format`, `number::currency`, `number::abbreviate`, `number::file_size`, `number::ordinal`, `number::percentage`, `number::spell`).
- **Lists and maps (collections):** `.len()`, `.is_empty()`, `.is_not_empty()`, `.get(key)`, `.contains_key(key)`, plus Laravel collection methods (`.filter(...)`, `.reject(...)`, `.map(...)`, `.flat_map(...)`, `.pluck(...)`, `.where(...)`, `.first(...)`, `.sole(...)`, `.sum(...)`, `.avg(...)`, `.group_by(...)`, `.key_by(...)`, `.sort_by(...)`, `.unique(...)`, `.chunk(...)`, `.take(...)`, `.skip(...)`, `.slice(...)`, `.flatten(...)`, `.join(...)`, `.rev()`, `.pipe(...)`, `.when(...)`, `.unless(...)`). Use `len()`, `rev()` and `join()` rather than PHP's `count()`, `reverse()` and `implode()`. Update methods return a new collection rather than mutating in place.
- **Built-in namespaces:** `str::`, `number::`, `arr::`, `collection::` (`collect(...)` is an alias for `collection::make`), and `php::` (explicit PHP-compatible coercions and functions emitted by `oxblade migrate` when PHP semantics are required).
- **Dates:** Call `date('2026-12-06')` or `now()` (requires a clock configured on the engine, automatic in Laravel) and invoke methods/properties on the returned date value (such as `now().year` or `.format('Y-m-d')`).
- **Core functions:** `e`, `nl2br`, `blank`, `filled`, `isset`, `empty`, `format`, `json`, `js`, `collect`, `__`, `trans`, `trans_choice`, `old`, `session`, `context`, `csrf_token`, `csrf_field`, `sprintf`, `number_format`, `round`, `date`, `now`.

## JSON, JavaScript, translations and fragments

- **JSON and JavaScript:** Use `@js(data)` inside `<script>` or double-quoted JS attributes (for example Alpine `x-data`) and `@json(data)` inside `<script>` or `<script type="application/json">`. See [Template safety](template-safety.md#choose-the-output-form-for-the-context) for flag rules and 53-bit JS integer precision.
- **Translations:** `{{ __('messages.welcome', { name: user.name }) }}` and `{{ trans_choice('messages.items', count) }}` return plain strings escaped by `{{ }}`. `@lang(...)` and `@choice(...)` emit raw output for Laravel compatibility; block `@lang('messages.welcome') … @endlang` also translates its body key when no argument list is supplied. Prefer escaped `{{ __(...) }}` whenever keys or replacements include user data.
- **Fragments:** Wrap a section in `@fragment('cart') … @endfragment` to render it in full pages and also select just that fragment in HTMX or partial responses (`view.fragment("cart")` in Laravel or `env.render_fragments(...)` in core). Selecting a fragment still executes the whole template and returns only the captured fragment bytes. A name that matches no fragment returns the entire rendered view instead, so check request-selected names against an allowlist (see [Template safety](template-safety.md#validate-view-and-fragment-selections)).
- **Debug directives:** `@dump(val)` and `@dd(val)` run only when debug directives are enabled (`EnvironmentBuilder::debug_directives(true)`, tied to `app.debug` in Laravel). `@dd` stops rendering with `ErrorKind::DebugAbort`.

## Next steps

- Compose layouts, stacks, includes and components in [Layouts, stacks and components](layouts-and-components.md).
- Wire forms, authentication and translations in [Forms, auth and Laravel](forms-and-laravel.md).
- See complete templates running end to end in the [Cookbook](cookbook.md).
