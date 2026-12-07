# Moving Blade views from PHP Laravel to Laravel for Rust

This guide moves one page, with its layout and a component, from a PHP Laravel app to a Laravel for Rust app that
renders with oxblade. The markup stays as it is; the PHP expressions inside it become Rust-style expressions, and the
data the page needs moves into a typed view model.

## What changes and what doesn't

Blade's markup and directives stay: `@extends`, `@section`, `@yield`, `@stack`, `@forelse`, components, slots and
attribute bags work as they do in Laravel, and oxblade renders the same HTML. What changes is the code between the
braces:

| PHP Blade | oxblade |
| --- | --- |
| `$post->title` | `post.title` |
| `@forelse ($posts as $post)` | `@forelse (post in posts)` |
| `Str::limit($text, 120)` | `str::limit(text, 120)` |
| `@props(['title', 'featured' => false])` | `@props(title, featured = false)` |
| `$attributes->class([...])` | `attributes.class([...])` |

Conditions must be booleans and nothing converts implicitly. Where a page needs PHP's exact behaviour, the `php::`
functions provide it; the migration command inserts them where it can't prove the Rust form is equivalent.

CSS keys in `@class`, `@style`, and the attribute bag's `class()` and `style()` follow
Laravel's numeric-string rule, separate from PHP array-key coercion. In
`@class({ '00': 'leading', '١': true })`, `'00'` contributes its value `leading` and
`'١'` contributes the named class. Positional scalars use PHP text formatting, so
`@class({ '0': true })` emits `class="1"`. Named entries in Rust Blade require a Boolean
condition. Use an explicit `php::boolval` when you need PHP truthiness.

## 1. Install the command

```sh
cargo install --locked oxblade-cli --version 0.3.6
```

## 2. Migrate the views

Take this page from a PHP app, `resources/views/posts/index.blade.php`:

```blade
@extends('layouts.app')

@section('title', 'Posts')

@section('content')
    <h1>{{ __('Latest posts') }}</h1>

    @forelse ($posts as $post)
        <x-card :title="$post->title" :featured="$post->views > 1000">
            <p>{{ Str::limit($post->excerpt, 120) }}</p>
            <a href="{{ route('posts.show', $post) }}">{{ __('Read more') }}</a>
        </x-card>
    @empty
        <p>{{ __('No posts yet.') }}</p>
    @endforelse

    <p>{{ trans_choice('{0} No comments|{1} One comment|[2,*] :count comments', $commentCount) }}</p>
@endsection
```

Its layout prints `{{ app()->getLocale() }}` in the `<html lang>` attribute, and `components/card.blade.php` is an
anonymous component with a `title` and a `featured` prop.

Run the command on the views directory:

```sh
oxblade migrate resources/views --out next/resources/views --report migrate-report.json
```

```text
3 files, 20 converted, 1 pending
```

The page converts completely:

```blade
@forelse (post in posts)
    <x-card :title="post.title" :featured="post.views > 1000">
        <p>{{ str::limit(post.excerpt, 120) }}</p>
        <a href="{{ route('posts.show', post) }}">{{ __('Read more') }}</a>
    </x-card>
@empty
    <p>{{ __('No posts yet.') }}</p>
@endforelse

<p>{{ trans_choice('{0} No comments|{1} One comment|[2,*] :count comments', comment_count) }}</p>
```

So does the component:

```blade
@props(title, featured = false)

<article {{ attributes.class(['card', 'card--featured' => php::boolval(featured)]) }}>
    <h2>{{ title }}</h2>
    {{ slot }}
</article>
```

A default shows only one value a prop can take, so the command doesn't fix `featured`'s type from it. Because the prop
is untyped, it keeps PHP's truthiness with `php::boolval`; step 3 declares the type and removes it.

The one pending item is the layout's `app()->getLocale()`. A Rust view can't call into PHP's service container, so the
command leaves a marker that fails loudly instead of guessing:

```blade
<html lang="{{ todo('static-call: map the service in [shared] or inject a Rust service with @inject. …') }}">
```

`migrate-report.json` lists every marker with its file, line and the original PHP.

PHP locals initialized in every branch of an `if` inside `@php` stay available after the
conditional. Integer addition, subtraction and multiplication keep integer results when both
operands are integers, including on the runtime path of an untyped component prop. Strict scalar
comparisons keep PHP's distinction between integers and floats. Check the report for numeric
coercion warnings, especially where callers pass numeric strings.

Since 0.3.4, converted arithmetic follows PHP's numeric-string rules. When an operand is a
string or its numeric type is unknown, the converter routes the operation through a `php::`
helper such as `php::add` or `php::div` instead of a native operator. The helpers accept
integer and floating numeric strings, keep integer numeric strings as integers and promote an
integer overflow to a float. A string that is not numeric, or has a non-numeric suffix such as
`'12px'`, is a render error, where Laravel would also fail. Compound updates such as `$n /= 2`
convert through the same helpers instead of leaving a pending marker. Converted scalar
comparisons, including `<=>`, compare numeric strings as numbers and keep PHP's byte comparison
for large numeric strings. Operators you write yourself in Rust Blade keep their strict rules.

An untyped component prop can be a loop bound without declaring its type in each view.
`@for($i = 0; $i < $rows; $i++)` becomes `@for(i in 0..php::numeric_bound(rows))`
when `rows` is untyped. The attribute `rows="2"` works directly and through an
`@include`. With `rows="2.5"` the loop runs three times. Do not use `php::intval`
here, since it would truncate the bound and lose an iteration. A declared integer bound
still generates `0..rows`. Non-numeric strings cause a render error instead of falling
back to PHP's string ordering. The loop's initial counter must be an integer. If
its type is unknown, declare it in `[types]` or supply an integer from the view model.

The converter supports `array_search` with loose or strict comparison of PHP-shaped values.
Use the view model for searches based on PHP object identity. Calls to `pow`, `array_merge`,
and `array_unique` stay pending. Compute their results in the view model or map an equivalent
in `[helpers]`.

CSS at-rules such as `@media` stay literal, as do calls to directives the converter doesn't know.
If the PHP application registers a directive, condition or include alias, list its exact name
under `[extensions]` in `oxblade-migrate.toml`. For example, with `directives = ["money"]`,
`@money($totalPrice)` becomes `@money(total_price)`. For `Blade::if('weekend', …)`, list
`conditions = ["weekend"]` to translate the condition and its `@unlessweekend` and
`@elseweekend` forms. For `Blade::include('row', 'fixtureRow')`, list
`include_aliases = ["fixtureRow"]` to migrate the data arguments. Register the equivalent
extensions in Rust. See the [CLI options](cli.md#convert-templates) for a complete example.

If the target uses different extension names, configure [renames](cli.md#rename-extension-calls).
For Livewire views, explicitly select [the Livewire preset](cli.md#migrate-from-livewire-to-oxwire)
to convert Livewire tags and directives to Oxwire spellings.

## 3. Map what the command can't know

Values that came from PHP services become shared data, and types the command couldn't infer from the template are
declared. Put both in `oxblade-migrate.toml` and run the command again:

```toml
[shared]
"app()->getLocale()" = "locale"
"ini_get('upload_max_filesize')" = "upload_max_filesize"

[helpers]
ini_get = "php_ini_get"

[types]
"posts[].views" = "int"
comment_count = "int"
featured = "bool"
```

PHP runtime queries such as `ini_get('upload_max_filesize')` can either be mapped to a Rust helper
under `[helpers]` or exposed as a precomputed value under `[shared]` in `oxblade-migrate.toml`.

```sh
oxblade migrate resources/views --out next/resources/views --config oxblade-migrate.toml
```

```text
3 files, 21 converted, 0 pending
```

The layout now reads `<html lang="{{ locale }}">`, and the component declares `@props(title, featured: bool = false)`
with a plain `'card--featured' => featured`. Your app shares `locale` with every view, for example from a
middleware with `laravel::view::share`.

An explicit `collect(...)` tells `migrate` the result is a collection even when its argument has
no declared type. Null becomes an empty collection, a scalar becomes one item, and lists and
keyed arrays retain their shape. For a collection supplied by the view model, declare it as
`"collection"` in `[types]`. The converter JSON-encodes the selected collection in an escaped
echo, including in ternaries, `??` and `?:`. Collection-returning methods such as `values()`,
`map()`, `filter()`, `sortBy()`, `keys()` and `merge()` keep that distinction through the chain.
If a branch selects null instead, the echo is empty.

`skip(1)` on `collect(['a', 'b'])` keeps the key `1`. Its JSON is `{"1":"b"}`, not `["b"]`.
The converter uses PHP-compatible helpers for supported filtering, slicing and chunking. These
keep the original keys until an explicit `values()`. Native Rust list methods still reindex.
Null-safe calls skip the operation and its arguments when the receiver is null.
The converter leaves a TODO for unsupported overloads, such as a filter callback that needs the
key or a sort whose PHP comparison cannot be inferred. Move those operations into the view
model, keeping or reindexing keys there as needed.

The converter emits `php::offset_coalesce(chars ?? None, '1') ?? 'fallback'` for
`$chars['1'] ?? 'fallback'`. The lookup uses the original key on maps, a canonical PHP integer key
on lists, and a byte offset on strings. Negative offsets count from the end of a string, not an
array. `isset` and `empty` use the corresponding PHP existence rules, including objects exposing
`offset_exists` and `offset_get`. Objects represented by maps or exposed fields use literal keys.
These helpers reproduce the read result, not PHP warnings about missing keys or offset coercions.
An isolated non-ASCII byte is not a valid oxblade string. A known such read is pending, and a
dynamic one reports a render error. Select or decode the byte in the view model.

An item selected by `first()`, `last()`, `get()` or an index normally uses PHP value
formatting. A selected chunk is itself a collection, so its escaped echo uses JSON, as does a
chunk bound by `@foreach`. Iteration or selection stays pending if the converter cannot
prove that the grouped items are collections, such as when a conditional also returns an
ordinary collection. Testing a PHP collection with `is_array` or strict identity comparison
stays pending because oxblade represents collections as lists or maps. Unsupported grouping
operations such as `split`, `groupBy`, and `partition` remain pending.

For a possible collection receiver, pass literal top-level keys to `except` and `only`.
Dotted and dynamic keys stay pending. In particular, Laravel's `except` may remove a nested
field. Collection `get` and `has` look for literal keys, and collection mutations such as
`forget` and `pull` stay pending.

Escaped echoes of untyped values use `php::echo`, so a selected `false` prints nothing and a
float keeps PHP's precision. Declare known scalar or collection types in `[types]` when you can.
Register an equivalent Rust display adapter for values with application-defined PHP display
handlers. Migrated escaped echoes keep the adapter and still escape its untrusted output.
A named slot object is truthy even when empty. Use a slot content method when testing its content.
Raw echoes still require trusted HTML.

The converter follows PHP 8.4 when it assigns implicit integer keys. In
`@class([-3 => 'head', 'auto', -2 => 'replaced'])`, the implicit key is `-2` and the later entry
replaces it, yielding `class="head replaced"`. Write out the keys or build the array in the view
model if a computed key would determine the next implicit index.

In `@class`, `@style` and the attribute bag's `class()` and `style()`, numeric **string** keys
are positional too. Re-run the converter for a PHP template such as
`@class(['00' => 'first', '1e3' => 'second'])`. An older migration can render `class="00 1e3"`.
The new migration preserves those keys in a map and renders `class="first second"`. A fixed
nonnumeric fragment in a computed key, such as `"text-{$color}"` or `"{$color}-dark"`, lets the
converter keep the key as a named condition. If the role is ambiguous, use a literal or prepare
the CSS text in the view model.

## 4. Write the view model

Next to each view the command writes a `.blade.rs` skeleton listing the data the template reads:

```rust
#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("posts.index")]
pub struct PostsIndexView {
    pub comment_count: i64,
    pub posts: Vec<serde_json::Value>,
}
```

Give the loose parts real types, and move the queries the PHP controller ran into the handler that builds the model:

```rust
use serde::Serialize;

#[derive(Serialize, oxblade::Shape)]
pub struct PostCard {
    pub id: u64,
    pub title: String,
    pub excerpt: String,
    pub views: u64,
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("posts.index")]
pub struct PostsIndexView {
    pub posts: Vec<PostCard>,
    pub comment_count: i64,
}

pub async fn index() -> laravel::Result<laravel::view::View> {
    let posts = load_posts().await?; // your query
    let comment_count = count_comments().await?;
    oxblade_laravel::view(PostsIndexView { posts, comment_count })
}
```

Typed models are what `blade:check` reads: it validates every template against the fields and types of the model that
renders it, so a renamed field or a wrong type fails in CI instead of on a page.

## 5. Translations

Convert the app's PHP language files to the JSON files the adapter loads:

```sh
oxblade lang lang --out next/lang
```

`__()`, `trans_choice()`, `@lang` and `@choice` then render from them with Laravel's replacements and plural rules.

## 6. Check and render

Register the engine (see [getting started](getting-started.md)), then check every view:

```sh
cargo run -- blade:check
```

The check reports any remaining marker, any field a template reads that the model doesn't have, and type mismatches
such as a non-boolean condition. When it passes, render the page and compare it with the PHP app's HTML. For the views
oxblade's conformance suite covers, the bytes match; [getting started](getting-started.md#when-something-renders-differently)
lists the documented differences.

## When PHP keeps changing

If the PHP app is still being developed while you migrate, replay its later changes onto the converted views instead of
converting again. In a Git checkout, pass the two commits:

```sh
oxblade migrate --diff OLD..NEW resources/views --out next/resources/views
```

The command converts the PHP changes between those commits and applies them to the views you already migrated. It
exits unsuccessfully if a change conflicts with an edit you made; see the [CLI reference](cli.md).
