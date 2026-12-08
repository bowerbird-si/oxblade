# Rust Blade: a Blade template engine for Laravel for Rust

The design plan is dated 4 December 2026. See [the work-package status](STATUS.md) for implementation
progress and [the 0.1.0 decision record](decisions/wp29.md) for the release API. Linear: GIN-2918 and
GIN-3064.

Rust Blade is our own template engine for [Laravel for Rust](https://laravel.com/rust/docs) (`laravel-rust`
0.2.0): **all of Laravel's Blade**, with Rust-style expressions instead of PHP. Every Blade feature has a Rust
Blade equivalent, ported as it is where Rust allows and adjusted where Rust needs another form; the
[parity matrix](#blade-parity) lists each one. It supports the migration of a production Laravel app and is designed
for other migrations as a public crate. "Rust Blade" is the working title; the crate name is
proposed under [name](#name) and needs the owner's approval.

The PHP Blade examples are adapted from production views or written for this plan. The pinned Laravel 13.39.0
oracle produces the expected bytes for the checked-in paired fixtures. The matrix records behaviour
and documented differences beyond those comparisons.

## Contents

- [Summary](#summary)
- [Goals and non-goals](#goals-and-non-goals)
- [A first look](#a-first-look)
- [Rust Blade by example](#rust-blade-by-example)
- [Syntax](#syntax)
- [Blade parity](#blade-parity)
- [Extending Rust Blade](#extending-rust-blade)
- [Where logic should go](#where-logic-should-go)
- [Architecture](#architecture)
- [Integration with Laravel for Rust](#integration-with-laravel-for-rust)
- [The upstream pull request](#the-upstream-pull-request)
- [Type checking](#type-checking)
- [Migration CLI](#migration-cli)
- [Testing](#testing)
- [Performance](#performance)
- [Versioning](#versioning)
- [Name](#name)
- [Licence, credits and the README](#licence-credits-and-the-readme)
- [Repository layout](#repository-layout)
- [Milestones and effort](#milestones-and-effort)
- [Risks](#risks)
- [Compared with rustblade and MiniJinja](#compared-with-rustblade-and-minijinja)
- [Reviews](#reviews)
- [Sources](#sources)

## Summary

- **All of Blade.** The owner's decision on 4 December 2026: Rust Blade supports everything Blade has, not only
  what the production views use. Every directive in Laravel 13's compiler (87, plus their `@end…` forms), every
  component feature, template inheritance, custom directives and conditions, `@inject`, `@use`, translations,
  authorization, view composers, pagination views and the mail Markdown components. Each is **Same** (Blade's
  syntax and bytes), **Adjusted** (ported with a Rust form, the reason written down), **Differs** (a
  deliberate change in output or behaviour, such as no I/O during rendering and single escaping), **Deferred**
  (waiting on the framework) or **Not applicable** (PHP code itself, PHP classes, packages outside
  `illuminate/view`). The [parity matrix](#blade-parity) lists every one.
- **Blade first, Laravel first, Rust first** ([principles](#blade-first-laravel-first-rust-first)).
  Markup and directives are Blade's, helpers are Laravel's, and the expression language is Rust's: conditions
  are `bool`, integer division is Rust's, and only integer range endpoints accept numeric strings
  implicitly. Other PHP semantics are explicit `php::` calls from `laravel-rust-format`, which the migration CLI inserts only where a migrated template needs
  them. `$city->name` becomes `city.name`, closures are `|c| c.score >= 80`, `@php` becomes `@code` with Rust
  statements, and following `main` (which keeps shipping PHP) stays a diff of single lines.
- **Byte-identical output is the target, proven case by case.** Blade's own output (whitespace, escaping,
  `@json`, `@js`, attribute bags) and Laravel's helpers match by design; a migrated template matches through
  the `php::` calls the CLI puts in. So the rewrite's full-HTML diff and parity crawl compare bytes. A conformance suite renders every case through real Laravel
  13 and through Rust Blade and requires the same bytes; a difference is a bug or a listed, reasoned exception.
- **An interpreter over a compiled instruction list, plus a type checker.** Templates are read at run time, so
  editing one needs no rebuild (hot reload in development, no compile cost on the Pi), and package views work
  when embedded. Type safety comes from `check`, which validates every template against the Rust view-model
  types (`Serialize` + `oxblade::Shape` structs) in CI. Generating Rust code from templates (Askama-style) was
  rejected: every template edit would recompile the app.
- **Where logic goes is a policy, not a limit.** A template can do what a Blade template does, short of PHP and
  I/O. The production app keeps database work and tested page logic in view models. Small presentation
  logic may stay in the template as `@code`.
- **Trusted HTML by provenance, not by a marker in the data.** `{!! !!}` prints only values the app marked
  as HTML in Rust; the engine learns which values those are from the typed view model for that one render,
  so nothing in serialized data can claim to be trusted.
- **`route()` doesn't wait for upstream.** The app keeps its PHP route names through an alias table that maps
  each name to a handler and calls the framework's public, typed `laravel::url::route`. The upstream change
  makes `route("module::handler")` work without a table, as it does in MiniJinja, for everyone else: issue
  [laravel/rust-framework#784](https://github.com/laravel/rust-framework/issues/784) and its pull request
  ([upstream](#the-upstream-pull-request)).
- **Runs beside MiniJinja.** App views are `.blade.html`; the framework's mail and error views stay `.html`.
- **A migration CLI** converts PHP Blade into Rust Blade. With the full expression language most PHP converts
  automatically; what can't (PHP's I/O, app classes without a Rust port) is marked `RUST-BLADE-TODO`. It
  writes a report, and can re-apply a later PHP change to an already-migrated view (diff mode), which is how
  the rewrite branch follows `main`.
- **Build fresh, credit what we borrow.** `rustblade` is the right shape but differs in whitespace, value
  model and speed (2 to 2.7 times MiniJinja's time on loops, includes and components) in ways that go to its
  core, and it deliberately leaves out arithmetic and much of Blade. Ideas and test cases we take from it and
  from `blade-syntax` are credited.
- **Effort: 26 to 37.5 focused weeks** for the view stack: the engine 16.5 to 23.5 (including `check`, the
  collection library and the Laravel features), the migration CLI 4.5 to 6.5, the upstream pull request 0.5
  to 1, the rest of the formatting package and its `php` helpers 3 to 4.5 (`laravel-rust-format` already exists), and the mail
  Markdown components 1.5 to 2. Full parity adds about 12 to 16.5 weeks to the migration-only plan (14 to 21).
  About 10.5 to 14 of them come before the rewrite's P1: 6 to 8 weeks of calendar time with two streams.
  These are hypotheses until M0's measured sample, and the reviewers' range goes higher (Fable: 30 to 45).
- **Full parity is a product decision.** The app uses few of the extra features (no `@extends`, `@component`,
  `@use`, `@inject`, `@aware` or `@fragment` today, 5 translation calls, 1 `@can`); they serve the public crate.
  The plan keeps those features off the migration's critical path and assumes no savings from them.
- **The migration may get smaller.** The production views make about 2,370 method calls (209 distinct names), 570 static
  calls (102 distinct) and hold 421 `@php` blocks. With the full language, call sites convert as they are; the
  work becomes one Rust function per distinct model method or app class (an estimated 150 to 250), plus the
  few blocks that query the database (8 of the 293 multi-line ones). The migration-only plan expected 1,500 to
  2,500 hand-edited sites. That may save 4 to 8 focused weeks in P1 to P3; M0 measures it before anyone counts
  on it.

## Goals and non-goals

**Goals**

1. Every Blade feature of Laravel 13 (`illuminate/view`): all directives, components, inheritance, stacks,
   includes, fragments, the `BladeCompiler` API apps extend it with, and the view features Blade templates
   rely on (shared data, composers, `View::first`, `View::exists`). A feature is ported as it is, or adjusted
   with a written reason; [Blade parity](#blade-parity) is the contract and the conformance suite proves it.
2. Rust's expressions with Rust's semantics: no `$`, `.` for fields, Rust operators, closures and method
   names, `bool` conditions, `if … { } else { }` as an expression, `match`, Rust `for … in` loops and
   ranges, `@code` blocks of Rust statements, snake_case names. PHP semantics use explicit `php::`
   helpers, except for numeric strings at integer range bounds.
3. Output byte-identical to PHP Blade for the same template and data, proven by a conformance suite against
   real Laravel 13.
4. Safe by default: `{{ }}` escapes exactly as Laravel's `e()`; `{!! !!}` prints only HTML marked as trusted
   in Rust; a missing key is an error unless guarded with `??` or `?.` (as Laravel, which turns PHP's
   undefined-variable warning into an exception).
5. Hot reload in development: edit a template, refresh the browser.
6. `check`: a CI step that validates templates against the view-model types, components' props, helper and
   method signatures, closures and route names, with errors at file, line and column.
7. Fast: within 1.3 times MiniJinja's time on loops, includes and components (the M0 gate), aiming for
   parity. MiniJinja is a mature VM; beating it is a hope, not a promise.
8. A drop-in `laravel::view::Engine` that runs beside MiniJinja.
9. A migration CLI tested on 490 production views and on a public corpus of 879 Blade templates.

**Non-goals**

- Running PHP. `@php` blocks become `@code` blocks of Rust statements; the migration CLI translates them.
- I/O during rendering: no database, no HTTP, no cache, no files in templates. Rendering is synchronous and
  the framework's database is async; helpers, methods and injected services are synchronous and pure. This is
  the one place Blade can do more: an Eloquent query inside `@php` becomes a view-model field.
- Packages outside `illuminate/view`: Livewire, Volt, Flux. Inertia's `@inertia` directives follow later
  through the framework's own Inertia support.
- Templates written by end users (a CMS). The engine is for developers' templates.
- Streaming responses in version 0.1 (Blade doesn't stream either).

## Blade first, Laravel first, Rust first

The owner, 4 December 2026: the engine should make porting from PHP Blade easy, but it is a Rust engine, and it
must not bend Rust towards PHP's oddities. So the plan separates three layers:

| Layer | Follows | Examples |
| --- | --- | --- |
| **Markup and directives** | Blade, exactly, bytes included | Components, slots, stacks, inheritance, the attribute bag, `e()` escaping, `@json`/`@js`, whitespace |
| **Helpers** | Laravel's API and output | `route()`, `__()`, `number_format`, `Str`, `Number`, Carbon's formats, collection method names (`pluck`, `group_by`, `sort_by`) |
| **The expression language** | Rust | Conditions are `bool`; `7 / 2` is `3`; floats print with Rust's `Display`; `==` is strict; lists are lists; no implicit conversions |

**PHP's language oddities are opt-in and visible.** Truthiness, `7 / 2 == 3.5`, loose `==`, `(int) '12abc'`,
`echo 0.1 + 0.2` printing `0.3`: none of them are in the language. Templates use explicit helpers such as
`php::echo(x)`, `php::boolval(x)`, `php::intval(x)`, `php::loose_eq(a, b)`, and `php::array_filter(xs)`
from the `laravel-rust-format` bridge. Migrated operators such as `php::sub(a, b)` and
`php::rel('<', a, b)` use the bridge's PHP numeric types and rules. The migration CLI inserts these
calls where it cannot prove the native form gives the same answer, so PHP semantics are visible in
the migrated template.

That keeps both promises: a new template reads like Rust, and a migrated one renders PHP's bytes.

## A first look

The library directory for one country, `resources/views/libraries/country.blade.php`, shows the whole idea: the
page shape stays, the `@php` block moves to a view model, expressions become Rust.

**PHP Blade (today, abridged)**

```blade
<x-layouts.app :visible-heading="true">
    <x-slot name="title">Libraries in {{ $country->name }} - Addresses &amp; Phone Numbers</x-slot>
    <x-slot name="description">{{ $localBranches->count() }} libraries in {{ $country->name }} from {{ $localNetworks->count() }} networks, with addresses and opening hours, plus branches that serve {{ $country->name }} remotely.</x-slot>

    @php
        $latestVerified = $localBranches->merge($remoteBranches)->max('last_verified_at');
        $summary = number_format($localBranches->count()).' '.Str::plural('branch', $localBranches->count()).' from '.number_format($localNetworks->count()).' '.Str::plural('network', $localNetworks->count());
        if ($remoteBranches->isNotEmpty()) {
            $summary .= ', plus '.number_format($remoteBranches->count()).' serving '.$country->name.' remotely';
        }
    @endphp

    <x-ui.page-header :title="'Libraries in '.$country->name" :badge="$country->code" :subtitle="$summary.'.'" :crumbs="[['Libraries', route('libraries.index')], [$country->name, null]]">
        @if ($latestVerified)
            <x-slot name="pills"><x-ui.pill icon="badge-check">Verified {{ \Illuminate\Support\Carbon::parse($latestVerified)->format('M Y') }}</x-ui.pill></x-slot>
        @endif
    </x-ui.page-header>

    <div class="ui-stack">
        <x-libraries.services :services="$libraryServices" :country="$country" />
        @if ($localNetworks->isEmpty() && $remoteBranches->isEmpty())
            <x-ui.panel><x-ui.empty title="No libraries listed" icon="landmark">No libraries or remote branches have been listed for {{ $country->name }} yet.</x-ui.empty></x-ui.panel>
        @else
            <x-libraries.directory :country="$country" :groups="$localNetworks" :remote="$remoteBranches" />
        @endif
    </div>

    @if ($localBranches->isNotEmpty())
        <x-structured-data :schema="\App\Library\DirectorySchema::directory($country, $localNetworks->flatMap(fn ($group) => $group['branches']))" />
    @endif
</x-layouts.app>
```

**Rust Blade (`resources/views/libraries/country.blade.html`)**

```blade
<x-layouts.app :visible-heading="true">
    <x-slot name="title">Libraries in {{ country.name }} - Addresses &amp; Phone Numbers</x-slot>
    <x-slot name="description">{{ local_branches.len() }} libraries in {{ country.name }} from {{ local_networks.len() }} networks, with addresses and opening hours, plus branches that serve {{ country.name }} remotely.</x-slot>

    <x-ui.page-header :title="format('Libraries in {}', country.name)" :badge="country.code" :subtitle="format('{summary}.')" :crumbs="[['Libraries', route('libraries.index')], [country.name, None]]">
        @isset(latest_verified)
            <x-slot name="pills"><x-ui.pill icon="badge-check">Verified {{ date(latest_verified).format('M Y') }}</x-ui.pill></x-slot>
        @endisset
    </x-ui.page-header>

    <div class="ui-stack">
        <x-libraries.services :services="library_services" :country="country" />
        @if (local_networks.is_empty() && remote_branches.is_empty())
            <x-ui.panel><x-ui.empty title="No libraries listed" icon="landmark">No libraries or remote branches have been listed for {{ country.name }} yet.</x-ui.empty></x-ui.panel>
        @else
            <x-libraries.directory :country="country" :groups="local_networks" :remote="remote_branches" />
        @endif
    </div>

    @if (!local_branches.is_empty())
        <x-structured-data :schema="schema" />
    @endif
</x-layouts.app>
```

**The view model and handler (Rust)**

```rust
use laravel::prelude::*;
use laravel::view::View;
use laravel_rust_format::core::{php::number_format, str};
use serde::Serialize;

/// The data `libraries.country` renders. `check` validates the template against these fields.
#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("libraries.country")]
pub struct LibraryCountry {
    pub country: CountryCard,
    pub summary: String,
    pub latest_verified: Option<jiff::civil::Date>,
    pub local_branches: Vec<BranchCard>,
    pub local_networks: Vec<LibraryNetwork>,
    pub remote_branches: Vec<BranchCard>,
    pub library_services: Vec<LibraryService>,
    pub countries: Vec<CountryOption>,
    pub schema: serde_json::Value,
}

pub async fn country(country: Country, finder: LibraryFinder) -> laravel::Result<View> {
    let directory = finder.country_directory(&country).await?;

    Ok(oxblade::view(LibraryCountry {
        summary: summary(&country, &directory),
        latest_verified: directory.latest_verified(),
        schema: directory_schema::directory(&country, &directory),
        country: country.into(),
        local_branches: directory.local,
        local_networks: directory.networks,
        remote_branches: directory.remote,
        library_services: directory.library_services,
        countries: CountryOption::all().await?,
    }))
}

/// "12 branches from 9 networks, plus 3 serving Portugal remotely", with PHP's exact number format.
fn summary(country: &Country, directory: &Directory) -> String {
    let (hosted, groups) = (directory.local.len(), directory.networks.len());
    let mut summary = format!(
        "{} {} from {} {}",
        number_format(hosted, 0),
        str::plural("branch", hosted),
        number_format(groups, 0),
        str::plural("network", groups),
    );
    if !directory.remote.is_empty() {
        summary += &format!(", plus {} serving {} remotely", number_format(directory.remote.len(), 0), country.name);
    }
    summary
}
```

The `summary` logic now has a unit test of its own (`1 branch from 1 network.` is what PHP renders for one
of each), and `check` fails the build if the template reads a field the struct doesn't have. With full
parity the `@php` block could also stay in the template as a `@code` block ([by example](#php-becomes-code));
The handler moves it into the view model so it can be tested independently.

## Rust Blade by example

Representative pairs: PHP Blade first, Rust Blade second, then the HTML both produce. The outputs were rendered
by Laravel 13 with the clock frozen at 2026-12-04 10:00. Examples without output need app classes or a
request and get conformance cases in M0. [Syntax](#syntax) includes examples adapted from production
components. [EXAMPLES.md](EXAMPLES.md) has 63 more.

### Arithmetic

```blade
@foreach ($shares as $item)
<li>{{ $item[0] }}: {{ round($item[1] / $total * 100, 1) }}% · {{ $item[1] * 2 }} · {{ intdiv($item[1], 3) }} · {{ $item[1] % 3 }}</li>
@endforeach
<p>{{ 7 / 2 }} · {{ 6 / 2 }} · {{ 2 ** 10 }} · {{ 10 / 4 * 2 }} · {{ 0.1 + 0.2 }}</p>
```

```blade
@foreach (item in shares)
<li>{{ item[0] }}: {{ round(item[1] as f64 / total as f64 * 100.0, 1) }}% · {{ item[1] * 2 }} · {{ item[1] / 3 }} · {{ item[1] % 3 }}</li>
@endforeach
<p>{{ 7.0 / 2.0 }} · {{ 6 / 2 }} · {{ 2.pow(10) }} · {{ 10.0 / 4.0 * 2.0 }} · {{ php::echo(0.1 + 0.2) }}</p>
```

```html
<li>Remote: 74% · 74 · 12 · 1</li>
<li>Office: 26% · 26 · 4 · 1</li>
<p>3.5 · 3 · 1024 · 5 · 0.3</p>
```

Numbers are Rust's, and the bytes still match. Integer division is Rust's, so PHP's `intdiv` is plain `/`
and a percentage casts first (`as f64`), as Rust code would. A float prints with Rust's `Display`, which
already prints `3.5`, `74` and `5` as PHP does. The one place they differ is the last echo: Rust prints
`0.30000000000000004` where PHP's `echo` rounds to 14 digits and prints `0.3`, so the migrated template asks
for PHP's behaviour by name, `php::echo(..)`. `**` is `pow`, here `2.pow(10)`.

### Strings

```blade
<a href="{{ '/places/'.$city->slug }}" title="{{ $city->name.', '.$city->country }}">{{ $city->name }} ({{ $city->rank.'/'.$total }})</a>
```

```blade
<a href="{{ '/places/' + city.slug }}" title="{{ city.name + ', ' + city.country }}">{{ city.name }} ({{ format('{}/{}', city.rank, total) }})</a>
```

```html
<a href="/places/lisbon" title="Lisbon, Portugal">Lisbon (3/412)</a>
```

`+` joins two strings, as Rust's `String + &str` does. A number on either side is an error, as in Rust
(PHP's `.` would convert it), so mixed values go through `format`; the migration CLI chooses from the types.

### Collections and closures

```blade
@php($top = $cities->where('country', 'Portugal')->sortByDesc('score')->take(2))
<p>{{ $top->pluck('name')->join(', ', ' and ') }} · avg {{ number_format($cities->avg('score'), 1) }} · {{ $cities->filter(fn ($c) => $c->score >= 80)->count() }} above 80</p>
<ul>
@foreach ($cities->groupBy('country') as $country => $group)
    <li>{{ $country }}: {{ $group->count() }} (best {{ $group->max('score') }})</li>
@endforeach
</ul>
```

```blade
@let(top = cities.where('country', 'Portugal').sort_by_desc('score').take(2))
<p>{{ top.pluck('name').join(', ', ' and ') }} · avg {{ number_format(cities.avg('score'), 1) }} · {{ cities.filter(|c| c.score >= 80).len() }} above 80</p>
<ul>
@foreach ((country, group) in cities.group_by('country'))
    <li>{{ country }}: {{ group.len() }} (best {{ group.max('score') }})</li>
@endforeach
</ul>
```

```html
<p>Lisbon and Porto · avg 80.3 · 3 above 80</p>
<ul>
    <li>Portugal: 3 (best 84)</li>
    <li>Spain: 1 (best 86)</li>
</ul>
```

Lists have Laravel's `Collection` and `Arr` methods by name, in snake_case, with Rust's semantics: `where`
compares strictly (Laravel's `whereStrict`), `sort_by` is stable, `group_by` keeps first-seen order, and
`filter` returns a renumbered list. Rust's own names win where both exist: `count()` is `len()`, `reverse()`
is `rev()`, and `fn ($c) => …` is `|c| …`. Where Laravel's loose `where` matters to a migrated template, the
CLI writes `where_by(|c| php::loose_eq(c.country, x))`.

### `@php` becomes `@code`

```blade
@php
    $summary = number_format($hosted).' '.Str::plural('mission', $hosted).' from '.number_format($groups).' '.Str::plural('country', $groups);
    if ($responsible > 0) {
        $summary .= ', plus '.number_format($responsible).' covering '.$country.' from abroad';
    }
@endphp
<p>{{ $summary }}.</p>
```

```blade
@code
    let mut summary = format('{} {} from {} {}', number_format(hosted), str::plural('mission', hosted), number_format(groups), str::plural('country', groups));
    if responsible > 0 {
        summary += ', plus ' + number_format(responsible) + ' covering ' + country + ' from abroad';
    }
@endcode
<p>{{ summary }}.</p>
```

```html
<p>1,204 missions from 1 country, plus 3 covering Portugal from abroad.</p>
```

`@code` holds Rust statements: `let`, `let mut`, assignment and `+=`, `if`/`else`, `for`, `while`, `break`,
`continue`. A name declared at the top of a block is visible until the end of the enclosing Blade block (the
template, an `@if` branch or a loop body), as PHP's variables are, but must be declared with `let` first and
with `let mut` to change. `@code(n -= 1)` is the one-statement form, `@let(x = …)` the one-binding form.

### Casts and conditionals

```blade
<h{{ (int) $level }}>{{ $title ?: 'Untitled' }}</h{{ (int) $level }}>
<span class="{{ $active ? 'is-on' : 'is-off' }}">{{ (string) $count }} · {{ (bool) $flag ? 'yes' : 'no' }} · {{ (int) '12abc' }} · {{ (float) '2.50' }}</span>
```

```blade
<h{{ level }}>{{ if filled(title) { title } else { 'Untitled' } }}</h{{ level }}>
<span class="{{ if active { 'is-on' } else { 'is-off' } }}">{{ count }} · {{ if php::boolval(flag) { 'yes' } else { 'no' } }} · {{ php::intval('12abc') }} · {{ '2.50'.parse::<f64>()? }}</span>
```

```html
<h3>Untitled</h3>
<span class="is-on">5 · no · 12 · 2.5</span>
```

`level` is typed `u8` in the view model, so the cast disappears. `if` takes a `bool`, so `$title ?: …` becomes
`filled(title)`, Laravel's own test. `(bool) '0'` and `(int) '12abc'` are PHP's conversions, written as
`php::` calls because Rust has neither; Rust's own parse is `'2.50'.parse::<f64>()`, where a failed parse
(`?`) is a render error naming the value. Rust has no `? :`; PHP's ternary becomes an `if` expression.

### Str, numbers and dates

```blade
<p>{{ Str::limit($title, 24) }} · {{ Str::of($slug)->replace('-', ' ')->title() }} · {{ ucfirst($word) }} · {{ strtoupper($code) }} · {{ sprintf('%05.1f', $score) }}</p>
<p>{{ \Illuminate\Support\Carbon::parse($published)->format('j M Y') }} · {{ \Illuminate\Support\Carbon::parse($published)->diffForHumans() }} · {{ now()->year }}</p>
```

```blade
<p>{{ str::limit(title, 24) }} · {{ slug.replace('-', ' ').title() }} · {{ php::ucfirst(word) }} · {{ code.to_ascii_uppercase() }} · {{ sprintf('%05.1f', score) }}</p>
<p>{{ date(published).format('j M Y') }} · {{ date(published).diff_for_humans() }} · {{ now().year }}</p>
```

```html
<p>The best parks for weeke... · Public Library Card · Lisbon · PT · 007.7</p>
<p>20 Nov 2026 · 2 weeks ago · 2026</p>
```

Every `Str` function exists twice: as `str::limit(s, 24)` (the diff from `Str::limit` stays one token) and as a
method on strings (`Str::of(..)->…` chains). `date(..)` makes a date value with Carbon's methods in
snake_case and PHP's format letters; `now()` reads the framework's clock, so tests can freeze it. Case
functions keep PHP's split: `strtoupper` and `ucfirst` are ASCII-only (`to_ascii_uppercase()`, `php::ucfirst()`),
`mb_strtoupper` and `Str::ucfirst` are Unicode (`to_uppercase()`, `str::ucfirst`); `"é"` differs between them. PHP
functions that templates use (`ucfirst`, `sprintf`, `in_array`, `implode`, `nl2br`, about 80) map to methods or
PHP-exact helpers. All of these come from the formatting package and are tested against PHP.

### Methods on your own types

```blade
<p>{{ $city->scoreFor('safety') }} · {{ $mission->label() }} @if ($user->isAdmin())· admin @endif</p>
```

```blade
<p>{{ city.score_for('safety') }} · {{ mission.label() }} @if (user.is_admin())· admin @endif</p>
```

```rust
#[oxblade::methods]
impl CityCard {
    /// `{{ city.score_for('safety') }}`
    pub fn score_for(&self, factor: &str) -> Option<f64> {
        self.scores.get(factor).copied()
    }
}
```

An Eloquent model's methods become methods on the view-model type, registered with `#[oxblade::methods]`.
The engine finds the method through the value's static type, which `check` and the compiler know from the view
model's `Shape`; it deserializes the receiver from the view data once per render and caches it. In a view
without a typed view model, a method name must be unique across registered types. Methods are synchronous; one
that would query the database is a view-model field instead.

### Loops

```blade
@for ($i = 1; $i <= 3; $i++)<b>{{ $i }}</b>@endfor
@php($n = 3)
@while ($n > 0)<i>{{ $n }}</i>@php($n--)@endwhile
@foreach ($rows as $row)
@foreach ($row as $cell)
{{ $loop->parent->iteration }}.{{ $loop->iteration }}={{ $cell }}@if (! $loop->last), @endif
@endforeach
@endforeach
```

```blade
@for (i in 1..=3)<b>{{ i }}</b>@endfor
@let(mut n = 3)
@while (n > 0)<i>{{ n }}</i>@code(n -= 1)@endwhile
@foreach (row in rows)
@foreach (cell in row)
{{ loop.parent.iteration }}.{{ loop.iteration }}={{ cell }}@if (!loop.last), @endif
@endforeach
@endforeach
```

```html
<b>1</b><b>2</b><b>3</b><i>3</i><i>2</i><i>1</i>1.1=a, 1.2=b2.1=c
```

C-style `@for` becomes a range: `0..n`, `1..=n`, `(0..n).step_by(2)`, `(1..=n).rev()`. The CLI converts the
canonical forms and marks the rest. The counter must start as an integer. A dynamic comparison
bound is explicit in migrated code (for example `0..php::numeric_bound(n)`). This preserves
PHP's comparison with numeric strings rather than truncating to an integer first.

### Template inheritance

The layout, `demo-layout.blade.php` (the Rust file is the same):

```blade
<html>
<title>@yield('title', 'Demo Site')</title>
<body>
    @section('sidebar')
        <p>Main sidebar</p>
    @show
    <main>@yield('content')</main>
    @hasSection('footer')<footer>@yield('footer')</footer>@endif
</body>
</html>
```

The page differs only in `{{ $name }}` against `{{ name }}`:

```blade
@extends('demo-layout')
@section('title', 'Lisbon')
@section('sidebar')
    @parent
    <p>City links</p>
@endsection
@section('content')
    <h1>{{ $name }}</h1>
@endsection
```

```html
<html>
<title>Lisbon</title>
<body>
                <p>Main sidebar</p>
        <p>City links</p>
    <main>    <h1>Lisbon</h1>
</main>
    </body>
</html>
```

### Includes and `@each`

```blade
<ul>
    @include('demo-row', ['label' => 'Rent', 'value' => $rent])
    @includeWhen($showFood, 'demo-row', ['label' => 'Food', 'value' => 320])
    @includeFirst(['missing-row', 'demo-row'], ['label' => 'Coworking', 'value' => 150])
    @each('demo-item', $tags, 'item', 'demo-empty')
    @each('demo-item', [], 'item', 'demo-empty')
</ul>
```

```blade
<ul>
    @include('demo-row', { label: 'Rent', value: rent })
    @includeWhen(show_food, 'demo-row', { label: 'Food', value: 320 })
    @includeFirst(['missing-row', 'demo-row'], { label: 'Coworking', value: 150 })
    @each('demo-item', tags, 'item', 'demo-empty')
    @each('demo-item', [], 'item', 'demo-empty')
</ul>
```

```html
<ul>
    <li>Rent: 1450</li>
        <li>Coworking: 150</li>
    <li>Coastal</li>
<li>Walkable</li>
    <li>Nothing yet</li>
</ul>
```

The `@includeWhen` that rendered nothing still leaves its indentation, and `@each` joins its items without
indenting them: rule W2 at work.

### Attribute bags

The component, `components/demo-button.blade.php`:

```blade
@props(['variant' => 'primary', 'href' => null])
@if ($href)
<a {{ $attributes->merge(['class' => 'btn btn-'.$variant])->except('type') }} href="{{ $href }}">{{ $slot }}</a>
@else
<button {{ $attributes->merge(['type' => 'button', 'class' => 'btn btn-'.$variant]) }}>{{ $slot }}</button>
@endif
```

```blade
@props(variant: String = 'primary', href: Option<String> = None)
@if (filled(href))
<a {{ attributes.merge({ class: 'btn btn-' + variant }).except('type') }} href="{{ href }}">{{ slot }}</a>
@else
<button {{ attributes.merge({ type: 'button', class: 'btn btn-' + variant }) }}>{{ slot }}</button>
@endif
```

The call site is the same in both:

```blade
<x-demo-button class="is-wide" wire:click="save" disabled>Save</x-demo-button>
<x-demo-button variant="ghost" href="/help" type="submit" :data-count="3">Help</x-demo-button>
```

```html
<button type="button" class="btn btn-primary is-wide" wire:click="save" disabled="disabled">Save</button>
<a class="btn btn-ghost" data-count="3" href="/help">Help</a>
```

### Class components

```php
class Alert extends Component
{
    public function __construct(public string $type = 'info', public ?string $message = null) {}

    public function isError(): bool { return $this->type === 'error'; }

    public function shouldRender(): bool { return $this->message !== null; }

    public function render(): View { return view('components.alert'); }
}
```

```rust
#[derive(Deserialize, oxblade::Shape)]
pub struct Alert {
    #[serde(rename = "type", default = "Alert::default_kind")]
    kind: String,
    message: Option<String>,
}

#[oxblade::component("alert")]
impl Alert {
    fn default_kind() -> String {
        "info".to_owned()
    }

    #[expose]
    fn is_error(&self) -> bool {
        self.kind == "error"
    }

    fn should_render(&self) -> bool {
        self.message.is_some()
    }
}
```

The template reads the component's fields and exposed methods: Blade's
`<div @class(['alert', 'alert-danger' => $isError()])>{{ $message }}</div>` becomes
`<div @class(['alert', 'alert-danger' => is_error()])>{{ message }}</div>`. A class component with no template
file returns one from `fn template() -> &'static str` (Blade's inline components); one with fields to inject
marks them `#[inject]`, taken from the framework's container (see `@inject` below for which services).

### Dynamic and legacy components

```blade
<x-dynamic-component :component="$kind" class="mt-4">Hi</x-dynamic-component>
@component('components.demo-alert', ['type' => 'error'])
    @slot('title') Oops @endslot
    Something went wrong.
@endcomponent
```

```blade
<x-dynamic-component :component="kind" class="mt-4">Hi</x-dynamic-component>
@component('components.demo-alert', { type: 'error' })
    @slot('title') Oops @endslot
    Something went wrong.
@endcomponent
```

```html
<div class="alert alert-info mt-4">Hi</div>
<div class="alert alert-error"><b>Oops</b> Something went wrong.</div>
```

### Stacks

```blade
@pushIf($maps, 'scripts')<script src="/vendor/maplibre.js"></script>@endPushIf
@prepend('scripts')<script src="/js/app.js"></script>@endprepend
@hasstack('scripts')<div id="scripts">@stack('scripts')</div>@endif
@hasstack('styles')<div id="styles">@stack('styles')</div>@endif
```

Rust Blade differs only in `@pushIf(maps, 'scripts')`. Both render:

```html
<div id="scripts"><script src="/js/app.js"></script><script src="/vendor/maplibre.js"></script></div>
```

### Forms and attribute directives

```blade
<form method="POST" action="/places/lisbon/feedback">
    @method('PUT')
    <input name="email" value="{{ $email }}" @class(['input', 'is-invalid' => $errors->has('email')]) @required(true) @readonly($locked)>
    @error('email')<p class="error">{{ $message }}</p>@enderror
    <select name="months">@foreach ([1, 3, 6] as $m)<option @selected($m === $months)>{{ $m }}</option>@endforeach</select>
    <button @disabled($locked) @style(['opacity: .5' => $locked, 'cursor: pointer'])>Send</button>
    <script>window.locked = @bool($locked);</script>
</form>
```

```blade
<form method="POST" action="/places/lisbon/feedback">
    @method('PUT')
    <input name="email" value="{{ email }}" @class(['input', 'is-invalid' => errors.has('email')]) @required(true) @readonly(locked)>
    @error('email')<p class="error">{{ message }}</p>@enderror
    <select name="months">@foreach (m in [1, 3, 6])<option @selected(m == months)>{{ m }}</option>@endforeach</select>
    <button @disabled(locked) @style(['opacity: .5' => locked, 'cursor: pointer'])>Send</button>
    <script>window.locked = @bool(locked);</script>
</form>
```

```html
<form method="POST" action="/places/lisbon/feedback">
    <input type="hidden" name="_method" value="PUT">    <input name="email" value="ana@" class="input is-invalid" required >
    <p class="error">The email field must be a valid email address.</p>    <select name="months"><option >1</option><option selected>3</option><option >6</option></select>
    <button  style="cursor: pointer;">Send</button>
    <script>window.locked = false;</script>
</form>
```

### Translations

```blade
<p>{{ __('Welcome back, :name', ['name' => $name]) }}</p>
<p>@choice('{0} No cities|{1} One city|[2,*] :count cities', $n) · {{ trans_choice('{0} No cities|{1} One city|[2,*] :count cities', 1) }}</p>
```

```blade
<p>{{ __('Welcome back, :name', { name }) }}</p>
<p>@choice('{0} No cities|{1} One city|[2,*] :count cities', n) · {{ trans_choice('{0} No cities|{1} One city|[2,*] :count cities', 1) }}</p>
```

```html
<p>Welcome back, Ana</p>
<p>14 cities · One city</p>
```

Register a shared dictionary with `EnvironmentBuilder::translator` and select each render's locale with
`RequestContext::locale`. A helper's locale argument takes precedence over the request locale. Escaped echoes
escape translated text. `@lang` and `@choice` write their resolved result as raw output for Blade compatibility.
This includes replacement values and the original key when a translation is missing. Use
`{{ __(key, replacements) }}` or `{{ trans_choice(key, count, replacements) }}` for dynamic keys and
replacements in HTML text or quoted attributes. To export Laravel language arrays to the JSON layout,
run `oxblade lang lang --out path/to/lang`.

`{ name }` is shorthand for `{ name: name }`, as in a Rust struct literal.

### Custom directives and conditions

```php
Blade::directive('money', fn ($e) => "<?php echo number_format($e, 2).' €'; ?>");
Blade::if('weekend', fn ($day) => in_array($day, ['Sat', 'Sun'], true));
```

```rust
blade
    .directive("money", "{{ number_format({0}, 2) }} €")?
    .condition("weekend", |day: &str| matches!(day, "Sat" | "Sun"))?;
```

```blade
<p>@money($price)</p>
@weekend($day)<p>Closed</p>@elseweekend('Sun')<p>Sunday</p>@else<p>Open</p>@endweekend
@unlessweekend($day)<p>Weekday</p>@endweekend
```

Rust Blade differs only in `@money(price)`, `@weekend(day)` and `@unlessweekend(day)`. Both render:

```html
<p>1,999.50 €</p>
<p>Sunday</p><p>Weekday</p>
```

### Auth, abilities, environment, session and context

```blade
@auth<a href="/profile">Account</a>@else<a href="/login">Sign in</a>@endauth
@can('update', $review)<a href="{{ route('feedback.edit', $review) }}">Edit</a>@endcan
@production<script defer src="/js/site.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
@context('tenant')<meta name="tenant" content="{{ $value }}">@endcontext
```

```blade
@auth<a href="/profile">Account</a>@else<a href="/login">Sign in</a>@endauth
@can('update', review)<a href="{{ route('feedback.edit', review) }}">Edit</a>@endcan
@production<script defer src="/js/site.js"></script>@endproduction
@session('status')<p class="flash">{{ value }}</p>@endsession
@context('tenant')<meta name="tenant" content="{{ value }}">@endcontext
```

The templates are the same; where the answers come from differs (see [the parity matrix](#blade-parity)):
`@can` reads abilities the handler checked, because the framework's policies may be async.

### `@inject` and `@use`

```blade
@inject('rates', 'App\Domain\Money\ExchangeRates')
@use('App\Shared\Support\IconMap')
<p>{{ $rates->convert(100, 'EUR', 'USD') }} · <span class="tint-{{ IconMap::tint($icon) }}"></span></p>
```

```blade
@inject(rates: crate::money::ExchangeRates)
@use(crate::support::icon_map)
<p>{{ rates.convert(100, 'EUR', 'USD') }} · <span class="tint-{{ icon_map::tint(icon) }}"></span></p>
```

`@inject` takes a service the app registered as already built (`app.instance(..)`) and calls its
`#[oxblade::methods]`. Rendering is synchronous and `laravel::resolve` is async, so a service built by a
factory, or one per request, is resolved in the handler and passed in the view model instead; `check` says
which. (The framework reads built services synchronously for its own helpers, `container::built`; while that
stays internal, the adapter takes the registered injectables once at boot.) `@use` aliases template paths.
Register a helper under its full path with `EnvironmentBuilder::helper` or `BladeEngine::helper`.
For example, importing `crate::support::icon_map` makes `icon_map::tint` resolve to the registered
helper `crate::support::icon_map::tint`.

### Pagination and debugging

```blade
{{ $cities->onEachSide(1)->links() }}
@dump($city)
```

```blade
{{ cities.on_each_side(1).links() }}
@dump(city)
```

`links()` renders the framework's paginator with Laravel's pagination views (Tailwind, Bootstrap, simple),
ported to Rust Blade in `oxblade-laravel`, or the app's own under `vendor/pagination`. `@dump` and `@dd` work in
debug mode only.

### What doesn't port

```blade
@php
    $recent = \App\Models\Review::where('city_id', $city->id)->latest()->take(3)->get();
@endphp
```

```blade
{{-- RUST-BLADE-TODO(io): a database query; move it to the view model as `recent_reviews`
@php
    $recent = \App\Models\Review::where('city_id', $city->id)->latest()->take(3)->get();
@endphp
--}}
```

A query, an HTTP call, the cache or the filesystem inside a template. The migration CLI marks it, and the view
model gets the field.

## Syntax

### Files and names

| | PHP Blade | Rust Blade |
| --- | --- | --- |
| File | `resources/views/places/show.blade.php` | `resources/views/places/show.blade.html` |
| Rendering | `view('places.show', $data)` | `view("places.show", data)` or `oxblade::view(model)` |
| Component | `resources/views/components/ui/panel.blade.php` | `resources/views/components/ui/panel.blade.html` |
| Package view | `billing::invoice` | `billing::invoice` (the framework's namespaces) |

`.blade.html` keeps the stem identical to the PHP file, gets HTML highlighting in every editor without a
plugin, and doesn't clash with Rust tooling (`rustblade`'s `.blade.rs` makes rustfmt and GitHub's language
detection treat templates as Rust). The framework's finder accepts an extension with a dot in it: it builds
`{name}.{extension}`.

### Echoes and escaping

`{{ expr }}` prints the value escaped exactly as Laravel's `e()` (`htmlspecialchars` with `ENT_QUOTES`,
UTF-8, double encoding on): `&` `<` `>` `"` `'` become `&amp;` `&lt;` `&gt;` `&quot;` `&#039;`. The
framework's MiniJinja formatter does the same (`laravel_core::html`); `rustblade` doesn't (`&#39;`). The
bytes must match. `{!! expr !!}` prints trusted HTML
unescaped and refuses a plain string.

PHP Blade:

```blade
<h1>{{ $name }}</h1>
<p title="{{ $name }}">{!! $bio !!}</p>
<p>{{ $missing ?? 'Unknown' }} · {{ $score }} · {{ $country?->name }}</p>
```

Rust Blade:

```blade
<h1>{{ name }}</h1>
<p title="{{ name }}">{!! bio !!}</p>
<p>{{ missing ?? 'Unknown' }} · {{ score }} · {{ country?.name }}</p>
```

With `name = "O'Reilly & <Sons>"`, `bio` = trusted `<em>Trusted</em> markup`, `score = 7.7` and
`country = None`, both render:

```html
<h1>O&#039;Reilly &amp; &lt;Sons&gt;</h1>
<p title="O&#039;Reilly &amp; &lt;Sons&gt;"><em>Trusted</em> markup</p>
<p>Unknown · 7.7 · </p>
```

Rules for printing:

- Strings print as they are; numbers and bools with Rust's `Display` (`7.7`, `5`, `0.30000000000000004`,
  `true`). `php::echo(x)` prints as PHP's `echo` does (`0.3`, `1.0E+25`, `1` for `true`, nothing for
  `false`); the CLI uses it where a migrated echo would otherwise differ.
- `None` prints nothing, as PHP's `null` does.
- `@bool(x)` prints `true` or `false`, as in Blade.
- Printing a list or a map is an error, as in PHP (`htmlspecialchars()` rejects an array).
- Trusted HTML is the framework's `Html` passed with `View::with_html`, the output of `@json`/`@js`, slots,
  attribute bags, component output, and `oxblade::Html` values inside view models (see
  [trusted markup](#trusted-markup-in-view-models)).

### Expressions

| What | PHP Blade | Rust Blade |
| --- | --- | --- |
| Variable | `$title` | `title` |
| camelCase variable | `$localBranches` | `local_branches` (the CLI renames; view models are snake_case) |
| Field | `$city->name`, `$city['name']` | `city.name`, `city['name']` |
| Index | `$crumb[0]` | `crumb[0]` (lists and tuples alike) |
| Optional chain | `$city?->country?->name` | `city?.country?.name` |
| Default | `$sub ?? 'None'` | `sub ?? 'None'` |
| Strings | `'a'`, `"a"` | `'a'` or `"a"` (both; no char type, no `$` interpolation: see `format`) |
| Literals | `null`, `true`, `[1, 2]`, `['a' => 1]` | `None`, `true`, `[1, 2]`, `{ a: 1, 'b-c': 2 }`, `{ name }` (shorthand), `(1, 'x')` |
| Comparison | `===`, `!==`, `==`, `<`, `<=>` | `==`, `!=`, `<`, `a.cmp(b)`: Rust's, between values of one type (PHP's loose `==` is `php::loose_eq(a, b)`) |
| Logic | `!`, `&&`, `\|\|`, `and`, `or`, `xor` | `!`, `&&`, `\|\|`, `a ^ b`, on `bool`s only |
| Conditional | `$a ? 'x' : 'y'`, `$a ? 'x' : null`, `$a ?: 'y'` | `if a { 'x' } else { 'y' }` (`a` is a `bool`), `if a { 'x' }` (no `else` gives `None`), `if filled(a) { a } else { 'y' }` |
| Arithmetic | `$a + 1`, `-`, `*`, `/`, `%`, `**`, `intdiv()` | Rust's: `a + 1`, `-`, `*`, `/` (integer division on integers), `%`, `a.pow(b)`; `as f64` to mix ([by example](#arithmetic)) |
| Concatenation | `'tone-'.$tone` | `'tone-' + tone` (two strings), or `format('tone-{tone}')` |
| Casts | `(int)`, `(float)`, `(bool)`, `(string)` | Rust's: `as` between numbers, `.to_string()`, `.parse::<i64>()` (with `?` for "a failure is a render error"); PHP's conversions as `php::intval(x)`, `php::floatval(x)`, `php::boolval(x)`, `php::strval(x)` |
| Closures | `fn ($c) => $c->score`, `function ($c) use ($y) { …; return …; }` | `\|c\| c.score`, `\|c, key\| { let x = …; x + y }` (captures by value; a `{` after `\|..\|` is a block, as in Rust, so a map body is written `\|c\| ({ a: c.x })`) |
| `match` | `match ($tone) { 'ok' => 'green', 'warn', 'bad' => 'red', default => 'grey' }` | `match tone { 'ok' => 'green', 'warn' \| 'bad' => 'red', _ => 'grey' }` (strict, as PHP's `match`; no arm matching is a render error, as PHP's `UnhandledMatchError`) |
| Building arrays | `$xs[] = $x`, `$a['k'] = $v`, `[$a, $b] = $pair` | in `@code`: `xs.push(x)`, `a['k'] = v`, `let [a, b] = pair` (on `let mut` bindings) |
| Computed keys | `[$key => $value]` | `{ [key]: value }` |
| Constants and enums | `Status::Active`, `$status->value`, `Foo::BAR` | `Status::Active` and `Foo::BAR` after `@use(crate::models::{Status, Foo})` (an enum serializes as its value, so `->value` drops away) |
| `compact('a', 'b')` | | `{ a, b }` |
| String interpolation | `"Hello {$name}"` | `format('Hello {name}')` |
| `new X(..)` | | not applicable: a helper or a view-model field |
| Ranges | `range(1, 5)` | `1..=5`, `0..n`, `(0..n).step_by(2)`, `.rev()`. Deliberate exception to Rust-first typing: integer range bounds also accept PHP numeric strings. Non-numeric strings are render errors. |
| Count | `count($xs)`, `$xs->count()` | `xs.len()` |
| Emptiness | `empty($x)`, `$xs->isEmpty()`, `filled($x)`, `blank($x)` | `blank(x)`, `xs.is_empty()`, `filled(x)` |
| Defined | `isset($x)` | `isset(x)` |
| Collection | `$xs->where('a', 1)->pluck('b')` | `xs.where('a', 1).pluck('b')` (every pure `Collection` and `Arr` method, snake_case) |
| String helpers | `Str::limit($s, 20)`, `Str::of($s)->slug()`, `mb_strtolower($s)` | `str::limit(s, 20)`, `s.slug()`, `s.to_lowercase()` |
| Number helpers | `number_format($n, 2)`, `Number::fileSize($b)` | `number_format(n, 2)`, `number::file_size(b)` |
| Date | `$published->format('M Y')`, `->diffForHumans()`, `now()` | `date(published).format('M Y')`, `.diff_for_humans()`, `now()` (Carbon's API in snake_case, PHP's format letters) |
| App method | `$city->scoreFor('safety')` | `city.score_for('safety')` (an `#[oxblade::methods]` method) |
| App static call | `\App\Shared\Support\IconMap::tint($icon)` | `icon_map::tint(icon)` after `@use(crate::support::icon_map)`, or a registered helper `icon_tint(icon)` |
| Service | `@inject('rates', Rates::class)`, `app(Rates::class)` | `@inject(rates: crate::money::Rates)` |
| Instance check | `$x instanceof Money` | not applicable: values are data; test a field (`x.kind == 'money'`) or a type the view model declares |

A numeric string range bound is parsed with PHP's numeric-string grammar. The range still yields
integers: it includes precisely the integers `i` with `i >= start` and `i < end` (or `i <= end` for
`..=`) using PHP's numeric comparison. For example, `0..'2.5'` yields 0, 1, 2. Strings parsed as
integers retain their full precision. Range expansion and iteration limits are unchanged. This
does not relax normal Rust-style comparisons or arithmetic.

The grammar, loosest first: `..`/`..=` (ranges), `??` (right-associative), `||`, `&&`, `==`/`!=` and
comparisons (non-associative: `a < b < c` is a syntax error), `^`, `+` and `-`, `*`, `/` and `%`, `as`, unary
`!` and `-`, postfix `.`, `?.`, `[ ]`, method calls and helper calls, primaries (literals, names, `( )`, `if`
expressions, closures, list, map and tuple literals). `??` binding looser than `||` is PHP's order; the rest is
Rust's. Division by zero, a bad index or a type mismatch is a render error, never a panic.

**Numbers follow Rust.** Integers are `i64`, floats `f64`. `7 / 2` is `3`; `7.0 / 2.0` is `3.5`; an integer
and a float don't mix without `as` (`count as f64 / total as f64`); overflow and division by zero are render
errors; `%` is Rust's remainder. `+` adds two numbers of one type or joins two strings, never a string and a
number (use `format`). `==` compares values of one type; comparing an integer with a float, or a string with a
number, is a `check` error, as it is a compile error in Rust.

What a migrated template needs from PHP, it gets explicitly, and the CLI decides from the types:

| PHP | Migrated Rust Blade |
| --- | --- |
| `$a / $b` with an untyped or string operand | `php::div(a, b)` |
| `$a / $b` on declared integers | `a as f64 / b as f64` |
| `echo` of a computed float (`0.1 + 0.2` prints `0.3`) | `php::echo(0.1 + 0.2)` |
| `'12.50' + 1` | `php::add('12.50', 1)` |
| `$a < $b` on strings or mixed scalar types | `php::rel('<', a, b)` |
| `$a <=> $b` on scalars | `php::spaceship(a, b)` |
| `$a == $b` across types, `"01" == "1"` | `php::loose_eq(a, b)` (or `==` when the CLI proves the types match and the values compare alike) |
| `(int) '12abc'`, `(bool) '0'`, `(string) true` | `php::intval('12abc')`, `php::boolval('0')`, `php::strval(true)` |

`@json` and `@js` print floats as Laravel's `json_encode` does (`0.30000000000000004`, `7.0`), since that is
the helper's output. Every helper with a PHP oracle is tested against it; PHP itself disagrees with itself
(`sprintf('%.2f', 2.675)` is `2.67`, `number_format(2.675, 2)` is `2.68`).

**Braces.** `{{{` always opens Laravel's legacy escaped echo, so an echo that starts with a map literal is
written `{{ { a: 1 }.len() }}`. After `if …`, `else` and `|..|`, a `{` opens a block, as in Rust; elsewhere it
opens a map literal, and `{ name }` is shorthand for `{ name: name }`. Map keys and field names may be Rust
keywords (`{ type: 'button', for: id }`), since HTML attributes often are.

**Echo boundaries.** Unlike PHP Blade's echo regex, which ends an echo at the first `}}`, the lexer reads
an echo as an expression: string literals, `{ }` blocks of `if` expressions and map literals may contain `}}`
(`{{ if a { 'x' } else { 'y' } }}`, `{{ format('{{a}}') }}`), and the echo ends at the first `}}` outside
them.

**Why `'…'` strings too.** Expressions often sit inside double-quoted attributes, as in
`:title="'Libraries in ' + country.name"`. Rust has no single-quoted strings, but HTML forces the choice, and
keeping PHP's quotes keeps the diff small.

**`format`** is string interpolation with Rust's placeholder syntax: `{}` positional, `{name}` for a
variable in scope (an identifier, as in Rust 2021), `{{` and `}}` for literal braces. Nothing else: no width,
no precision, no `{:?}`. Padding and precision go through `sprintf` (PHP-exact) or `number_format`, so Rust's
rounding can never meet PHP's in a template (`format!("{:.2}", 2.675)` gives `2.67`, PHP `2.68`). The format
string must be a literal, checked when the template compiles. A number prints as an echo prints it; `None`
formats as an empty string, so `format('tone-{tone}') => filled(tone)` is safe when `tone` is `None` (the
entry is skipped anyway). It returns a plain string, which `{{ }}` escapes.

**`@let`, `@code` and scope.** `@let(x = …)` binds one value; `@let(mut x = …)` one that may change.
`@code … @endcode` holds statements ([by example](#php-becomes-code)). Bindings live until the end of the
enclosing Blade block; `@unset(x)` ends one early. PHP's variables leak out of `@if` and `@foreach` blocks;
where a migrated template relies on that, the CLI hoists the `let` to the enclosing block.

**Methods** exist on built-in values and on app types that register them:

| Value | Methods |
| --- | --- |
| String | Rust's and PHP's (`len()` in bytes, as Rust's `len` and PHP's `strlen`; `str::length(s)` in characters, as Laravel's; `is_empty()`, `to_lowercase()`, `to_uppercase()`, `trim()`, `starts_with`, `ends_with`, `contains`, `replace`, `split`) and every `Str` method in snake_case (`limit`, `slug`, `title`, `headline`, `ucfirst`, `plural`, `after_last`, `mask`, `markdown`, …) |
| Number | `abs()`, `floor()`, `ceil()`, `round(p)`, `min(x)`, `max(x)`, `clamp(a, b)`, and `Number`'s (`format`, `file_size`, `percentage`, `currency`, `abbreviate`, `for_humans`, `ordinal`, `spell`) |
| List | every pure `Collection` method in snake_case (`map`, `filter`, `reject`, `where`, `where_in`, `first_where`, `pluck`, `key_by`, `group_by`, `sort_by`, `sort_by_desc`, `unique`, `chunk`, `take`, `skip`, `slice`, `sum`, `avg`, `min`, `max`, `contains`, `join`, `implode`, `map_with_keys`, `flat_map`, `partition`, `zip`, `merge`, `push`, `prepend`, `values`, `keys`, `reverse`, …) with `len()` for `count()` |
| Map | the same `Collection` methods where Laravel has them for keyed collections, plus `get(k)`, `contains_key(k)`, `keys()`, `values()`, `only([..])`, `except([..])` |
| Date | `date(x)` gives one: `format`, `translated_format`, `iso_format`, `diff_for_humans`, `to_date_string`, `to_iso_string`, `is_past`, `is_future`, `is_today`, `add_days`, `sub_months`, `start_of_month`, `year`, `month`, `day`, … |
| Option | `is_some()`, `is_none()`, `unwrap_or(v)` |
| Slot | `is_empty()`, `is_not_empty()`, `has_actual_content()`, `to_html()`, the string methods (on its HTML), `attributes` (see [named slots](#named-slots-and-slot-attributes)) |
| Attributes | Blade's whole `ComponentAttributeBag`: `class`, `style`, `merge`, `only`, `except`, `filter(\|v, k\| …)`, `where_starts_with`, `where_doesnt_start_with`, `that_start_with`, `only_props`, `except_props`, `prepends`, `get`, `has`, `has_any`, `missing`, `first`, `is_empty`, `is_not_empty` |
| Paginator | Laravel's methods (`links()`, `has_pages()`, `total()`, `first_item()`, `on_each_side(n)`, `url(n)`, …), rebuilt by the engine from the framework's serialized paginator (its fields and its precomputed `links` list; the framework's `Paginator` has none of these methods); `@foreach (city in cities)` iterates its `data` |
| Errors | `$errors`' API: `errors.has('x')`, `first('x')`, `get('x')`, `all()`, `any()`, named bags with `errors.bag('login')` |
| App type | its `#[oxblade::methods]` ([by example](#methods-on-your-own-types)) |
| Loop | fields, not methods: see [loops](#loops) |

**Collection keys.** Maps store integer keys as canonical decimal strings.
This applies to integer selector results from `group_by` and `key_by` and integer entries in
mixed PHP arrays emitted by the migration CLI. Map iteration and ordinary helper calls still
see those keys as strings. Oxblade's `sort_keys()` orders them as text, so `'10'` sorts before
`'2'`. The CSS helpers behind `@class`, `@style` and attribute bag `class()` and `style()`
treat keys matching PHP `is_numeric` as positional entries from 0.3.0. Examples include `'00'`, `'-1'`,
`'1e3'`, and integers beyond the signed 64-bit range. Positional values use PHP text
formatting, such as `true` becoming `1`. Nonnumeric keys, including `'١'`, still require
Boolean conditions in Rust templates. Attribute bag `merge()` and its callable form separately
reindex only canonical integer keys in merge order. The key `'01'` stays named in such a merge.

On a list, `group_by(selector, true)` indexes each group's items from zero. Laravel keeps
each item's original key. Use `group_by` on a map, or carry the original position in the item,
when a template needs it.

On a map, `chunk(n)` and `chunk(n, true)` preserve map keys. `chunk(n, false)` yields
lists indexed from zero. When the flag is dynamic, a chunk can be either shape. Iterate
over its entries or call `values()` to work with a list in either case.

On a numbered paginator, `get_url_range(start, end)` returns a page URL range with
integer page keys. It supports indexing, `get(page[, default])`, `contains_key(page)`,
`is_empty()`, `is_not_empty()`, `len()`, `keys()`, `values()` and iteration. Keys,
values and iteration follow the requested order, including descending ranges. On a
cursor paginator the method returns `None`.

### Missing values, `None` and conditions

- **A missing key is an error**: an undefined variable, a field that doesn't exist, an index out of range.
  The message names the template, line, column and the fields that do exist. Laravel does the same (it turns
  PHP's undefined-variable warning into an exception), and a typo must not render an empty string into
  53,000 pages.
- `a?.b` gives `None` when `a` is `None` or has no `b`. `a ?? b` is `Option::unwrap_or` with a guard for a
  missing key on its left; it never hides a type error.
- **Conditions are `bool`**, as in Rust: `@if`, `@unless`, `&&`, `||`, `!`, `@class` and `@checked` take a
  `bool`, and anything else is a `check` error with a fix-it. For the questions PHP's truthiness answered,
  use Laravel's helpers and Rust's methods, which say what they mean:
  - `isset(x)` (present and not `None`), `@isset(x)`;
  - `filled(x)` and `blank(x)`, Laravel's: `None`, `''`, whitespace-only strings and empty lists are blank;
    `0`, `false` and `'0'` are filled;
  - `x.is_some()`, `x.is_empty()`, `n != 0`, Rust's;
  - a slot is a value, never `None` once passed: `slot.is_empty()` or `slot.has_actual_content()`.
- **Migrated conditions.** The CLI turns `@if ($title)` into `@if (filled(title))` for a string or a list,
  `@if (count != 0)` for a number, `@if (flag)` for a `bool`, and `@if (php::boolval(x))` only where PHP's
  rule differs from `filled` and the difference can matter (`'0'`, `0`, `0.0`). `$a ?: $b` becomes
  `if filled(a) { a } else { b }`, `empty($x)` becomes `blank(x)`.
- **Decimals.** PHP's decimal columns arrive as strings (`'12.50'`). Keep money and decimals as formatted
  strings or a decimal type printed through `number_format`; don't compute on them in the template.

### Helpers and formatting

Helpers are functions with Rust paths. The engine ships the framework's helpers; the formatting crate ships
PHP-exact formatting; the app registers its own.

| Group | Helpers |
| --- | --- |
| Framework | `route(name, params)`, `url(path)`, `asset(path)`, `vendor_asset(ns, path)`, `vite(..)`, `csrf_token()`, `csrf_field()`, `old(name, default)`, `session(key)`, `error(field)`, `feature(name)`, `head()`, `csp_nonce()`, `config(key)` (an allow-list) |
| Formatting (PHP-exact) | `number_format(n, decimals, point, separator)`, `round(n, precision)`, `str::plural(word, n)`, `str::limit(s, n, end)`, `str::headline(s)`, `str::slug(s)`, `str::ucfirst(s)`, `php::ucfirst(s)` for PHP’s ASCII-only variant, `str::after_last(s, x)`, `number::file_size(bytes)`, `number::currency(n, code)`, `number::percentage(n)`, `date(d).format(php_format)`, `date(d).diff_for_humans()`, `date(d).to_iso_string()` (one form; the CLI emits it) |
| Encoding | `json(v)` (as `@json`), `js(v)` (as `@js`) |
| App | functions registered with `EnvironmentBuilder::helper` or `BladeEngine::helper`, such as `icon_tint(icon)`, `flag_url(code)` |

**Formatting must match PHP byte for byte.** The production views call `number_format` 777 times, and Rust's
rounding is not PHP's: PHP rounds half away from zero after a pre-rounding step, Rust's `format!` rounds the
binary value. PHP Blade:

```blade
<p>{{ number_format($n) }} {{ Str::plural('mission', $n) }} · {{ number_format($price, 2) }} · {{ number_format(2.675, 2) }} · {{ number_format(1.005, 2) }}</p>
<p>{{ Str::limit($text, 20) }} · {{ round($score * 10) / 10 }}</p>
```

Rust Blade (`round(n, 1)` replaces PHP's `round($score * 10) / 10`, which also works as written):

```blade
<p>{{ number_format(n) }} {{ str::plural('mission', n) }} · {{ number_format(price, 2) }} · {{ number_format(2.675, 2) }} · {{ number_format(1.005, 2) }}</p>
<p>{{ str::limit(text, 20) }} · {{ round(score, 1) }}</p>
```

With `n = 1234`, `price = 1999.5`, `text = "Lisbon is the capital of Portugal"`, `score = 7.66`:

```html
<p>1,234 missions · 1,999.50 · 2.68 · 1.01</p>
<p>Lisbon is the capita... · 7.7</p>
```

Rust's `format!("{:.2}", 2.675)` would print `2.67` and `1.00`; `rustblade`'s conformance run records exactly this
difference. The formatting helpers are a package of their own, `laravel-rust-format` (built on 3 December
2026 in `bowerbird-si/laravel-rust-format`: `php`, `str`, `number` and `carbon` modules, PHP as the oracle).
The engine calls its core crate, so the same functions serve Rust code (view models) and templates.

### Conditionals and the whitespace model

PHP Blade:

```blade
<div>
    @if ($title)
        <h2>{{ $title }}</h2>
    @elseif ($fallback)
        <h2>{{ $fallback }}</h2>
    @else
        <h2>Untitled</h2>
    @endif
    @unless ($hidden)<p>Shown</p>@endunless
    @isset($sub)<p>{{ $sub }}</p>@endisset
</div>
```

Rust Blade: the same, without the `$`, and with `@if (filled(title))` and `@elseif (filled(fallback))`, since a
condition takes a `bool`. With `title = None`, `fallback = "Lisbon"`, `hidden = false` and no `sub`, both
render (`·` marks a space at the end of a line):

```html
<div>
            <h2>Lisbon</h2>
        <p>Shown</p>····</div>
```

That output is what makes byte parity hard, and it follows from how Blade compiles: each directive becomes a
`<?php … ?>` tag, and PHP drops one newline straight after `?>`. Rust Blade implements these rules.
W1 to W8 rendered through Laravel 13 on 3 December 2026; W9 to W12 read from the compiler and
`Illuminate/View/Engines/PhpEngine.php`, to be confirmed by conformance cases in M0. They
are the starting model; the conformance suite is the authority, and each rule gets cases for CRLF, no-break
spaces, inline and adjacent tags, directives at the end of a file, and `@@` next to identifiers. Whitespace
is removed at compile time only where it doesn't depend on what renders (W2, W5); W6 and W9 apply at run time:

| # | Rule | Example |
| --- | --- | --- |
| W1 | Text is output as written. | |
| W2 | A directive that compiles to a whole PHP tag drops **one newline directly after it** (`\n`, `\r\n` or a lone `\r`); spaces before it stay. That covers control flow, loops, `@php`, `@props`, and printing directives such as `@include`, `@csrf`, `@json` and `@stack`. Not all directives do: `@class` and `@style` compile into an attribute value, so the newline after them stays, and so does the one after `@extends`. The engine keeps a per-directive table derived from each `compileX` method's output. | `    @if (x)⏎` leaves `····` |
| W3 | An echo keeps the newline after it, `\r\n` included. | `F {{ $y }}\r\n` keeps `\r\n` |
| W4 | A comment `{{-- --}}` prints nothing; the newline after it **stays** (but see W9 at the start of a view). | `{{-- c --}}⏎` leaves an empty line |
| W5 | The newline after a component's closing or self-closing tag is dropped; the component's own output, including the newline at the end of its file, is kept. | `<x-ui.pill>P</x-ui.pill>⏎H` gives `<span…>P</span>⏎H` |
| W6 | Slot content, named or default, is trimmed **after** it renders, with PHP's `trim` byte set (space, `\t`, `\n`, `\r`, `\0`, `\x0B`; not Rust's Unicode `trim`, so a no-break space stays). | `<x-ui.pill>⏎    Q⏎</x-ui.pill>` gives `…>Q</span>` |
| W7 | `@` directly after a letter, digit or `_` is text, so `K@endif` is not a directive (and breaks the `@if`). `@@x` prints `@x`; unknown `@names` are text. The lexer follows the compiler's phases: `@verbatim` and `@php` blocks first, then comments, then component tags, then directives and echoes (`BladeCompiler::compileString`). | `user@example.com`, `@click` |
| W8 | A file's last newline is kept. | |
| W9 | The rendered output of **every view** (the page, each include, each component) loses its leading whitespace (PHP's `ltrim` in `PhpEngine`), including whitespace an echo produced. | a partial that starts with `{{-- note --}}⏎` starts at its first tag |
| W10 | Directive names match case-insensitively, as PHP's `method_exists` does (`@endPushOnce`, `@ENDIF`). After a known directive, spaces and a parenthesised group are part of it, so `@else (note)` swallows `(note)`; a directive without arguments keeps the spaces after it, so `@endif ⏎` keeps its newline. | |
| W11 | `<x-slot>` tags compile with a space before and after (`" @slot(…) "`), so text around a named slot inside the default slot gains spaces; W6 hides this only at the ends. `\B@` is byte-wise ASCII: `é@if` is a directive. | |
| W12 | Special regions: everything between `@switch` and its first `@case` disappears (one PHP code block); `@verbatim` keeps the whitespace right after it; an escaped `@@if` keeps the newline after it (no PHP tag); a view with `@extends` loses its leading newlines. | |

`rustblade` deliberately chose another rule (a line holding only directives disappears), which is why its
conformance run has five pages that differ in whitespace only. Matching PHP is the point of this engine.

`@switch ($tone)` … `@case ('ok')` … `@break` … `@default` … `@endswitch` works as in Blade, fall-through
included (PHP's `switch` compares loosely; Rust Blade's `@case` compares strictly, and the CLI flags a case
whose types differ from the subject's). `check` warns about a `@case` without `@break`.

### Loops

PHP Blade (the crumbs in `components/ui/page-header.blade.php`):

```blade
<nav class="ui-crumbs" aria-label="Breadcrumb">
    @foreach ($crumbs as $crumb)
        @if (! $loop->last && ! empty($crumb[1]))
            <a href="{{ $crumb[1] }}">{{ $crumb[0] }}</a><span aria-hidden="true">/</span>
        @else
            <span @if ($loop->last) aria-current="page" @endif>{{ $crumb[0] }}</span>
        @endif
    @endforeach
</nav>
<ol>
    @forelse ($cities as $city)
        <li>{{ $loop->iteration }}. {{ $city->name }}</li>
    @empty
        <li>No cities</li>
    @endforelse
</ol>
```

Rust Blade:

```blade
<nav class="ui-crumbs" aria-label="Breadcrumb">
    @foreach (crumb in crumbs)
        @if (!loop.last && filled(crumb[1]))
            <a href="{{ crumb[1] }}">{{ crumb[0] }}</a><span aria-hidden="true">/</span>
        @else
            <span @if (loop.last) aria-current="page" @endif>{{ crumb[0] }}</span>
        @endif
    @endforeach
</nav>
<ol>
    @forelse (city in cities)
        <li>{{ loop.iteration }}. {{ city.name }}</li>
    @empty
        <li>No cities</li>
    @endforelse
</ol>
```

Both render:

```html
<nav class="ui-crumbs" aria-label="Breadcrumb">
                        <a href="https://example.test/libraries">Libraries</a><span aria-hidden="true">/</span>
                                <span  aria-current="page" >Portugal</span>
            </nav>
<ol>
            <li>1. Lisbon</li>
            <li>2. Porto</li>
    </ol>
```

- Forms: `@foreach (item in items)`, `@foreach ((key, value) in map)` (a pair in parentheses is always key
  and value, over lists too, where the key is the index), `@foreach ([label, icon] in pairs)` (brackets
  destructure the element, PHP's `as [$label, $icon]`), patterns such as
  `@foreach ((key, [label, icon]) in gallery_tabs)` (Blade's `$key => [$label, $icon]`), `@for (i in 0..5)`
  and `0..=5` (Blade's `@for ($i = 0; $i < 5; $i++)`), `@forelse … @empty … @endforelse`.
- `@break` and `@continue`, also with a condition: `@continue(exclude == country.id)`.
- `loop` has Blade's fields in snake_case: `index` (from 0), `iteration` (from 1), `remaining`, `count`,
  `first`, `last`, `even`, `odd`, `depth`, `parent`.
- Maps iterate in insertion order (the framework's `serde_json` has `preserve_order`), as PHP arrays do.
- `@while (cond)` … `@endwhile` loops while a `let mut` binding changes inside it; the iteration limit
  stops a loop that never ends.

### Local values: `@let` and `@code`

`@let(tag = if filled(href) { 'a' } else { 'div' })` binds a value for the rest of the template or block.
It replaces the one-line `@php $x = …; @endphp` blocks, about a third of the 421 in the production views. Longer blocks become
`@code` ([by example](#php-becomes-code)) or, for page logic worth a test, view-model fields
([where logic should go](#where-logic-should-go)).

### Attribute directives

PHP Blade:

```blade
<div @class(['ui-panel-body', 'is-flush' => $flush])></div>
<span @class(['ui-pill', 'tone-'.$tone => $tone])></span>
<select name="currency">
    @foreach ($currencies as $code)
        <option value="{{ $code }}" @selected($code === $current)>{{ $code }}</option>
    @endforeach
</select>
<input type="checkbox" name="remote" @checked($remote)>
```

Rust Blade:

```blade
<div @class(['ui-panel-body', 'is-flush' => flush])></div>
<span @class(['ui-pill', format('tone-{tone}') => filled(tone)])></span>
<select name="currency">
    @foreach (code in currencies)
        <option value="{{ code }}" @selected(code == current)>{{ code }}</option>
    @endforeach
</select>
<input type="checkbox" name="remote" @checked(remote)>
```

Both render:

```html
<div class="ui-panel-body is-flush"></div>
<span class="ui-pill tone-ok"></span>
<select name="currency">
            <option value="EUR" >EUR</option>
            <option value="USD" selected>USD</option>
    </select>
<input type="checkbox" name="remote" >
```

A class list holds plain entries (`'ui-pill'`) and conditional ones (`'is-flush' => flush`). `=>` is kept
from PHP, where Rust has no map literal of this kind. Also: `@style([..])`, `@checked`, `@selected`,
`@disabled`, `@readonly`, `@required`.

### Components

Component tags, attribute syntax and lookup are Blade's:

- `<x-ui.panel>` finds `components/ui/panel.blade.html`, then `components/ui/panel/index.blade.html`, then
  `components/ui/panel/panel.blade.html`; `<x-billing::row>` looks in the `billing` namespace;
  `<x-dynamic-component :component="name">` picks one at run time.
- `name="text {{ expr }}"` is a literal with echoes; `:name="expr"` binds an expression; `::name="…"` passes
  `:name` through for Alpine; a bare `name` is `true`; `{{ attributes }}` forwards a bag.
- Attribute names are kebab-case in templates and snake_case in the component: `:visible-heading="true"`
  sets the prop `visible_heading` (Blade uses camelCase, `$visibleHeading`).
- Attributes that aren't props land in `attributes`.
- A literal attribute is a string, as in Blade. A typed prop accepts it when it parses as the type
  (`level="3"` for `level: u8`; for a `bool`, only `true` and `false`);
  `check` verifies the literal, and anything else needs a bound attribute.

**Props** declare names, optional Rust types and defaults. The types are what `check` validates call sites
against; without a type, `check` infers one from the default.

PHP Blade (`components/ui/kpi.blade.php`, comment removed):

```blade
@props(['label', 'value', 'sub' => null, 'tone' => null, 'href' => null])
@php $tag = $href ? 'a' : 'div'; @endphp
<{{ $tag }} {{ $attributes->class(['ui-kpi', 'tone-'.$tone => $tone]) }} @if ($href) href="{{ $href }}" @endif>
    <span class="ui-kpi-label">{{ $label }}</span>
    <b class="ui-kpi-value">{{ $value }}</b>
    {{ $slot }}
    @if ($sub)<span class="ui-kpi-sub">{{ $sub }}</span>@endif
</{{ $tag }}>
```

Rust Blade:

```blade
@props(label: String, value: String, sub: Option<String> = None, tone: Option<String> = None, href: Option<String> = None)
@let(tag = if filled(href) { 'a' } else { 'div' })
<{{ tag }} {{ attributes.class(['ui-kpi', format('tone-{tone}') => filled(tone)]) }} @if (filled(href)) href="{{ href }}" @endif>
    <span class="ui-kpi-label">{{ label }}</span>
    <b class="ui-kpi-value">{{ value }}</b>
    {{ slot }}
    @if (filled(sub))<span class="ui-kpi-sub">{{ sub }}</span>@endif
</{{ tag }}>
```

The call site is the same in both:

```blade
<x-ui.kpi label="Top hub" value="Lisbon" sub="54 / 100 · Portugal" href="/places/lisbon" />
<x-ui.kpi label="Top income tax" value="47%" tone="warn" />
```

```html
<a class="ui-kpi"  href="/places/lisbon" >
    <span class="ui-kpi-label">Top hub</span>
    <b class="ui-kpi-value">Lisbon</b>
····
    <span class="ui-kpi-sub">54 / 100 · Portugal</span></a>
<div class="ui-kpi tone-warn" >
    <span class="ui-kpi-label">Top income tax</span>
    <b class="ui-kpi-value">47%</b>
····
    </div>
```

**Attribute bags** are the engine's own port of Blade's `ComponentAttributeBag`, not the framework's
`laravel::view::Attributes`, which prints a `true` attribute as a bare `disabled` where Blade prints
`disabled="disabled"`. Blade's rules, from `ComponentAttributeBag.php`:

- Ordinary bound values, legacy component and slot attribute maps, and escaped merge defaults are
  encoded on entry. Printing a bag trims each value and applies HTML attribute encoding while preserving
  existing HTML entities. This also protects quoted attribute boundaries when using
  `merge(defaults, false)`. Dynamic names must be valid HTML attribute names. Use an application
  allowlist when names come from users, because valid attribute names can still select executable or
  URL-bearing behavior.
- `true` prints `name="name"`, except `x-data` and `wire:*`, which print `x-data=""`; `false` and `None`
  print nothing.
- `class` and `style` append to the default: `implode(' ', array_unique([default, given]))` over the two
  **whole strings**, so `a b` merged with `b` gives `a b b`; `style` gets a `;` added to each part first.
  Other attributes replace the default.
- Where a value enters the bag (literal, bound, forwarded with `{{ attributes }}`, or default) decides how it
  was escaped, so each path gets conformance cases, with quotes, entities, `x-data`, styles and slot
  attributes.
- A literal attribute echo forwarded through the bag is escaped once in both engines. For a declared
  component prop, Laravel escapes the value on entry and again when it is echoed in the body.
  Given `Tom & Jerry`, Laravel emits `Tom &amp;amp; Jerry` and oxblade emits `Tom &amp; Jerry`.

### Named slots and slot attributes

`components/ui/panel.blade.php` is one example: optional `actions` and `footer` slots, attributes on
the footer slot, a static call and `@class`. The diff from PHP to Rust Blade is one line per changed line,
never a change of shape:

```diff
-@props(['title' => null, 'subtitle' => null, 'icon' => null, 'flush' => false, 'level' => 2])
+@props(title: Option<String> = None, subtitle: Option<String> = None, icon: Option<String> = None, flush: bool = false, level: u8 = 2)
 {{-- Card with optional header (title, subtitle, icon, actions slot) and footer slot (its attributes land on the footer). flush = no body padding (tables, maps). --}}
-<section {{ $attributes->class(['ui-panel']) }}>
-    @if ($title || isset($actions))
+<section {{ attributes.class(['ui-panel']) }}>
+    @if (filled(title) || isset(actions))
         <header class="ui-panel-head">
             <div class="ui-panel-heading">
-                @if ($title)
-                    <h{{ (int) $level }} class="ui-panel-title">@if ($icon)<span class="ui-tint tint-{{ \App\Shared\Support\IconMap::tint($icon) }}" aria-hidden="true"><x-ico :name="$icon" :emoji="$icon" :size="15" /></span>@endif{{ $title }}</h{{ (int) $level }}>
+                @if (filled(title))
+                    <h{{ level }} class="ui-panel-title">@if (filled(icon))<span class="ui-tint tint-{{ icon_tint(icon) }}" aria-hidden="true"><x-ico :name="icon" :emoji="icon" :size="15" /></span>@endif{{ title }}</h{{ level }}>
                 @endif
-                @if ($subtitle)<p class="ui-panel-sub">{{ $subtitle }}</p>@endif
+                @if (filled(subtitle))<p class="ui-panel-sub">{{ subtitle }}</p>@endif
             </div>
-            @isset($actions)<div class="ui-panel-actions">{{ $actions }}</div>@endisset
+            @isset(actions)<div class="ui-panel-actions">{{ actions }}</div>@endisset
         </header>
     @endif
-    <div @class(['ui-panel-body', 'is-flush' => $flush])>{{ $slot }}</div>
-    @isset($footer)<footer {{ $footer->attributes->class(['ui-panel-foot']) }}>{{ $footer }}</footer>@endisset
+    <div @class(['ui-panel-body', 'is-flush' => flush])>{{ slot }}</div>
+    @isset(footer)<footer {{ footer.attributes.class(['ui-panel-foot']) }}>{{ footer }}</footer>@endisset
 </section>
```

`(int) $level` disappears because the prop is typed `u8`. The call site doesn't change at all; both slot
spellings work:

```blade
<x-ui.panel title="Panel (x-ui.panel)" subtitle="Title, subtitle, icon, actions and footer slots" class="is-wide">
    <x-slot name="actions"><a class="btn" href="#">Action</a></x-slot>
    <p>Panel body.</p>
    <x-slot:footer class="is-muted"><a href="#">Footer link</a></x-slot>
</x-ui.panel>
```

```html
<section class="ui-panel is-wide">
            <header class="ui-panel-head">
            <div class="ui-panel-heading">
                                    <h2 class="ui-panel-title">Panel (x-ui.panel)</h2>
                                <p class="ui-panel-sub">Title, subtitle, icon, actions and footer slots</p>            </div>
            <div class="ui-panel-actions"><a class="btn" href="#">Action</a></div>        </header>
        <div class="ui-panel-body"><p>Panel body.</p></div>
    <footer class="ui-panel-foot is-muted"><a href="#">Footer link</a></footer></section>
```

Slot rules:

- A slot is trusted HTML rendered **at the call site, before the component's template** (but after a class
  component's `should_render()`, which sees only the props), in the caller's scope. Blade
  does the same, and the order matters: a `@push` or `@once` inside slot content runs before the component's
  own pushes.
- `slot` is the default slot; a named slot is a variable with its name in snake_case, from kebab-case or
  camelCase (`<x-slot:left-sidebar>` and the app's `<x-slot name="leftSidebar">`, 22 of them, both become
  `left_sidebar`; `pageHeader`, 24 of them, becomes `page_header`).
- Slots are captured at run time on a stack, as PHP's output buffers are, so a slot declared inside `@if` or
  `@foreach` works.
- A slot body runs in the caller's scope, so a `@let` or `@code` binding made inside it is visible after the
  component tag, as a PHP assignment inside a slot is.
- `isset(footer)` is true when the caller passed the slot. `footer.is_empty()` and
  `footer.has_actual_content()` (which ignores comments and whitespace) work as Blade's `isEmpty()` and
  `hasActualContent()`.
- `footer.attributes` is the slot's own attribute bag.
- Named and default slot content runs **in source order**, including a slot declared inside `@if` (the app's
  library directory does that for `pills`).
- Before a component's children run, its incoming data is installed, so a child's `@aware` sees values
  passed explicitly; an explicit `None` is kept apart from an absent prop, and the nearest rendering component
  wins.
- Registered aliases and exact class components take priority, followed by the longest matching
  component prefix and then anonymous lookup.
- If a component fails, the error carries the chain of components and the call site, and nothing of the
  failed render is written.

The page header shows slots, nested components and a list prop together. The call site in
`ui-concept.blade.php` changes only inside the bound attribute:

```diff
-<x-ui.page-header title="UI components" subtitle="Every building block." :crumbs="[['Home', route('home')], ['Design system', null]]">
+<x-ui.page-header title="UI components" subtitle="Every building block." :crumbs="[['Home', route('home')], ['Design system', None]]">
     <x-slot name="pills"><x-ui.pill tone="acc">Light &amp; dark</x-ui.pill></x-slot>
 </x-ui.page-header>
```

```html
<header class="ui-page-header">
                <nav class="ui-crumbs" aria-label="Breadcrumb">
                                                <a href="https://example.test">Home</a><span aria-hidden="true">/</span>
                                                                <span  aria-current="page" >Design system</span>
                                    </nav>
                <script type="application/ld+json">{"@context":"https://schema.org","@type":"BreadcrumbList","itemListElement":[{"@type":"ListItem","position":1,"name":"Home","item":"https://example.test"},{"@type":"ListItem","position":2,"name":"Design system"}]}</script>
        <div class="ui-page-header-row">
        <div class="ui-page-header-main">
            <div class="ui-page-title">
                                                <div class="ui-page-title-text">
                    <h1>UI components</h1>
                    <div class="ui-pills"><span class="ui-pill tone-acc">Light &amp; dark</span></div>                </div>
            </div>
            <p class="ui-page-sub">Every building block.</p>        </div>
            </div>
    </header>
```

### `@aware`

`@aware(tone = 'neutral')` in a child component reads `tone` from the nearest parent component that was
passed it, else the default. Blade's rule that a parent's `@props` default is not visible is kept. The production app's
views currently have no `@aware` calls. The engine includes it for public parity and future app components.

### Stacks and `@once`

PHP Blade (the pattern of `components/ui/country-select.blade.php` and the app layout):

```blade
<main>
    @pushOnce('scripts', 'panel-js')
        <script src="/js/components/panel.js" defer></script>
    @endPushOnce
    @pushOnce('scripts', 'panel-js')
        <script src="/js/components/panel.js" defer></script>
    @endPushOnce
    @push('scripts')
        <script>window.page = 'taxes';</script>
    @endpush
    <p>Content</p>
</main>
<div id="page-scripts" hidden>@stack('scripts')</div>
```

Rust Blade is identical (in the production component the `src` becomes `{{ asset('js/components/panel.js') }}`).
Both render:

```html
<main>
                <p>Content</p>
</main>
<div id="page-scripts" hidden>        <script src="/js/components/panel.js" defer></script>
            <script>window.page = 'taxes';</script>
    </div>
```

- `@push`, `@prepend`, `@pushOnce(stack, key)`, `@prependOnce`, `@pushIf(cond, stack)`, `@once`, `@stack`.
- Semantics are Blade's single pass: `@stack` prints what was pushed **before** it renders. With component
  layouts that already covers page content, because the page is the layout's default slot and renders first.
  `rustblade` assembles stacks after the whole render instead, which can print a script Blade would not.
- Pushes are grouped by **render depth**, as `ManagesStacks` keys them by `renderCount`: if a page pushes
  `A`, an included view pushes `B`, and the page then pushes `C`, the stack prints `ACB`, not `ABC`. The
  engine models this, and the conformance suite has the case.
- `@once` and `*Once` keys are per render.
- Function directives and Rust components expose `stacks()` with `push`, `prepend` and
  `once`. Rust captures share the template stacks and explicit once keys. Directive captures
  use the current view depth, and component captures use the equivalent component view depth.
  Captures and each emission count against the same output budget as template captures. The
  shared budget also charges the bytes of new stack names and explicit once keys, and an
  expansion entry for each capture (even empty) and each newly marked once key.
- Oxblade escapes ordinary `@stack` fallback values like regular echoes. Explicitly trusted HTML can
  be used as a fallback.

### Layouts

The production app's layouts are components (`<x-layouts.app>`, `<x-layouts.auth>`, `<x-layouts.dashboard>`) with named
slots for `title`, `description`, `page_header` and `left_sidebar`, so they need nothing beyond components.
The app layout's `@php` block becomes request facts shared once, plus values the layout computes from its
own props and slots (see [where logic should go](#where-logic-should-go)). The rail test ports
literally; `has_actual_content()` would be wrong here, because PHP's test keeps a rail that holds only an
HTML comment:

```blade
@let(has_rail = isset(left_sidebar) && !left_sidebar.trim().is_empty())
```

Template inheritance works as in Blade ([by example](#template-inheritance)): `@extends('layouts.app')`,
`@extendsFirst([..])`, `@section('title', 'Home')`, `@section('content')` … `@endsection`, `@stop`,
`@append`, `@overwrite`, `@show`, `@yield('content', 'default')`, `@parent`, `@hasSection`,
`@sectionMissing`. A view with `@extends` renders its layout after its own body, as Blade's footer does.

### Includes

`@include('partials.head', { title, noindex })` renders a partial with the caller's variables plus the given
ones, as Blade does. `@includeIf`, `@includeWhen(cond, ..)`, `@includeUnless(cond, ..)`,
`@includeFirst([..])`, `@includeIsolated(..)` (only the given data) and `@each('row', items, 'item',
'empty')` work too; so does an alias registered with `.alias_include("includes.input", "input")`, which makes
`@input({ type: 'email' })` a directive, as `Blade::include` does.
`check` validates a partial in the scope of each place that includes it.

### Fragments

The framework renders one block of a view for htmx with `View::fragment("results")` and passes the name to
the engine as `Template::block()`. Rust Blade maps it to Blade's own `@fragment('results')` …
`@endfragment`. As in Laravel, the engine renders the whole view and returns the captured fragment when
the name exists, so `@let` bindings and pushes before it behave as in a full render. An unknown name
returns the whole rendered view. Validate request-supplied names against an allowlist if the requested
fragment controls what a caller may see.

```blade
<ul id="results">
    @fragment('results')
        @foreach (user in users)
            <li>{{ user.name }}</li>
        @endforeach
    @endfragment
</ul>
```

```rust
Ok(view("users.index", data! { users }).fragment_if(partial, "results"))
```

### Forms: `@csrf`, `@method`, `@error`, `old`

| PHP Blade | Rust Blade | Source in the framework |
| --- | --- | --- |
| `@csrf` | `@csrf` | A hidden `_token` input built from `Template::session()` (the framework's `session::token_field` is `pub(crate)`) |
| `@method('DELETE')` | `@method('DELETE')` | a hidden `_method` input |
| `@error('email') {{ $message }} @enderror` | `@error('email') {{ message }} @enderror` | the `errors` data the framework shares; `@error('email', 'login')` for a named form |
| `old('query', $query)` | `old('query', query)` | `Template::old_input()`, then the session's flashed input |
| `csrf_token()` | `csrf_token()` | `Session::token()` |

`@csrf` and `csrf_token()` read the token from `Template::session()`, never from the request in the
background: a mail rendered during a web request has no session and must not pick up the visitor's token.
The production app's edge-cached pages render the guest shell and fill the logout form's token on the client
(`data-csrf`); that keeps working, because `@csrf` on a page without a session is a render error rather than
an empty token, and the shell doesn't use it.

### `route()`, `url()` and `asset()`

PHP Blade:

```blade
<a href="{{ route('libraries.index') }}">Libraries</a>
<a href="{{ route('libraries.country', 'portugal') }}">Portugal</a>
<a href="{{ route('places.show', ['country' => 'portugal', 'city' => 'lisbon', 'tab' => 'costs']) }}">Lisbon</a>
```

Rust Blade:

```blade
<a href="{{ route('libraries.index') }}">Libraries</a>
<a href="{{ route('libraries.country', 'portugal') }}">Portugal</a>
<a href="{{ route('places.show', { country: 'portugal', city: 'lisbon', tab: 'costs' }) }}">Lisbon</a>
```

```html
<a href="https://example.test/libraries">Libraries</a>
<a href="https://example.test/libraries/portugal">Portugal</a>
<a href="https://example.test/places/portugal/lisbon?tab=costs">Lisbon</a>
```

- Positional values fill placeholders in order; a map fills them by name, and the rest become the query
  string. `route('x', params, false)` gives a relative URL, as Laravel's third argument does (the app's head
  partial uses it).
- **Models as parameters.** A map value (a whole city) fills a placeholder only with the field the
  placeholder names (`{city:slug}`) or the key the alias table declares for that route
  (`"forum.topics.show" => handlers::forum::show { topic: slug }`). There is no silent fallback to `id`: a
  forum topic's route key is its `slug`, and an `id` would build a valid URL to the wrong page. `check`
  reports a map argument without a declared key; the migration CLI keeps `route('x', $topic)` and lets
  `check` flag it.
- **Names.** Framework routes have no names: MiniJinja templates call `route("places::show")`, matching the
  handler's path or any `::` suffix of it. Rust Blade accepts that form once the
  [upstream pull request](#the-upstream-pull-request) lands, and, today, names from an **alias table** the
  app registers. The production app keeps its 491 PHP route names that way, so `route('places.show', …)` stays as it is in
  1,670 places:

```rust
oxblade_laravel::routes! {
    "home" => handlers::home::index,
    "libraries.index" => handlers::libraries::index,
    "libraries.country" => handlers::libraries::country,
    "places.show" => handlers::places::show,
    // generated from `php artisan route:list --json`, then kept by hand
}
```

  The macro takes handler functions, so a renamed or removed handler is a compile error. For each entry it
  generates a call to the framework's public, typed `laravel::url::route(handler, params)`: named values as
  a `Vec<(String, Value)>`, positional ones as `()`, a single value or a tuple of two to four (one arm per
  arity, because `Params` can't be built from a run-time list with public API; `url::route_to` and
  `HandlerId` aren't re-exported by the `laravel` crate). `check` verifies that every name used in a
  template exists and that its parameters fit the route's URI.
- `url('/about')` is `laravel::url::to`. `asset('js/app.js')` goes through an asset resolver the app
  registers (the app's hashed `Assets::url`); without one it is `url('/' + path)`. `vendor_asset(ns, path)`
  and `vite(..)` are the framework's.
- `route_is('forms.*')` (the app's `request()->routeIs(..)`) reads the current route's alias, which the
  adapter shares per request.

### Auth checks, abilities and feature flags

Middleware shares the user with `laravel::view::share`, and feature flags through `ShareFeatures`. The
adapter's read-only `auth()` and `auth(guard)` expose that data through `user()`, `id()`, `check()` and
`guest()`, with no policy calls or service access during rendering. Its policies take typed models and may be `async` (a policy that
queries the database), while rendering is synchronous and sees JSON. Rust Blade follows that:

- `@auth` … `@else` … `@endauth` and `@guest` … `@endguest` test a shared value (default name `auth_user`,
  configurable) for `None`. `@auth('admin')` tests a guard name in a shared map.
- `@can('update', post)`, `@cannot`, `@canany(['update', 'delete'], post)`, `@elsecan` and the rest read an
  **abilities snapshot** the handler builds with the framework's own checks:

  ```rust
  let abilities = Abilities::for_user(&user)
      .check(PostPolicy::update, &posts).await?   // one entry per post, keyed by its route key
      .check(PostPolicy::delete, &posts).await?;
  Ok(oxblade::view(PostIndex { posts, abilities }))
  ```

  The template looks up `('update', post)` in it. A lookup with no entry is a render error, not a silent
  "no": a missing check is a bug, and `check` lists which `@can` calls each view model must cover. The production app has
  one `@can`.
- `@feature('compact_nav')` … `@endfeature` reads a `features` map the app shares per request (async flag
  checks can't run during a synchronous render). The framework's `ShareFeatures` publishes into private
  request state that only MiniJinja can read, outside `data_layers()`, so until that is public the app
  shares the map itself: one line in the middleware that already resolves the flags.
- `@env('staging')` and `@production` read `app.env` from `Template::config()`; `@session('status')` reads
  `Template::session()` and binds `value`; `@context('tenant')` reads the framework's context
  (`laravel::context`, hidden values excluded) and binds `value`.

The production app's member pages work unchanged: the shell is a guest page, member details load from `/profile`.

### `@json` and `@js`

PHP Blade, Rust Blade (the same, without `$`), and their output:

```blade
<script type="application/json" data-conversions>@json($conversions)</script>
<div x-data="{ tabs: @js($tabs), active: @js($active) }"></div>
```

```html
<script type="application/json" data-conversions>{"signup":"\u003C\/script\u003E\u003Cb\u003E","path":"\/places\/lisbon","name":"S\u00e3o Paulo \u0026 Co\u0027s"}</script>
<div x-data="{ tabs: JSON.parse('[\u0022overview\u0022,\u0022costs\u0022]'), active: 'it\u0027s' }"></div>
```

`@json` is PHP's `json_encode` with `JSON_HEX_TAG | JSON_HEX_APOS | JSON_HEX_AMP | JSON_HEX_QUOT`: `/` is
escaped as `\/`, non-ASCII as `\u00e3`, and `<`, `>`, `&`, `'`, `"` as `\u003C`, `\u003E`, `\u0026`, `\u0027`, `\u0022`. `@js` is Laravel's `Js::from`: strings in single quotes, lists and
maps through `JSON.parse('…')`. Neither is `serde_json`'s default output, so both are implemented and tested
against PHP. The production app uses `@js` 132 times and `@json` 17 times.

JSON encoding is iterative and charges output and expansion. The encoding depth is the directive's
own argument (default 512). In partial-output mode the encoder can continue past that depth, as in Blade.
An explicit `@json` flag list replaces Blade's default HTML-safe flags. Keep the default flags or include
`hex_tag`, `hex_amp`, `hex_apos` and `hex_quot` explicitly when embedding JSON in a script. `@js` always
adds its required flags. Borrowed JSON integers through `u64::MAX` are emitted as exact decimal digits.
JavaScript numbers can lose precision above `2^53 - 1` when read back, including through `JSON.parse`.

### Alpine, htmx and literal `@`

The production app mixes Alpine into Blade 535 times. Plain HTML attributes are never parsed as expressions, so `:class`,
`@click`, `x-data` and `hx-*` pass through, echoes inside them included. On a component tag, `:name` binds an
expression, so Alpine's `:class` is written `::class` there, exactly as in Blade.

PHP Blade (Rust Blade differs only in `{{ key }}` and `{{ label }}`):

```blade
<a href="#{{ $key }}" :class="{ 'is-active': tab === '{{ $key }}' }" @click="tab = '{{ $key }}'">{{ $label }}</a>
<x-ui.pill x-show="open" ::class="{ 'is-on': open }" @click="open = false">Pill</x-ui.pill>
<p>Email us @ the form, or write @@media in CSS.</p>
```

```html
<a href="#foundations" :class="{ 'is-active': tab === 'foundations' }" @click="tab = 'foundations'">Foundations</a>
<span class="ui-pill tone-neutral" x-show="open" :class="{ 'is-on': open }" @click="open = false">Pill</span>
<p>Email us @ the form, or write @media in CSS.</p>
```

### Comments and `@verbatim`

`{{-- … --}}` is removed (rule W4). `@verbatim` … `@endverbatim` prints its body untouched, for a block of
mustache-style client templates; `@{{ x }}` prints one `{{ x }}`.

## Blade parity

The contract for "all of Blade": every feature of Laravel 13's `illuminate/view` that a template or an app
extending Blade can reach, from the compiler's 87 directive methods (`Illuminate/View/Compilers/Concerns`), the
`BladeCompiler` API and the component classes. **Same** means Blade's syntax with Rust expressions, and Blade's
bytes. **Adjusted** means ported in another form, for the reason given. **Differs** means the output or
behaviour is deliberately not Blade's, which a public user must know. **Deferred** means planned once
something outside the engine exists. **Not applicable** means it can't exist in a Rust engine. M0 replaces
this hand-made list with an inventory generated from the pinned Laravel version (every compiler method,
public API method and lifecycle step), each with an acceptance case. Each row gets conformance cases in M0 to M5, and the counts in brackets are the app's
views today.

**Echoes and text**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `{{ $x }}` (6,000+) | `{{ x }}` | Same | `e()` escaping, double encoding on; trusted HTML (Blade's `Htmlable`) prints unescaped. Numbers and bools print with Rust's `Display`; `php::echo` prints as PHP's `echo`, where a migrated template needs it |
| `{!! $x !!}` (27) | `{!! x !!}` | Differs | Only trusted HTML ([provenance](#trusted-markup-in-view-models)); a plain string is an error. Blade prints any string raw, which is how XSS gets in |
| `{{-- --}}`, `@{{ }}`, `@{!! !!}`, `@@`, `@verbatim` | same | Same | Whitespace rules W4, W7, W12 |
| `{{{ $x }}}` (Laravel 4's escaped echo, still compiled) | same | Same | Triple-brace echoes always double-encode existing entities. The double-encoding setting applies to regular escaped echoes. |
| `Blade::withoutDoubleEncoding()` | `.double_encode(false)` | Same | |
| `Blade::stringable(Money::class, fn)` | `.stringable("money", fn)` with `#[shape(display = "money")]` on the field | Adjusted | Values reach the engine as JSON, not objects; a type prints as it serializes, or through a named display handler |
| `Blade::setEchoFormat`, `usingEchoFormat` | the template kind | Adjusted | HTML or plain text (`Template::is_plain_text`), the only use Laravel makes of it |

**Conditionals**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@if`, `@elseif`, `@else`, `@unless` (1,942 / 29) | same | Adjusted | Conditions are `bool` (Rust); `filled`, `isset`, `is_empty` say what PHP's truthiness meant, `php::boolval` keeps it where needed |
| `@isset`, also with several arguments, `@empty` (30) | same | Same | `@empty` follows PHP's empty-value rules. Missing, null, false, zero, `"0"`, empty strings and empty collections select the empty branch. Whitespace-only strings select the nonempty branch. |
| `@switch`, `@case`, `@default`, `@break` (8) | same | Adjusted | Fall-through kept; `@case` compares strictly (PHP's `switch` is loose), and the CLI turns cases PHP would match loosely into `php::loose_eq` conditions |
| `@auth`, `@guest`, `@elseauth`, `@elseguest` (36 / 4) | same | Adjusted | A user the middleware shares, per guard, since templates can't ask the auth system |
| `@can`, `@cannot`, `@canany`, `@elsecan`, `@elsecannot`, `@elsecanany` (1) | same | Adjusted | Answers come from an abilities snapshot built in the handler, since policies may be async ([abilities](#auth-checks-abilities-and-feature-flags)) |
| `@env`, `@production` | same | Same | `Template::config()` |
| `@session`, `@context` | same, binding `value` | Same | `Template::session()`, `laravel::context` |
| `@hasSection`, `@sectionMissing`, `@hasstack` | same | Same | |
| `Blade::if('disk', fn)`: `@disk`, `@elsedisk`, `@unlessdisk`, `@enddisk`; `Blade::check` | `.condition("disk", fn)` | Same | Synchronous Rust closures |

**Loops**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@foreach ($xs as $k => $v)` (732) | `@foreach ((k, v) in xs)` | Adjusted | Rust's `for … in` and patterns |
| `@forelse` … `@empty` (60) | same | Same | |
| `@for ($i = 0; $i < $n; $i++)` (8) | `@for (i in 0..php::numeric_bound(n))` | Adjusted | An untyped comparison bound uses PHP numeric conversion; a declared integer bound stays `n`. Ranges, `step_by`, `rev`. |
| `@while` | same | Same | With `let mut` bindings |
| `@break`, `@continue`, with conditions or a numeric depth (`@break(2)`) (66 / 11) | same | Adjusted | Oxblade restores loop metadata when a numeric jump leaves inner loops. Laravel can leave the inner metadata on its loop stack when the compiled PHP jump skips its cleanup, so later `loop.depth` and `loop.parent` values can differ. |
| `$loop` and its fields | `loop` | Adjusted | Restored on numeric jumps as described above. Fields use snake_case: `index`, `iteration`, `remaining`, `count`, `first`, `last`, `even`, `odd`, `depth`, `parent` |

**PHP in templates**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@php` … `@endphp` (421) | `@code` … `@endcode` | Adjusted | Rust statements ([by example](#php-becomes-code)); the CLI translates |
| `@php($x = 1)` | `@let(x = 1)`, `@code(x += 1)` | Adjusted | |
| `@unset($x)` | `@unset(x)` | Same | |
| `@use('App\Models\Flight')`, `@use('function App\helpers\x')`, `@use('const …')` | `@use(crate::models::flight)`, `@use(crate::helpers::x)` | Adjusted | Aliases paths registered by the app. Use `EnvironmentBuilder::helper` or `BladeEngine::helper` to register a helper by its full name. Imports support `{a, b}` groups and `as`. |
| `@inject('metrics', Metrics::class)` | `@inject(metrics: crate::Metrics)` | Adjusted | Services registered as built (`app.instance`); factory and per-request services come through the view model, since rendering can't await `laravel::resolve` |
| Any PHP expression | the [expression language](#expressions) | Adjusted | Rust's semantics; PHP's oddities through `php::` helpers from `laravel-rust-format` |
| `<?php … ?>`, PHP functions and classes not ported | none | Not applicable | The CLI marks them `RUST-BLADE-TODO` |
| Queries, HTTP, cache, files during render | none | Differs | An engine policy, not a limit of Rust: rendering is synchronous and pure; view models, composers or injected services with data already loaded |

**Attributes and forms**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@class`, `@style` (112), also on a component tag | same | Adjusted | Numeric keys emit positional values with PHP string formatting; a positional `None` is skipped (Laravel emits an empty entry), because a false `'name' => condition` entry evaluates to `None`. Named keys require Boolean conditions. On a component tag the result merges into its attribute bag. |
| `@checked`, `@selected`, `@disabled`, `@readonly`, `@required` (29 / 102) | same | Same | |
| `@bool` | same | Same | |
| `@csrf`, `@method` (135 / 61) | same | Differs | Oxblade HTML-encodes the value attribute for methods and CSRF tokens, including the core `csrf_field()` helper. Laravel interpolates the value raw. The bytes are identical for ordinary method names and framework-issued tokens. |
| `@error('field', 'bag')` … `@enderror` (45), `$errors`, `old()` | same, `message`, `errors`, `old()` | Same | |
| `@json($x, flags, depth)` (17), `@js` (132), `Js::from` | `@json(x)`, `@json(x, [pretty_print, unescaped_slashes], 64)`, `@js(x)` | Adjusted | PHP-exact, flags by name; `@js` of an empty list or map is `[]` or `{}`, other lists and maps `JSON.parse('…')`, strings in single quotes |

**Includes, layouts and stacks**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@include`, `@includeIf`, `@includeWhen`, `@includeUnless`, `@includeFirst`, `@includeIsolated`, `@each` (163) | same, data as maps | Same | |
| `Blade::include('includes.input', 'input')` | `.alias_include("includes.input", "input")` | Same | |
| `@extends` (also with data), `@extendsFirst`, `@section`, `@endsection`, `@stop`, `@show`, `@append`, `@overwrite`, `@yield`, `@parent` | same | Same | |
| `@push`, `@prepend`, `@pushOnce` and `@prependOnce` (with or without a key), `@pushIf`, `@elsePushIf`, `@elsePush`, `@stack`, `@once` (with or without a key) (45 / 14 / 11 / 3) | same | Adjusted | Pushes group by render depth. Oxblade escapes ordinary `@stack` fallback values like regular echoes. Explicitly trusted HTML can be used as a fallback. |
| `@fragment` … `@endfragment`, `fragmentIf` | same | Same | A fragment that doesn't exist renders the whole view, as PHP's `fragment()` falls back to the full contents |
| `fragments([..])`, `fragmentsIf` | `Environment::render_fragments`, `render_fragments_if` and adapter `fragments`, `fragments_if` | Adjusted | Concatenates in selection or capture order after one render. Each missing fragment name contributes the whole rendered view. Validate names against an allowlist if the requested fragment controls what a caller may see. |
| `View::renderSections()` | `Environment::render_sections`, adapter `render_sections` | Same | Returns named captures in order using the active view's data and request facts. |

**Components**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| Anonymous components, index components, `<x-pkg::name>`, `<x:name>` (5,083 tags) | same | Same | Lookup order is Blade's |
| `@props` (167) | `@props(a: String, b: bool = false)` | Adjusted | Optional Rust types, for `check` |
| `@aware` | same | Same | |
| `<x-slot name>`, `<x-slot:name>`, `<x-slot :name="…">`, slot attributes (890) | same | Same | camelCase names become snake_case |
| `$slot->isEmpty()`, `hasActualContent()`, `toHtml()`, `attributes` | `slot.is_empty()`, … | Same | |
| `$component` inside slot content (`{{ $component->formatted() }}`) | `component.formatted()` | Same | The class component's fields and exposed methods, from the caller's slot |
| `$attributes` and all its methods, including `when`, `unless`, `all`, `$attributes['class']` and `merge(.., escape: false)` | `attributes`, indexed access and immutable bag methods | Adjusted | Use returned bags for setters or unsetters. Higher-order `when` and `unless` use explicit boolean conditions or predicate closures and a transformation closure. |
| An echo in a literal attribute on a component tag (`title="{{ $q }}"`, 35 in the app) | same | Differs | Both engines escape a forwarded bag attribute once. If declared as a prop and echoed into the body, Laravel emits `Tom &amp;amp; Jerry` for `Tom & Jerry` and oxblade emits `Tom &amp; Jerry`. |
| `:$user` shorthand, `::class` for Alpine, bare attributes, `{{ $attributes }}` | `:$user` (the `$` stays as tag syntax: it marks the shorthand, not a variable), the rest the same | Adjusted | |
| `<x-dynamic-component>` | same | Same | |
| `@component`, `@endcomponent`, `@slot`, `@endslot`, `@componentFirst` | same | Same | |
| Class components (`App\View\Components\…`), with `protected $except` | `#[oxblade::component]` structs, `#[oxblade::component(except = [..])]` | Adjusted | Props deserialize into the struct; public methods become `#[expose]` methods; `$component` is the struct's fields |
| `shouldRender()`, `withAttributes()`, `resolve()` | `should_render()`, `with_attributes()` | Same | `should_render()` runs on the props **before** the slots render, as Laravel checks it before starting the slots, so a skipped component's slot pushes nothing |
| Constructor injection | `#[inject]` fields | Adjusted | Built services only, as for `@inject` |
| Inline components (`render()` returns a string), and `render()` returning a closure over the data | `fn template() -> &'static str`, `fn render(&self, data) -> String` | Adjusted | |
| `Blade::component`, `componentNamespace`, `anonymousComponentPath`, `anonymousComponentNamespace`, `aliasComponent`, `withoutComponentTags` | builder methods of the same names | Same | |
| Component families built with prefixed `Blade::component` aliases | `EnvironmentBuilder::component_prefix`, `BladeEngine::component_prefix` | Adjusted | One registration handles a prefix followed by a hyphen and a nonempty suffix. The callback sees the full name, suffix, props, attributes and slots and can return bounded output or a named view. Runtime names use the same ASCII tag characters as static names. `blade:check` resolves effective handlers and leaves their props and slots to runtime validation. |

**Translations, assets and debugging**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `@lang` (and its block form), `@choice`, `__()`, `trans()`, `trans_choice()` (5) | same | Adjusted | The engine ships `Translator` and a JSON dictionary loader for `lang/<locale>.json` and `lang/<locale>/<group>.json`. It supports Laravel's replacements and plural rules, explicit and request locales, and configured fallback. The adapter loads the app's `lang/` directory and the CLI exports static PHP language arrays. |
| `@vite`, `@viteReactRefresh` | same | Adjusted | Uses Laravel for Rust tags and current CSP nonce. `@vite` accepts one entry or an entry list and an optional relative build directory. |
| `@fonts` (Laravel 13's Vite fonts) | `@fonts` with a registered `fonts` helper | Deferred | The directive parses and dispatches. Laravel for Rust and its Vite integration do not expose fonts manifests. |
| `asset()`, `url()`, `route()`, `secure_url()`, `action()` | same | Adjusted | `route` uses registered aliases and `action` uses registered typed handler paths. `secure_url` forces HTTPS for local links. |
| `@dd`, `@dump` | same | Adjusted | Debug output is escaped and bounded. `@dd` aborts with a source-aware error. Production skips both without evaluating their arguments. |

**The view layer around Blade**

| Blade | Rust Blade | Status | Note |
| --- | --- | --- | --- |
| `View::share` | the framework's shared data | Same | |
| `View::composer`, `View::creator` (7 composers) | `creator`, `composer` | Adjusted | Typed request-time callbacks and their shapes are reused for checking registered roots. |
| `View::first`, `View::exists` | core environment and Laravel adapter `first`, `exists` | Same | The adapter uses the live framework view finder. |
| `View::nest`, `renderWhen`, `renderUnless`, `renderEach` | `nest`, `render_when`, `render_unless`, `render_each` | Adjusted | Uses the active request. Nesting attaches rendered child markup and repeated partials get isolated item scopes. The host `render_each` helper takes an owned `serde_json::Value` containing a list or map. Use `EachFallback::View(name)` to render a fallback view, or `EachFallback::Html(laravel::view::Html::raw(markup))` for explicitly trusted markup. For an HTML fallback, the partial name must resolve to a Blade view so its engine's render limits apply. The adapter does not interpret `raw\|` in host-supplied strings. |
| `Blade::render($string, $data)`, `Blade::renderComponent` | `Environment::render_str`, `Environment::render_component` | Adjusted | Both methods use the loader and extensions on the existing environment. Component rendering accepts a prop map and uses an empty slot. |
| `Blade::directive`, `bindDirective` | `.directive(..)`, `.directive_fn(..)` | Adjusted | [Extending](#extending-rust-blade): PHP directives return PHP code; ours expand to template source or run a Rust function |
| Package service provider Blade extensions | `oxblade_laravel::register_blade_extensions` | Adjusted | Provider config hooks collect registrations. The Blade service provider builds them once at boot, in provider order, before application registrations. |
| `prepareStringsForCompilationUsing` | `.prepare_source(..)` | Same | Sees the original source, as in Laravel |
| `Blade::precompiler`, `Blade::extend` | `.precompiler(..)` | Adjusted | Laravel runs these after raw blocks are set aside and component tags compiled to PHP; here they see the source with `@verbatim`, `@php`/`@code` and comments masked. Extensions that rewrite PHP output have no equivalent |
| none: a package rewrites template text with `Blade::extend` | `.echo_source(..)` | Added | A transform for the source of an escaped echo, in template text and in component attribute values, runs before the expression is parsed and is keyed by its `Registration` in the compile configuration. Raw echoes, legacy echoes and `@{{ … }}` are not transformed. See [Echo source transforms](#echo-source-transforms) |
| `view:cache` | `blade:cache` | Adjusted | Compiles every view and fails on an error; compiled programs live in each process's memory, so there is nothing on disk to warm |
| `view:clear` | none | Not applicable | No compiled files; a deploy or a restart starts clean |
| Pagination views (`->links()`, 56) | `paginator.links()` | Adjusted | The adapter rebuilds the paginator methods and numbered link window from the framework's serialized paginator. Numbered paginators support `appends(map)`, `appends(key, value)`, `fragment()` and `fragment(text)`. Query and fragment setters return a paginator value to chain or rebind. A custom links view can count its `elements` with `elements.len()`. Adapter tests compare every stock pagination view with Laravel, including Bootstrap 3/4/5, Semantic UI, Tailwind and all simple variants, and exercise an app's published overrides under `resources/views/vendor/pagination`. |
| Higher-order collection messages (`$xs->map->name`, `->each->delete()`) | Key-preserving collection closures for known receivers, with explicit TODOs for unsafe or ambiguous cases | Adjusted | The CLI converts pure property and mapped method projections. Move `each` and other side-effecting callbacks into application code. |
| `View::addNamespace`, `View::addLocation`, `View::prependLocation` | adapter `namespace`, `location`, `prepend_location`, `catalogue_view` | Adjusted | Nested views search prepended directories (latest first), the application directory, then fallback locations. The framework still owns top-level view lookup. Explicit catalogue entries cover framework-only namespaces and embedded templates. |
| Mail Markdown components (`<x-mail::message>`, `button`, `panel`, `table`, themes) | `oxblade-mail` | Same | Milestone M9: Laravel's components and themes, CommonMark, CSS inlining, the text version |
| `@livewire`, Volt, Flux, `@inertia` | none | Not applicable | Not part of `illuminate/view`; `@inertia` can come later through the framework's Inertia support |

## Extending Rust Blade

Register a helper on the environment builder, or on `oxblade_laravel::BladeEngine` for use in a
Laravel for Rust service provider. Register it by its qualified template name to use `@use`.

```rust
use std::sync::Arc;
use oxblade::{engine::Environment, loader::MemoryLoader, value::Value};

let views = MemoryLoader::new().view(
    "price",
    "@use(crate::views::currency){{ currency() }}",
);
let env = Environment::builder(views)
    .helper(
        "crate::views::currency",
        Arc::new(|_| Ok(Value::string("EUR"))),
    )
    .build();

assert_eq!(env.render_json("price", &serde_json::json!({}))?, "EUR");
```

With a standalone `Checker`, add a `check::Signature` to `Checker::helpers` under the same name.
The adapter's `BladeEngine::helper` registers the runtime callback.

- **Template directives** expand at compile time: `{0}`, `{1}` are the arguments as written, `{args}` all of
  them. The expansion is parsed and checked like any template text, and drops the newline after it as a PHP
  tag does (W2), which is what a PHP directive returning `<?php … ?>` does. Most Blade directives in the wild
  are of this kind: they wrap an expression in PHP code.
- **Function directives** get the evaluated arguments, the output and the render context (helpers,
  translator, request facts). `bindDirective`'s access to the compiler is this context.
- **Conditions** are `Fn(args) -> bool` closures and give `@name`, `@elsename`, `@unlessname`, `@endname`.
- **Composers and creators** match view names with Blade's wildcards and run before the render, creators
  first. They are synchronous and return a `Shape` type, so `check` knows what they add.
- **Precompilers** run on the source before lexing, as Blade's do.
- **Echo source transforms** rewrite the source of an escaped echo before the expression is parsed.

A Laravel for Rust package calls `register_blade_extensions` from its provider's `config` hook. The
adapter runs those callbacks at boot with the final configuration and reuses the registrations for
renders. Later packages can replace named directives, components and helpers. The application's
`BladeEngine` registrations and `.extend(..)` callbacks apply after package registrations.

### Echo source transforms

Register an echo source transform to add syntax inside `{{ … }}` without re-lexing templates. The
callback receives what stands between the braces of each escaped echo, in template text and in component
attribute values, with Blade comments removed. Transforms run in registration order and each one receives
the previous result. `None` keeps the source and its exact positions; `Some(text)` is parsed in its place
and the positions reported for it lie inside the echo; an error fails the compilation at the echo. Raw
echoes, legacy echoes, `@{{ … }}`, comments and verbatim blocks are not transformed. Replacements
share an 8 MiB limit across the template compilation, the same cap as for directive expansion.
Intermediate results in a transform chain count toward the total.

The `Registration` identifies the transform in the compile configuration, so a shared loader cache
does not serve a program compiled under another transform or version. A different registration
also makes bound selections and saved region descriptors stale. The callback must be
deterministic for its input and registration. The renderer and `blade:check` share the parser, so a
rewritten echo is checked the way it renders.

```rust
use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration};

let views = MemoryLoader::new().view("page", "Hello, {{ GREETING }}!");
let env = Environment::builder(views)
    .echo_source(Registration::new("example.greeting", "1"), |source| {
        Ok(source.trim().eq("GREETING").then(|| "'ADA'".to_owned()))
    })
    .build();

assert_eq!(env.render("page", Default::default())?, "Hello, ADA!");
```

### Component tag namespaces and request facts

Register a tag namespace to give a prefix component family another spelling.
`<oxwire:counter :count="5" />` resolves like `<x-live-counter :count="5" />`
after registering `tag_namespace("oxwire", "live")?`. Paired tags use the same
attribute and slot rules, including `<x-slot:title>` for a named slot. Their closing
tags must match the written namespace and local name. Unregistered namespace tags
are plain text. Names are case-sensitive and must start with an ASCII letter,
followed by ASCII letters, digits, underscores, hyphens or dots. The lexer reserves
`x` and names beginning with `x-`. Namespaced tags follow the x-tag lexer rules
inside verbatim blocks, Blade comments, scripts and styles. Unregistered namespace
tags such as `<svg:rect>`, `<o:p>` and `<v:shape>` stay as written.

The engine supplies an opaque `CompileConfig` to `Loader::compile_with_config`.
Shared program caches key by that full configuration, including the namespace
mapping and component tag enablement. The default hook uses `Loader::compile`
only for default settings. Invoked tag names are not view cache keys.

```rust
use oxblade::{engine::Environment, extend::PrefixComponentRender, loader::MemoryLoader};

let views = MemoryLoader::new().view("page", r#"<oxwire:counter :count="5" />"#);
let env = Environment::builder(views)
    .tag_namespace("oxwire", "live")?
    .component_prefix("live", |_, _, component, out| {
        out.escaped(&component.request().environment)?;
        out.raw(": ")?;
        if let Some(count) = component.data().get("count") {
            out.escaped(&count.display()?)?;
        }
        Ok(PrefixComponentRender::Direct)
    })
    .build();

assert_eq!(env.render("page", Default::default())?, "production: 5");
```

The Laravel adapter offers the same `BladeEngine::tag_namespace(namespace, prefix)?`
registration. A prefix callback can write direct output or select a view and uses
the same limits for either spelling. Class and prefix callbacks can read request facts
through `ComponentContext::request()`, just as function directives can through
`DirectiveContext::request()`. Both return a shared reference to the render's
`RequestContext`. Standalone render entry points that do not take a context use
the default. The Laravel adapter supplies its existing render facts.

### Function directive argument labels

Inline and block function directives accept an optional `name: expression` label
on each argument. For example, `@badge('status', text: title + '!')` passes two
values in source order. `DirectiveArgs::iter_labeled()` yields each value with
`None` or `Some(label)`. `DirectiveArgs::iter_spanned()` also gives the argument's
byte range in the compiled source, including any label and colon.

Positional and labeled arguments can be mixed, and repeated labels are preserved.
Labels do not bind names or reorder arguments. Existing positional accessors and
checker signatures still use the original order. A callback can choose how to
interpret its labels.

### Function block directives

Register a paired directive with `EnvironmentBuilder::block_directive_fn(name, end, callback)`.
The names are case-sensitive and use the same word boundary and newline rule as inline function
directives. Put adjacent closers on separate lines. The closer takes no arguments. A missing,
mismatched or unpaired closer fails compilation with a source span.

Block registration methods return `Result<Self>`. A closing name cannot already be an inline
directive, and inline registration also returns an error if its name already closes a block.
This applies to template and function directives, helper-backed directives and include aliases.
Condition registration also returns `Result<Self>`. A block closer cannot occupy the base or
any derived name of a condition, regardless of registration order. Repeated blocks may share
a closer and may replace an opener. Shared loader caches key on all parser registrations,
including newline policy, so compatible syntax can reuse compiled programs across environments.

For example, this toy `@persist` adds a key to the markup so a client could identify the same
element across page updates. The directive itself does not store anything.

```rust
use oxblade::{engine::Environment, loader::MemoryLoader};

let blade = Environment::builder(MemoryLoader::new())
    .block_directive_fn("persist", "endpersist", |args, body, out, _cx| {
        out.raw("<div data-persist=\"")?;
        out.escaped(args.string(0)?)?;
        out.raw("\">")?;
        out.raw(body.as_str())?;
        out.raw("</div>")
    })?
    .build();

let html = blade.render_str(
    "@persist('sidebar')<p>{{ '<welcome>' }}</p>@endpersist",
    Default::default(),
)?;
assert_eq!(html, "<div data-persist=\"sidebar\"><p>&lt;welcome&gt;</p></div>");
```

The renderer evaluates the opening arguments first, then renders the body in a nested scope, then
calls the function with `(DirectiveArgs, &Html, &mut DirectiveOutput, &DirectiveContext)`. The body is
already rendered, so this API cannot skip its evaluation. Use `out.escaped(..)` for untrusted text
and `out.raw(body.as_str())` to forward the trusted body verbatim. The capture costs output bytes
even if discarded. Its first unchanged write to this output is already charged, while transformed
output, repeated writes and writes to other sinks cost bytes again.

The default registration records a variadic, unchecked argument signature.
`block_directive_fn_with_signature(name, end, callback, signature)` records explicit argument
types. `blade:check` checks the opening arguments against that contract and checks the body in
its nested scope.
A lazy callback registered with `block_directive_fn_lazy` receives a borrowed
`Body<'_>` handle instead of `&Html`. The opener arguments are still evaluated
first. `Body::render(&self) -> Result<Html>` captures the body in the block's
nested scope at the time of the call and returns owned trusted HTML. Dropping
the handle without calling it skips all body work and effects. A second call
returns an error even if the first one failed. A first unchanged write can
reuse the capture's output charge as for an eager block, and any control flow
out of the body continues after the callback returns successfully.

The lazy registration has the same syntax, collision rules and static body
checks as the eager registration. `block_directive_fn_lazy_with_signature`
provides explicit argument types. Shared compile keys distinguish lazy blocks
from both eager and unregistered blocks, but not different callbacks for the
same block registration.

Laravel packages can use these methods via `register_blade_extensions`.
Applications can register them through `BladeEngine::extend`.

## Where logic should go

A Rust Blade template can do what a Blade template does, short of PHP and I/O. Where logic belongs is a
policy, and the app's is the same as before full parity: a template is the page's markup plus presentation,
page logic is tested Rust. The production views hold 421 `@php` blocks and about 290 static calls into `App\…`, plus
220 `Str::`, `Number::` and `Carbon::` calls. Six places take them, in this order of preference:

1. **The handler's view model**, for anything about the page's data: summaries, counts, merged lists,
   structured data, anything that touches the database. Tested in Rust. ([The first look](#a-first-look) has
   one.)
2. **The template itself**, for presentation logic: a `@let`, a short `@code` block, a collection pipeline
   that shapes a list for display, arithmetic for a percentage. This is what full parity adds; the CLI keeps
   such code in place.
3. **A formatting helper**, for presentation of a single value: `number_format`, `str::plural`,
   `date(..).format(..)`. PHP-exact.
4. **An app helper or method**, for small pure functions of the app. Register the callable using
   `EnvironmentBuilder::helper` or `BladeEngine::helper`. The [extension example](#extending-rust-blade)
   shows registration and use from a template.
5. **A class component**, when a component computes something from its props. Blade has class components
   too (`App\View\Components\…`); here the class is a Rust struct and the template stays:

   ```rust
   /// `<x-ui.page-header>`: decides whether the breadcrumb trail is worth showing.
   #[derive(Deserialize, oxblade::Shape)]
   pub struct PageHeader {
       title: String,
       #[serde(default)]
       crumbs: Vec<(String, Option<String>)>,
   }

   #[derive(Serialize, oxblade::Shape)]
   pub struct PageHeaderView {
       show_crumbs: bool,
   }

   #[oxblade::component("ui.page-header")]
   impl PageHeader {
       fn view(&self) -> PageHeaderView {
           let single_self_link = matches!(self.crumbs.as_slice(), [(label, None)]
               if label.trim().to_lowercase() == self.title.trim().to_lowercase());
           PageHeaderView { show_crumbs: !self.crumbs.is_empty() && !single_self_link }
       }
   }
   ```

   The template keeps its markup and reads `show_crumbs`; its props come from the struct (its `@props` line
   goes). A view-backed class component's `view()` may also take the component's attribute bag and its
   slots, which the layout below needs.

6. **A direct-render component**, when a component is code, not markup, and is called often. `<x-ico>`,
   which today resolves an SVG in a 25-line `@php` block, renders 30 to 150 times per page; a round trip
   through JSON per icon would cost more than the rest of the page. It writes into the output directly, with
   borrowed props, its attribute bag and its slots:

   ```rust
   #[oxblade::component("ico")]
   impl Ico {
       fn render(&self, cx: &ComponentContext<'_>, out: &mut Output) -> oxblade::Result<()> {
           let name = icon_map::resolve(self.name.as_deref().or(self.emoji.as_deref()));
           icons::lucide(name).write(out, self.size, cx.attributes().except(&["class"]), cx.attributes().get("class"))
       }
   }
   ```

   The SVGs are embedded at compile time (the Icons package).

The app layout's `@php` can't be computed in a middleware alone: the document heading comes from the
rendered `title` slot, SPA navigation combines a request flag with the layout's `spa` prop, and compact navigation
also depends on its `sidebar` prop. So it splits in two:

1. **Request facts**, shared once per request by a middleware (a typed shared view model):

   ```rust
   #[derive(Serialize, oxblade::Shape, oxblade::Shared)]
   pub struct RequestFacts {
       pub compact_nav_flag: bool,
       pub spa_flag: bool,
       pub conversions: Option<serde_json::Value>,
       pub current_route: Option<&'static str>,
   }
   ```

2. **The layout as a class component**, which computes the final values after its props and slots exist:

   ```rust
   #[oxblade::component("layouts.app")]
   impl AppLayout {
       fn view(&self, slots: &Slots, facts: &RequestFacts) -> AppLayoutView {
           AppLayoutView {
               document_heading: document_heading(self.heading.as_deref(), slots.text("title")),
               spa_navigation: self.spa && facts.spa_flag,
               compact_nav: self.sidebar == "site" && facts.compact_nav_flag,
           }
       }
   }
   ```

A class component's lifecycle is fixed: props are deserialized, slots render at the call site, then `view()`
runs with both, then the template renders with props, slots and the computed fields. A computed field may not
share a name with a prop or slot (`check` rejects it). `check` adds shared view models' fields to every
template's scope, as the framework's shared data reaches every view.

### Other helpers in production views

| In PHP views | Count | In Rust Blade |
| --- | ---: | --- |
| View composers (`BreadcrumbServiceProvider`, `FilterOptionsComposer`, `AuthShowcaseComposer`) | 7 composers | A typed `.composer(..)` where it only reshapes data; the handler's view model or a shared view model where it queries |
| Pagination: `->links()`, `->hasPages()`, `->total()`, `->firstItem()` | 56 / 51 / 62 / 11 | The framework's paginator in the view model, with Laravel's methods (`paginator.links()`, `has_pages()`, …) and a port of the app's pagination view |
| `request()->…` | 68 | Request facts in shared data (current route, query values the page shows) |
| `now()` | 31 | `now()` over the framework's clock, so the frozen clock in parity tests applies |
| `auth()->user()`, `auth()->check()`, `auth()->id()` | 34 | The shared `auth_user` value |
| `nl2br(e($text))` | 4 | `nl2br(text)`, which escapes, then inserts `<br />` like PHP, and returns trusted HTML |

### Trusted markup in view models

`{!! !!}` needs a value the engine knows is trusted. The framework's `View::with_html("body", html)` covers a
top-level value. The production app also has nested ones (a forum post's `formatted_content` inside a list of posts; about
10 of its 27 `{!! !!}`), and view data reaches an engine as `serde_json` values, which carry no "trusted"
flag.

**Design: provenance per view.** `oxblade::view(model)` serializes the view model itself, with the engine's
own `serde::Serializer`, which produces the `serde_json` tree and knows the JSON path of every value it
writes; `oxblade::Html` serializes as a plain string, and the serializer records its path and exact string
(`posts/3/body`, `<p>…</p>`). The record travels **with this one `View`** as a top-level markup entry
(`with_html("__oxblade_trust", ..)`): markup entries can only be set through the framework's `with_html`,
never by serialized data, and the derive rejects a field of that name. A cloned `View` carries its own copy;
two views of the same name each carry their own.

At the start of a render the engine resolves each recorded path in the **final** data layers and keeps it
only if the value there is still exactly the recorded string. A later `.with(..)` that replaced the field, a
shared value that shadows it, or an include override that passes plain text therefore loses trust instead of
inheriting it. The surviving values are marked by node, not by path, so trust follows the value through
`sort_by`, `filter` and `take` (which return the same nodes) and is lost by anything that builds a new string.
Nothing in the data marks trust, so:

- `@json`, `@js`, an API response, a log line, a cache or `assert_view_has` sees a plain string;
- a user-controlled `serde_json::Value` field (`schema`, `conversions`) can't make itself trusted;
- `oxblade::Html` has no `Deserialize`, so trust can't come back from a cache or a request;
- data shared by middleware and `data!` maps carry no provenance: there, only `with_html` is trusted.

The first draft used a secret per-process token inside the serialized data; all three reviewers showed it leaks
through `@json(post)` and any other serializer, after which user data could forge it. The second round
(Astra) showed that an ordinary `Serialize` impl can't know its path and that a scoped guard ends before the
render; the engine's own serializer, the markup-entry transport and the string check answer both. M0 proves
the transport with public API only: a clone, two outstanding views of one name, a reordered list, and an
override with plain text.

**HTML is not JavaScript.** `{{ }}` escapes for HTML. Inside an attribute that Alpine or an `on*` handler
runs as JavaScript (`@click="tab = '{{ key }}'"`), HTML escaping doesn't make data safe, in Blade or here.
`check` warns on an echo inside such an attribute and suggests `@js(key)`.

## Architecture

### Decision: an interpreter over compiled instructions, plus a static checker

| | A. AST interpreter (`rustblade`) | **B. Compiled instructions, interpreted (chosen)** | C. Rust code generated per template (Askama, Sailfish) |
| --- | --- | --- | --- |
| Hot reload | Yes | Yes | No: a template edit recompiles the crate |
| Package views (embedded) | Yes | Yes | Only if compiled with the app |
| Type safety | None at run time | `check` in CI against the view-model types | Full, at compile time |
| Speed | 2 to 2.7 times MiniJinja's time on loops, includes, components | Gate: within 1.3 times MiniJinja; aim: parity | Fastest |
| Compile time | None for views | None for views | Grows with the 36,000 lines of templates; on the Pi (`jobs = 2`, no `--release`) a view edit means a rebuild of the views crate |
| Error lines | Yes | Yes | Through generated code, with spans mapped back |
| `route()` | Name lookup at run time | Alias table or name lookup | Typed calls (`url::route(handler, ..)`) |
| Effort | Lowest | Medium | Highest (codegen, span mapping, incremental builds) |

**Why B.** The rewrite ports 490 views by editing, rendering and comparing, hundreds of times a day, on rz
and on the Pi. Rebuilding Rust for each template edit (C) would make that loop minutes instead of a browser
refresh, and the edge cache means render speed is rarely what a visitor waits for. C's real advantage, type
safety, is what `check` provides in CI, and the runtime stays strict as a backstop. B differs from A in where
the time goes: names resolved once, static text merged, data borrowed instead of converted a second time.
The choice between A and B is not final: M0 measures both on the same fixtures, and the simpler one wins
unless the other is clearly faster. If a profile ever shows the interpreter matters, a code-generating
backend can reuse the parser and checker; it is not planned before 1.0.

### Pipeline

1. **Lexer.** Hand-written over bytes, with spans (`u32` offsets; line and column computed only for
   errors). It knows Blade's rules: the known-directive table (unknown `@names` are text), the `\B@` rule
   (W7), `@@`, `@{{`, `@verbatim`, comments, component tags in all their forms (`<x-name>`, `<x:name>`,
   `</x-slot:name>`, tags over several lines, quoted attribute values containing `>`, `:disabled="count > 0"`,
   Alpine's `@click.prevent.stop`), and balanced parentheses in directive arguments that respect string
   literals. A second **lossless mode** keeps PHP
   expressions as opaque spans for the migration CLI, so both tools share one reading of Blade.
2. **Parser.** Recursive descent into a typed AST: text, echo, raw echo, directive blocks, component calls
   with attributes and slots, expressions. It recovers after an error and reports every error in a file
   (`check` needs that; `rustblade`'s syntax notes say its parser stops at the first, though its
   architecture notes describe a tolerant mode).
3. **Compiler.** Lowers the AST into a flat instruction list per template: adjacent static text merged into
   one pre-built string, whitespace rules W2 to W5 applied at compile time (W6 and W9 trim rendered output,
   so they run at render time), local names (props, loop variables, `@let`) resolved to frame slots, data paths pre-split with
   their keys interned, component and include targets resolved to slots in a program table (looked up with a
   generation number, so editing a leaf component recompiles only that leaf, and no program holds a stale
   pointer to another), helper names resolved to function pointers, `@code` statements and closures lowered
   to the same instructions with their own frame slots, method calls resolved by the receiver's static type
   when the view model's `Shape` gives one, and template directives expanded.
4. **Virtual machine.** Runs the instructions against a frame stack and writes into one `String` (sized
   from the previous render of the same view). Escaping has a fast path that copies runs without `&<>"'` in
   one go. Collection methods run as native Rust over borrowed values; a closure is a slice of instructions
   called per element.

### Values

Data arrives as the framework's `serde_json` maps in layers (shared, request, view, markup). The VM reads
them **by reference**: a runtime value is either a borrowed `&serde_json::Value`, an owned scalar or string,
or one of the engine's own kinds (trusted HTML, slot, attribute bag, loop, collection, date).

**Lists and maps are Rust's.** A list is a `Vec`, a map an `IndexMap` (ordered, as PHP's arrays and the
framework's `serde_json` are). Collection methods keep Laravel's names and return what Rust would: `filter`
on a list returns a list, renumbered, where Laravel keeps the old keys; `@json(xs.filter(..))` therefore prints
`[…]` where PHP prints `{"1": …}`. A migrated template that relied on kept keys gets the kept keys
from the CLI as `php::array_filter(..)` (PHP's key-keeping filter; `php::json_encode` then prints the object PHP prints), which is rare: the template has to print the keys or `@json` the result. Mutation is Rust's: `push`,
`insert` and `retain` change a `let mut` binding (copied on first write from borrowed data); on view data
directly they are a `check` error. A list in a condition is a `check` error, so PHP's "an empty Collection is
truthy but an empty array isn't" never arises; `filled(xs)` and `xs.is_empty()` mean the same for both.

**Receivers of app methods.** A type with `#[oxblade::methods]` must also be `Deserialize`, which the macro
checks; that is the receiver adapter. A template that calls a method on a value whose type the compiler
can't know (untyped data) must declare it (`@props(city: CityCard)`, or a typed view model), unless only
one registered type has a method of that name. The layers are searched in the
framework's order (view data, then request data, then shared data; markup replaces a name in every layer)
without merging them into a copy.

That avoids a **second** conversion, not every one. The framework already serializes the view model into a
`serde_json` tree when the view is built (its issue #528, and pull request #554 for MiniJinja, are about this
cost), and some values the engine builds itself: list and map literals, helper results, slot buffers,
class-component props. Each render owns those in a per-render arena that is charged against the output
limit. Class components get a **typed fast path**: props that are literals or come straight from the view
model are handed over without a JSON round trip, which matters because `<x-ico>` is the most frequent tag.
Benchmarks measure both the warm render and the whole path from the Rust struct to the response
([performance](#performance)). `rustblade` converts all data into its own value tree on every render, which
its benchmarks don't measure.

### Caching and hot reload

- Compiled programs are cached per application (keyed by the `ViewFinder`, as the framework asks of engines,
  through a `Weak` pointer checked with `Weak::ptr_eq`, so a finder freed by one test and an address reused
  by the next can't share programs) and view name, behind a read-mostly map. Outside debug mode a view compiles on first use; an optional
  `warm()` at boot compiles every view so a broken template fails the deploy's health check instead of a
  visitor.
- In debug mode (`Template::debug()`), each render resolves every template the program depends on again
  through the finder (so a new override in `resources/views/vendor/…` or a new higher-priority file wins) and
  compares a hash of its contents with the compiled one, recompiling what changed. Hashing a few kilobytes per
  render costs nothing in development and catches same-length edits and atomic saves that modification times
  miss. Edit, refresh, done; no file watcher, no restart.
- Template roots are trusted. The finder validates view names and checks `is_file()`; it doesn't confine
  symlinks, and the engine doesn't claim to.

### Independent regions

Regions are a package extension, distinct from Blade fragments. Fragments capture output
from a full render. A region can be entered without running its caller.

```rust
use oxblade::{engine::Environment, loader::MemoryLoader, region::Registration, value::ValueMap};

let loader = MemoryLoader::new().view("page", "@part('name')<p>Body</p>@endpart");
let env = Environment::builder(loader)
    .region_view("page")
    .region_fn("part", "endpart", Registration::new("example.part", "1"),
        |region| {
            let capture = region.render_body_plain(ValueMap::new())?;
            region.out().write_body(capture)
        })
    .unwrap()
    .build();

assert_eq!(env.render("page", ValueMap::new()).unwrap(), "<p>Body</p>");
```

Register the same pair on the Laravel `BladeEngine` or through its `extend` builder or
package extension snapshot. The pair is case-sensitive and both directives consume a
following newline. Unregistered region spellings remain literal text, like other unknown
directives. Register distinct names for the opener and closer. Neither name may
overlap another directive or any of a custom condition's derived names. A replacement
region pair may reuse names from an earlier region registration.

- `Region::mode` identifies inline and standalone invocations. Inline callbacks can inspect
  the invocation before calling `eval_caller_args`. A standalone entry has no caller scope.
- `Region::render_body(scope, prologue)` starts with exactly the supplied data layers,
  applicable lexical source imports, helpers, and request facts. Caller locals and implicit
  layers are absent. The prologue can evaluate the opener in that scope and add overlays.
  Both opener sites accept labels and expose their spans using the ordinary directive
  argument API. Use `region_scope` to declare the body and overlay shape to the checker.
  The checker marks opener evaluation as runtime-dependent because callbacks choose its scope.
  Isolated includes and components inside a region keep request facts but inherit neither
  its package bindings nor the application’s shared view layers. Without a definite
  binding of the same name, the checker treats the request user as possibly absent.
  Use `user ?? "guest"` or guard the read with `isset(user)`.
- `Region::selection` yields the legacy unbound selector only for a trusted catalogue key
  registered at boot with `region_view`. Keep selectors in trusted mount state, distinct
  from application tokens received over the wire. `Environment::render_region` reopens
  the key and checks its revision, kind and entry. Equivalent unbound core environments
  can reopen a legacy selector. Hosts can opt in to `Region::bound_selection` with
  `EnvironmentBuilder::bind_region_selections`; this checks the origin and output mode
  and cannot be reused directly after the environment is rebuilt. The Laravel adapter supplies
  bound selections during eligible explicit renders only and accepts only those on its
  update path. Missing, stale or foreign selections are load errors. The diagnostic
  filename, including `<inline>` on
  raw strings, is never used as a loader key. Catalogue keys must resolve to current source bytes. An opaque
  anonymous component lookup cannot issue a selector. An explicit component alias can
  supply a known key. In Laravel, `render_region_with_request` uses the application's
  registered Blade engine and finder to enter that same core path. The function takes the
  update's request facts and does not render the caller or fall back to a full view.
- A bound selection can yield a `SelectionDescriptor`. An unbound selection cannot.
  The descriptor omits process identity. It is a capability kept in authenticated mount
  state or authenticated as part of a signed snapshot, never inferred from request data.
  Laravel can re-mint it into the current registered engine after the finder is
  captured through an ordinary Blade dispatch or explicit boot warm-up.
  It reopens a trusted catalogue source using the recorded lookup, checks the raw and
  compiled revisions and current compiler configuration, and checks the exact region.
  Re-minting charges expansion, view depth and preparation work without running the
  region or its caller. The versioned encoding detects corruption, not forgery.
  A host can also preflight a live selection before running an action. Rendering
  still checks the current source because it may change after the preflight.
- `RegionState` is host-owned data, not a template variable. Nested invocations inherit it
  unless a prologue overrides it. View and directive callbacks can read request extensions
  attached with `RenderBudget::with_extension` on the request's budget handle.
- An inline body shares the caller's stacks, sections and once keys. A standalone render starts
  with fresh state unless the request supplies a [shared stack and once store](decisions/wp57-shared-render-state.md).
  Its sections are also fresh unless the store [opts in to shared sections](decisions/wp73.md).
  Both finalize as views, including leading byte trimming and layouts. Loop transfers cannot
  cross the boundary. Region callbacks and callbacks in region bodies receive the active
  budget. A nested render using that request shares the counters and still obeys tighter
  limits on its own environment.
- A standalone entry is charged to the expansion budget before the source is reopened.
  Every invocation uses shared render depth, even if its callback skips the body. Every
  body execution charges one expansion unit before the prologue, including empty repeats.
  Collection expansion in either opener evaluation site and inside the body uses
  the effective response budget.
  HTML writes and repeats are charged. Forwarding a charged capture with `write_body` consumes
  it without charging the same budget a second time.
- Shared loader caches add the effective region directive pairs and their registration
  IDs and versions to the ordinary parser settings in `CompileConfig`.
  The cache also checks source, diagnostic mapping and span
  file ID. Renders and precompile use the same cache path. Bump the
  registration version when lowering rules change. Environments without region
  registrations keep the previous compilation keys and output bytes.

### Errors

Every error is a framework `TemplateError` with path, line, the template's source (so the debug page shows
it, embedded package views included) and the chain that led there:

```text
no field `nmae` on `country` (CountryCard); it has `name`, `code`, `slug`
  --> resources/views/libraries/country.blade.html:2:63
  in <x-layouts.app> slot `title`, from libraries.country
```

Render limits stop runaway templates: depth 64 for includes and components, caps on output size, loop
iterations, elements a collection method may produce (`chunk`, `flat_map`, `range`) and the size of a
template directive's expansion, all configurable.

### Concurrency

Programs are immutable and shared (`Arc`, `Send + Sync`). Each render has its own frames and,
by default, its own stacks and `@once` set. Callers may opt into shared stacks and once keys by
attaching a request-scoped handle to the render budget, as specified in
[WP57](decisions/wp57-shared-render-state.md). No global mutable state besides the cache.

## Integration with Laravel for Rust

### The engine

A service provider registers the engine after MiniJinja, with the builder shown under
[extending Rust Blade](#extending-rust-blade):

```rust
impl ServiceProvider for BladeServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.views().engine("blade.html", crate::views::blade());
    }
}
```

The adapter implements `laravel::view::Engine::render(&self, template: &Template<'_>) -> Result<Html>` with
only public framework API:

| Engine need | Framework 0.2.0 API |
| --- | --- |
| The template's source, embedded or on disk | `Template::source()`, `Template::path()` |
| Includes, components, layouts | `Template::finder().find_with(name, &["blade.html"])`, which handles namespaces and `vendor/` overrides |
| Data | `Template::data_layers()` (shared, request, view, markup) |
| Fragments | `Template::block()` |
| Plain-text mail bodies | `Template::is_plain_text()` (escaping off). It can't tell a mail's HTML render from its generated text version, which `oxblade-mail` needs; M9 has an integration gate for that (an upstream issue for a public `Template::format()` if needed) |
| Debug mode, configuration | `Template::debug()`, `Template::config()` |
| Session, CSRF, old input | `Template::session()` (token and old input), `Template::old_input()`; never the ambient `session::csrf_field()` |
| URLs | `url::to`, `url::vendor_asset`, `url::route(handler, params)` (typed; the alias table calls it), and `url::route_named` with `url::Params` once [#828](https://github.com/laravel/rust-framework/pull/828) lands |
| `@inject`, class components' `#[inject]` | services registered with `app.instance(..)`, taken at boot |
| Package Blade extensions | `ServiceProvider::config` collects contributions in provider order, `ServiceProvider::boot` builds them once |
| `@context` | `laravel::context` |
| `@can` | the framework's policies, run by the handler into an abilities snapshot |
| Vite, CSP nonce, head tags | `view::vite`, `view::csp_nonce`, `head::render` (`@js` is the engine's own: the framework's `view::js` always writes ``JSON.parse(`…`)`` with backticks, which isn't PHP's `Js::from`) |
| Errors with lines | `TemplateError::new(..).line(..).contents(..)` |

### Beside MiniJinja

The framework keeps MiniJinja for `.html`. Its own mail and error views, and any package's MiniJinja views,
render as before. For a name without an extension the finder tries the most recently registered engine first,
so `view("places.show")` finds `places/show.blade.html` before `places/show.html`, provided the engine is
registered after MiniJinja; a test pins that order for dotted names (`users.index`) and explicit file names
(`users/index.blade.html`). A bare path-style name (`users/index`) fails the finder's name validation in 0.2.0,
as it does for MiniJinja. A Rust
Blade template can't
include a MiniJinja one or the other way round. The framework's own mail layouts stay MiniJinja; an app that
wants Laravel's Markdown mail components in Blade uses `oxblade-mail` (M9).

### Shared data, packages and testing

- `views.share(..)`, `laravel::view::share(..)` in middleware, `View::with_html` and `data!` all work
  unchanged, since they live in the framework.
- A package ships Rust Blade views by embedding them (`laravel::embed!`) under a namespace;
  `<x-billing::row>` and `@include('billing::partials.total')` resolve through the finder, and an app
  overrides them in `resources/views/vendor/billing/`.
- The framework's view assertions (`assert_view_is`, `assert_view_has`, `assert_see`) work as for MiniJinja.

## The upstream pull request

**Scope: one routing change, nothing else.** Reviewers judged a single pull request with eight API additions
too wide for a repository that changes daily and for a first outside contribution. So: an issue, then one
small pull request, then separate issues only for gaps we actually hit.

**Upstream so far (4 December 2026).**

- Issue [#784](https://github.com/laravel/rust-framework/issues/784), "Template engines other than MiniJinja
  can't build route URLs by name", opened by us on 3 December after searching the open and closed issues and
  pull requests. No reply yet.
- Pull request [#828](https://github.com/laravel/rust-framework/pull/828), "Build route URLs from a handler's
  name outside templates", opened on 4 December at the owner's request rather than after a reply. Based on
  0.2.0 (`6156f0e`), it changes 9 files (+260, −27):
  - `laravel::url::route_named(name, parameters)`, the lookup MiniJinja's `route()` does (the handler's path
    or any end of it after a `::`), with the same error messages, no longer behind the `minijinja` feature;
  - a public `url::Params` builder: `Params::new()`, `push(value)` and `push_named(name, value)` (a name pushed
    twice is kept twice, as `[(name, value)]` pairs are, hence not `insert`);
  - MiniJinja's `route()` rewritten over both, so the lookup lives in one place;
  - tests in `tests/routing.rs` (paths and suffixes, unknown and ambiguous names, a missing parameter,
    positional, named and mixed `Params`) and docs in `docs/urls.md` and `docs/views.md`.

  `cargo fmt`, `cargo clippy --workspace --all-targets --all-features -D warnings` (CI's configuration), the
  `http` suite (673 passed) and the doc tests pass locally. The pull request names two open questions for the
  maintainers: `push_named` against `insert`, and a second type called `Params` beside the
  `laravel::routing::Params` extractor. After the second review round it also documents and tests a name
  pushed twice (the first fills the placeholder, the rest go in the query string), and an outside crate builds
  against it with MiniJinja off.
- What the reviewers expect maintainers may ask: to split it into the lookup and the builder; a smaller
  `RouteParams` for `Vec<T>` instead of a public `Params`; chaining builders. We answer and adapt rather than
  argue. For our own use it leaves two gaps the engine fills itself: `route_named` returns absolute URLs
  (`route(.., false)` strips the origin), and `check` re-implements the name rule to ask "does this name
  resolve" without building a URL.
- Merged pull request [#516](https://github.com/laravel/rust-framework/pull/516) (not ours) indexes handler
  names in the route table, so the lookup no longer sorts every handler per link.
- The route listing `check` needs is already public: `Application::routes()` iterates the route table, and
  `check` runs as a test or a console command, both of which have the `Application`.
- Pull request [#554](https://github.com/laravel/rust-framework/pull/554) (open, not ours) makes MiniJinja's
  view data lazy and changes how `Template` holds data layers; the adapter follows whatever lands.

**Not in it**, each a separate issue only when a package hits it: `RouteParam` for `serde_json::Value` (an
engine can implement `RouteParam` for its own value type today), a public form of the `{post:slug}` field
rule (`__to_route_field` is doc-hidden), `error(field, form)`, `feature(name)`
(private `ShareFeatures` state), several fragments per render, Vite fonts, a public `Template::format()` for
mail text versions, and any marker for trusted HTML inside view data.

**If it is slow or declined.** Nothing in the production migration waits for it: the alias table uses public API
(`laravel::url::route`). Only the community form `route("module::handler")` without a table needs it, and the
engine can ship that form behind a feature once a framework release has it. We answer review comments and
don't push for a merge.

## Type checking

`check` validates Blade templates against available view-model shapes and registered signatures before deployment.

### What it checks

- Every name, field and index against the view model's type, shared data and the template's own locals.
- `Option` handling: reading `city.country.name` when `country` is `Option<…>` is an error; `?.`, `??`,
  `@isset`, `@if (country.is_some())` narrow it.
- `{!! !!}` only on trusted HTML.
- Loops over lists, maps and ranges only; `loop` only inside one.
- Component calls: required props passed, prop types, unknown named slots, kebab-case to snake_case.
- Includes: each partial in its caller's scope, with typed creators and composers applied after
  explicit include data.
- Helper calls: argument count and types from builtin signatures and the effective package and
  app registrations. The same registrations supply class components, aliases and tag prefixes.
- `route('name', …)` and `action('handler', …)`: literal names resolve through the available
  route metadata, and the parameters fit each route's placeholders.
- Arithmetic and `+` between the right types; casts from types that convert; closures typed from the list
  they run over (`cities.filter(|c| c.score >= 80)` knows `c` is a `CityCard`), and collection methods typed
  generically (`group_by` gives an ordered map of lists).
- Method calls on app types against their `#[oxblade::methods]` signatures; `@inject` types; custom
  directives' expansions; conditions' argument types.
- `@code`: a name declared before use, `let mut` before a change, no use after `@unset`; a change to a
  binding ends what an earlier `if` had proved about it.
- Conditions are `bool`; arithmetic and comparisons between one type; no implicit conversion anywhere. A
  report lists every `php::` call per template, so the remaining PHP-isms are a number that can only go down.
  Loop control is an exception to Boolean-only arguments: `@break` and `@continue` accept a Boolean
  condition or a positive integer depth. Literal depths must fit the enclosing loops and switches.
  Computed depths are checked at runtime.
- Named slots: a component's template may read any slot as optional (`isset(footer)`); `@props` can list a
  slot as required, and then a call site without it is an error. An anonymous or legacy component
  without an explicit slot contract receives the named slots supplied at its call site. A default
  for an untyped prop supplies the value when omitted or `None` without fixing the type of other
  values supplied at an anonymous or legacy component call.
- `@can` calls each view model's abilities snapshot must cover; composers' typed output added to the views
  they match.
- `RUST-BLADE-TODO` markers left by the migration (errors); `@switch` without `@break`, an echoed bool,
  and unused view-model fields (warnings). `@dd` and `@dump` warn in debug mode and fail the
  check when the render policy disables them, without checking their operands in that case.
- `==` between different types (an error; PHP's loose `==` is flagged by the migration CLI).
- `@let` names read outside their block; computed class-component fields that shadow a prop or slot.

### What it can't prove

`check` reports two kinds of result: **errors** it proved, and **unchecked paths** it couldn't. Unchecked
are: an index into a list (it may be out of range at run time), a dynamic component name, a dynamic route
name, an `Any` value (`serde_json::Value` fields), a method called on an `Any` value, a division whose divisor
may be zero, and anything a middleware shares when the checker can't tell that the middleware ran for that
route. Each unchecked path is listed with file, line and reason, under a stable identifier; the app keeps the
accepted list in the repository, and CI fails on any new identifier (a total count would let a new unchecked
path hide behind a resolved one). `@can` is checked for a well-formed requirement; whether the snapshot covers
the actual user, model and key is checked at render time.

### How types reach the checker

View data is `serde_json` by the time an engine sees it, so types must come from the Rust side.

```rust
#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("places.show")]
pub struct CityShow {
    pub city: CityCard,
    pub tabs: Vec<Tab>,
    pub costs: Option<CostSummary>,
}
```

- **Our own `oxblade::Shape` trait and derive, not `schemars`.** The first draft used `schemars`; all three
  reviewers found the problem: `schemars` 1.2 implements its trait for `jiff` 0.2 while the framework uses
  `jiff` 1, and it knows nothing of `ulid`, the framework's paginators, `Html` or `#[model]` types. The orphan
  rule means an app can't add those impls itself; a trait we own can. `#[derive(oxblade::Shape)]` reads the
  struct and serde's common attributes (`rename`, `rename_all`, `skip`, `skip_serializing_if`, `default`,
  `flatten`, `tag`, `content`, `untagged`, `with`); an attribute it doesn't understand is a compile error
  that asks for an explicit `#[shape(as = …)]`. The core implements `Shape` for the standard library,
  `serde_json::Value` (as `Any`), `indexmap`, and, behind features, `jiff` 1, `ulid`, `uuid` and
  `rust_decimal`. The core's `Html` type represents trusted markup. View models are checked as they
  **serialize** (what the template receives); class-component props as they **deserialize** (what a call
  site may pass).
- Absent, nullable and required are three different things: a field with `skip_serializing_if` may be
  missing (the template must guard it with `??` or `isset`), an `Option` without it is present and may be
  `None`, and everything else is required. `$ref`s, recursive types, tagged enums (`tag`, `untagged`),
  tuples and fields with custom serializers (`with = …`, reported as `Any` unless annotated) are specified
  and tested.
- `HashMap` iterates in no fixed order, which breaks byte parity, so `Shape` is not implemented for it:
  view models use `IndexMap` or `BTreeMap`. The core crate enables `serde_json`'s `preserve_order` itself, so
  map order holds without the framework too.
- Component props get a `Text` type: anything that prints (string, integer, float, `None`), because callers
  pass `value="47%"` and `:value="count"` to the same prop.
- The derive macros record each type's name and source location (for messages like the one below) and keep a
  registry of named types, so a component prop can be typed `CountryCard`.
- `#[derive(oxblade::View)]` registers the view name and type with `inventory` and adds
  `oxblade::view(model)`, so a handler can't pass the wrong struct to a view.
- `#[derive(oxblade::Shared)]` registers shared data. `#[oxblade::methods]` and `#[oxblade::component]`
  generate method and component registrations. Helpers use explicit builder registration.
- The checker's types: bool, integer, float, string, `Text`, trusted HTML, date, `Option<T>`, list, tuple,
  map, struct, enum, closure, range, paginator, service and `Any` (for `serde_json::Value` fields, with a
  warning). Inference is bidirectional where it must be: a collection method pushes its element, key and
  value types into a closure's parameters and takes the closure's result type back (`filter`, `map`,
  `reduce`, `map_with_keys`). Collection calls accept a list/map union, preserve both possible
  shapes through shape-preserving methods, and infer a list for `collect` of a known scalar.
  Combining collections accounts for the types of values from both sides. For ordered list
  combinations with known positions, `first()` and `last()` can select an exact type.
  Helper and constant lookups resolve `@use` aliases in the current view.
  When a literal match guard makes an arm unreachable, that arm does not contribute to the
  result type. The checker still checks the arm's expressions for errors.
  `loop.parent` is a `Loop` inside a nested loop, not an `Option`; a fixed-length
  list literal fits a tuple type (`[['Libraries', url], [name, None]]` for `Vec<(String, Option<String>)>`),
  since PHP has no tuples. There is no inference across templates. Helpers and methods declare optional
  trailing parameters as `Option<T>` and variadic ones as a final slice, so `number_format(n)` and
  `number_format(n, 2, ',', '.')` both check. Function directives may register argument signatures.
  The checker visits argument expressions for callbacks without signatures and reports the call as
  unchecked. A condition's argument types come from its registered signature.
- **Which templates.** `inventory` only sees types linked into the test binary, so `check` also walks
  `resources/views/**/*.blade.html` on disk and the registered view catalogue. It first visits linked
  model roots and their dependencies, then checks the other discovered sources with caller data marked
  as unknown. Package directories and embedded views that the finder cannot enumerate can be
  supplied through the checker source catalogue. A registered class component with a known default
  view reports an error at its tag if that view is absent from enumerable sources. A resolver that
  cannot establish absence reports an unchecked source lookup instead. Registered default class
  views are separate entry points. The `#[component]` macro supplies projected prop names and
  exposed method names and arities. These bindings follow ordinary includes and layouts, including
  partials with `@props`, but do not
  leak to an isolated include or to the same template reached from an ordinary page. Computed targets
  and custom output hooks are unchecked at the caller. A registration without metadata can have an
  unchecked bare call in its possible default view on the class path only. The checker never constructs
  the class to find its bindings. Migration markers are errors even with runtime-dependent bindings.
- **Partials included from many places** are checked once per distinct caller scope, memoized, and one typo
  is reported once with the list of callers. Because method calls are resolved from static types, the
  compiler likewise **specializes** a partial or component per distinct input type and caches one program per
  (view, input type); untyped callers share an unspecialized program that dispatches by method name at run
  time. One caller's types never decide another's dispatch. A partial may declare what it expects with `@props`, which
  then replaces the caller scope as its contract.

### How it runs

As a test in the app, so CI needs nothing new, and as a console command for local use:

```rust
#[laravel::test]
async fn views_pass_the_type_check(app: Application) -> laravel::Result<()> {
    oxblade_laravel::check(&app).run()?.assert_clean();
    Ok(())
}
```

```text
$ cargo run -- blade:check
error: no field `ratting` on `CityCard`; did you mean `rating`?
  --> resources/views/places/partials/score.blade.html:14:31
   |
14 |     <b>{{ number_format(city.ratting, 1) }}</b>
   |                              ^^^^^^^
   = note: `city` is `CityCard` (src/views/places.rs:12), from `places.show`
error: `<x-ui.kpi>` needs the prop `value`
  --> resources/views/taxes/index.blade.html:31:9
error: route `places.show` has placeholders {country} and {city}; this call passes one positional value
  --> resources/views/rankings/table.blade.html:22:30
3 errors in 490 templates (1.8 s)
```

A view rendered with an ad hoc `data! { .. }` map has no registered model. The checker reports reads
from that data as unchecked. Prefix handlers also leave their prop and slot contracts to runtime.

## Migration CLI

`oxblade migrate` converts PHP Blade into Rust Blade. It is a command-line tool in the same repository, built
on the engine's lossless lexer and on `mago-syntax` (the parser of the Mago PHP toolchain, MIT/Apache, 1.62,
maintained) for the PHP expressions inside.

```text
oxblade migrate resources/views --out next/resources/views --config oxblade-migrate.toml --report migrate-report.json
oxblade migrate --diff 84c67a137..main resources/views --out next/resources/views   # re-apply PHP changes
oxblade report migrate-report.json                                                   # a Markdown summary
```

Use `oxblade lang lang --out next/lang` to export static PHP language arrays and copy locale JSON into
oxblade's dictionary layout. The command reads PHP as data and rejects dynamic expressions. Use `[types]` to
declare collection receivers and item fields, as in `items = "list"` and `"items[].price" = "float"`, and a
scalar prop type the same way. Use `[helpers]` to map a pure item method, with a key such as
`'items[]->label'`; the mapped function receives the item and any literal arguments.

### Rules

| PHP | Rust Blade | How |
| --- | --- | --- |
| `$camelCase` | `snake_case` | Automatic, consistent across the file and its view model; keys of associative data (`$row['firstName']`) are kept as they are |
| `$a->b`, `$a?->b`, `$a['b']` | `a.b`, `a?.b`, `a['b']` | Automatic |
| `===`, `!==`, `and`, `or`, `xor`, `!` | `==`, `!=`, `&&`, `\|\|`, `^`, `!` | Automatic. PHP's loose `==` and `!=` become `php::loose_eq(a, b)` unless the CLI proves Rust's `==` gives the same answer (same type is not enough: `"01" == "1"` is true in PHP); `@switch` with string cases the same way |
| `null`, `[...]`, `['a' => 1]` | `None`, `[...]`, `{ a: 1 }` | Automatic |
| `$a ? $b : $c`, `$a ? $b : null`, `$a ?: $b`, `@if ($x)`, `empty($x)` | `if c { b } else { c }`, `if c { b }`, `if filled(a) { a } else { b }`, `@if (filled(x))`, `blank(x)` | Automatic, by the condition's type: a `bool` stays, a string or list gets `filled`, a number `!= 0`, and `php::boolval(x)` only where PHP's answer differs from `filled` (`'0'`, `0`, `0.0`) and the types can't rule it out |
| `+ - * / %`, `**`, `intdiv`, `++`/`--` in `@php` | Rust's operators, `as f64` where PHP's `/` would give a float, `a.pow(b)`, `/` for `intdiv`, `+= 1`/`-= 1` | Automatic; a numeric string in arithmetic becomes `php::floatval(x)` or `php::intval(x)`, and an echoed computed float `php::echo(..)` |
| `'x'.$a.'y'` | `'x' + a + 'y'` for strings, `format('x{}y', a)` otherwise | Automatic, from the types it knows |
| `(int)`, `(float)`, `(bool)`, `(string)`, `(array)` | `as` between numbers; `php::intval`, `php::floatval`, `php::boolval`, `php::strval` for strings and mixed values; TODO for `(array)` | Automatic but `(array)` |
| `fn ($x) => …`, `function ($x) use ($y) { return …; }` | `\|x\| …`, `\|x, key\| …` | Automatic for one-expression bodies. Captures are by value, as in `fn`; `use (&$y)` is a TODO. Laravel passes `($value, $key)`, and a closure may take one or both. Longer bodies are a TODO |
| `count($x)`, `->count()`, `->isEmpty()`, `->isNotEmpty()` | `x.len()`, `x.is_empty()`, `!x.is_empty()` | Automatic |
| Collection pipelines, `collect(..)`, `Arr::*` | the same methods in snake_case | Automatic. Laravel's loose `where` becomes strict where the types allow, else `where_by(\|x\| php::loose_eq(..))`; a result whose kept keys are printed or `@json`-encoded gets `php::array_filter(..)` |
| An escaped echo whose `??`, `?:` or ternary selects a known collection | `php::json_encode(..)` on the collection branch | Automatic. Null branches echo empty output and other branches keep their own PHP echo formatting. |
| `empty($x)`, `isset($x)` | `blank(x)`, `isset(x)` | Automatic |
| `$loop->first`, `$loop->iteration` | `loop.first`, `loop.iteration` | Automatic |
| `@foreach ($a as $k => [$x, $y])`, `@for ($i = 0; $i < $n; $i++)` | `@foreach ((k, [x, y]) in a)`, `@for (i in 0..n)` | Automatic for canonical `for` loops |
| `@props(['a', 'b' => false])` | `@props(a, b = false)` | Automatic. Props stay untyped unless declared in `[types]`. Boolean and float defaults cause escaped echoes of those untyped props to use `php::echo`. Set `b = "bool"` in `[types]` to generate `@props(a, b: bool = false)`. |
| `number_format`, `round`, `Str::*`, `Str::of()->…`, `Number::*`, `Carbon::parse(..)->…`, `now()` | the formatting helpers and methods | Automatic |
| About 80 PHP functions (`sprintf`, `in_array`, `implode`, `ucfirst`, `str_replace`, `nl2br`, `array_*`) | methods or PHP-exact helpers | Automatic, from a built-in table |
| `route('n', $p)` | `route('n', p)` | Automatic; names kept |
| `$attributes->…`, `$slot->…`, `$footer->attributes` | `attributes.…`, `slot.…`, `footer.attributes` | Automatic |
| `@php` … `@endphp` without I/O | `@code` … `@endcode` | Automatic, statement by statement; a variable used after the block it was set in is hoisted, and a hoisted binding that was never assigned is an error when read, as PHP's undefined variable is, not `None` |
| `@php $x = expr; @endphp` | `@let(x = expr)` | Automatic |
| `@use`, `@inject`, `\App\...::method(..)`, `app(..)` | `@use(..)`, `@inject(..)`, a helper path | Automatic when the class is mapped in `oxblade-migrate.toml`; TODO otherwise |
| Method calls on models (`$city->scoreFor(..)`) | `city.score_for(..)` | Automatic in the template; the CLI lists each distinct method with its PHP source, to be written once as an `#[oxblade::methods]` function |
| `request()->…`, `auth()->…`, `Feature::active(..)` | shared values named in the config | Automatic when mapped |
| Queries, HTTP, cache and files inside `@php` or expressions | TODO | Manual: a view-model field |
| `<?php … ?>`, PHP classes or functions with no mapping | TODO | Manual |

Every `php::` call the CLI emits is checked against the runtime's function table; a function the runtime doesn't provide becomes a `php-function` TODO, counted as pending in the report.

`oxblade-migrate.toml` holds the app's mappings:

```toml
[helpers]
"\\App\\Shared\\Support\\IconMap::tint" = "icon_tint"
"\\App\\Shared\\Support\\Flags::url" = "flag_url"
"\\App\\Infrastructure\\Rendering\\Assets\\Assets::url" = "asset"

[shared]
"\\Laravel\\Pennant\\Feature::active('compact_nav')" = "compact_nav"
"request()->routeIs" = "route_is"
```

The optional `[extensions.rename.tag_namespaces]` and `[extensions.rename.directives]` tables
map extension spellings. Renamed directives only translate arguments if the rename opts in.
The CLI's opt-in `livewire` preset supplies entries for Oxwire. It does not change the default
Blade conversion or register any runtime extensions. See [the CLI reference](../docs/cli.md#rename-extension-calls).

### TODO markers

A construct the CLI can't convert stays in place, inert, inside a marker, so the file still parses and
`check` lists every one as an error until a person or an agent resolves it:

```blade
{{-- RUST-BLADE-TODO(io): a database query; move it to the view model
@php
    $recent = \App\Models\Review::where('city_id', $city->id)->latest()->take(3)->get();
@endphp
--}}
<p>{{ todo('TaxBracket::label($item)') }}</p>
```

`todo('…')` is a built-in that fails at render and at check time and keeps the original PHP for the person
fixing it. Kinds: `io` (a query, HTTP, cache or files), `php-raw`, `static-call` (an unmapped class),
`php-function` (no equivalent), `closure` (a body that isn't one expression), `cast`, `request`, `auth`,
`composer`, `loose-compare`, `unknown-helper`.

For each view the CLI also writes a **view-model skeleton**: a Rust struct with the fields the template
reads, types where it can infer them (`String`, `bool`, `Vec<…>` from loops, `Option<…>` from `??`) and a
`// TODO` for each field that replaces a TODO site. That turns the report into a work list a person or an
agent can fill in.

### The report

JSON for agents, Markdown for people: per file the converted and pending constructs; per kind the counts; per
TODO the file, line, kind and original text.

**Expected manual work on 490 production views.** The production views make about 2,370 method calls (209 distinct
names; the most common are collection, date, paginator and attribute methods the engine provides), 570 static
calls (102 distinct classes and methods, half of them `Str`, `Number`, `Carbon` and `Arr`) and hold 421 `@php`
blocks, of which 8 of the 293 multi-line ones look like I/O. With the full language, call sites convert where
they are. The manual work becomes **one Rust function per distinct model method or app class**, an estimated
150 to 250, written once with its PHP source beside it in the report, plus the I/O blocks, 7 composers and the
mappings in `oxblade-migrate.toml`. The migration-only plan expected 1,500 to 2,500 hand-edited sites. That work
still belongs to the rewrite's phases (P1 to P3 and later); the CLI's job is to convert the rest and make each
remaining item precise.

### Diff mode

`--diff old..new` translates the PHP views at both commits, and three-way merges the change into the
already-migrated Rust Blade file: lines the PHP change didn't touch keep their hand edits. This is how the
rewrite branch follows `main` each week: the weekly merge's changed `.blade.php` files become a patch for
`next/resources/views`, with conflicts marked where a hand-migrated line changed in PHP too. A conflict keeps
the hand edits and makes the command exit non-zero. Tests cover renamed and deleted views, a changed mapping
config, conflicts, and running twice (the second run changes nothing). M6 ends with a rehearsal: a real PHP
change from `main` replayed onto a hand-migrated template.

**Two stages.** P1 needs the CLI before it is finished. M6a (structure, the expression rules, TODO markers
and the report) ships before P1 and migrates the shell; M6b (the view-model skeletons and diff mode)
finishes during P1, before P2.

## Testing

### Conformance against real Laravel

The central test. `conformance/php/` is a minimal Laravel 13 app (Composer-pinned) with a `render.php`
script; `conformance/cases/` holds pairs of `case.blade.php` and `case.blade.html` plus `case.json`.

1. PHP renders each `.blade.php` with its data and records `case.expected.html`.
2. Rust Blade renders each `.blade.html` with the same data.

The harness follows `laravel-rust-format`'s: the same tagged value format (exact float bits, ordered `[key, value]` pairs with integer or string keys, RFC 9557 dates, exceptions by class), the same generator settings (`precision=14`, `serialize_precision=-1`, UTC, a frozen clock), and output directories named by runtime (`php8.4-icu72`), so fixtures are interchangeable. Unlike it, the Blade generator records PHP warnings instead of silencing them, since Laravel turns them into exceptions.

JSON alone can't describe PHP's inputs: the by-example cases already pass a `Collection` of objects and a
`ViewErrorBag`. So a case's data is a **pair of typed fixtures**: `case.data.php` returns PHP values (objects,
collections, error bags, enums, Carbon dates) and `case.rs` builds the matching Rust view model; a test
checks that both serialize to the same JSON before either renders. Every Rust Blade snippet in the
documentation, this plan's included, runs through `check` and through rendering in CI.
3. The bytes must be equal. The only allowed differences are listed per case with a reason (for example a
   CSRF token), and a listed difference that disappears also fails.

The cases cover every row of the [parity matrix](#blade-parity), every rule W1 to W12, escaping in text,
attributes, props and slots, `@json` and `@js` with hostile strings (and empty lists and maps, scalars, both
quote styles, `</script>`), arithmetic and float printing (exact and inexact division, overflow, `0.1 + 0.2`,
`1.0E+25`), every collection, `Str`, `Number` and date method against PHP's result, number and date formatting
edge cases, attribute merging along every entry path, stacks across render depths, translations and plural
rules, pagination views, mail components, and Laravel's own tests: its Blade compiler tests turned into
rendering cases, and its `Collection`, `Str` and `Number` tests turned into expression cases. The clock, locale, time zone, asset
manifest and request data are pinned. The documentation's examples are generated from the case files, so a
document can't show bytes the suite doesn't check (the first draft of this plan did: a tool decoded the
`\u` escapes in its `@json` example). It runs natively (PHP 8.5 on rz, and
`setup-php` in CI), without Docker. The expected files are committed and pinned to one Laravel version, so
the Rust side's CI doesn't need PHP; a changed case is re-recorded with that pinned version, and a weekly job
renders against the newest Laravel 13 and reports drift for review instead of overwriting.

### Production views

- Every migrated view renders in a test with the contract world's data, compared with the PHP app's output for
  the same world (`tests/golden` and the P0 parity crawl). With byte-identical whitespace, the normalised
  full-HTML diff the rewrite plan describes becomes an exact diff.
- `blade:check` runs in the rewrite branch's CI.

### Corpora

The lexer and the migration CLI run over `blade-syntax`'s corpus (879 templates from 8 MIT-licensed projects,
fetched at pinned commits, not committed) and over 490 production views: no panic, a lossless round trip in
lossless mode, and stable migration output (snapshot tests).

### Fuzzing and properties

`cargo-fuzz` targets, run nightly: lexer and parser, expressions, render with arbitrary data (no panic,
limits hold), escaping (differential against a reference implementation), `@json`/`@js` (output parses
with the same structure and a tolerance for numeric comparisons), and migrate. Property tests: escaping is idempotent only where PHP's is, `format` matches
`format!` on generated specs.

### Security

- XSS matrix: payloads in text, quoted attributes, `<script>` blocks through `@json`/`@js`, Alpine attributes
  and slot content, each asserted escaped, plus a browser test that executes nothing.
- `{!! !!}` refuses plain strings; the trusted-markup token can't be forged from JSON input.
- Template names can't leave the view roots through `..` or absolute paths (the finder's checks, plus
  tests). Symlinks inside a root are trusted, as the finder trusts them.
- Limits: deep nesting, huge loops and huge output fail cleanly.
- Templates can't read the environment, files or configuration outside the `config()` allow-list.
- **Restricted policy v1 (`RestrictedEnvironment`)** for untrusted inline template source: built via
  `EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build()` with no loader, no custom registrations,
  and borrowed JSON-only input. Exhaustive AST admission accepts only literal text, comments, double-encoded
  `{{ }}`/`{{{ }}}` echoes, `@if`/`@unless`/`@elseif`/`@else`, `@foreach`/`@forelse` with a single borrowed
  item binding, the six inline directives (`@checked`, `@selected`, `@disabled`, `@readonly`, `@required`,
  `@bool`), and a fixed expression subset (literals, single-segment paths, field/index access, `!`, `??`,
  `&&`, `||`, `==`, `!=`). `@class`, `@style`, raw echoes, code blocks, calls, methods, collections, ranges,
  includes, layouts, components, regions and executable side tables are rejected with `ErrorKind::Check`.
  Four separate monotonic phase budgets bound preparation (P), compilation and admission (C), evaluation (E),
  and diagnostics (D). Escaping protects data interpolation; literal template markup is not sanitized.
  See [the restricted policy design](decisions/restricted-policy.md).
- An outside review of the escaping and the trusted-markup design before 1.0.

## Performance

Measured with Criterion on rz against MiniJinja (the version the framework uses), on the same data:

| Scenario | Target |
| --- | --- |
| `rustblade`'s scenarios (plain, interpolation, conditionals, 1,000-row loop, 1,000 includes, layout, 1,000 components), warm and cold | within 1.3 times MiniJinja's median time each (the gate); parity the aim |
| 1,000 component calls with named slots | within 1.3 times MiniJinja's; macros with `caller()` are MiniJinja's slow path, so better is plausible but not promised |
| The whole path, from the Rust view model to the response body | measured and published beside the warm render, since serialization is part of the cost |
| Collection pipelines and closures (`filter`, `sort_by`, `group_by` over 1,000 rows) | within 1.3 times the same work in MiniJinja's filters; no per-element allocation for borrowed values |
| A production overview page with representative data | under 1 ms per render on rz |
| Compiling all 490 production views (what a cold start or a full reload costs) | under 200 ms |
| `check` over all 490 views | under 10 s |
| Memory for all compiled production views | under 20 MB |

These are targets, not measurements. Milestone 0 measures both designs, a plain AST evaluator and the lowered
instructions, on the same three production views and the same fixtures, warm render and end to end, before
the rest is built; the simpler one wins unless the other is clearly faster. For context, `rustblade`
measured 2 to 2.7 times MiniJinja's time on loops, includes and components, with serialization excluded and
the gap unprofiled by its authors.

**Build cost.** The engine adds a few crates (`serde_json`, `indexmap`, `inventory`, small derive macros) and
no per-template code, so templates add nothing to compile time; a clean debug build of the engine and adapter
should take under a minute on rz. Nothing heavy runs on the Pi: benchmarks and fuzzing run on rz or in CI.

## Versioning

- The engine crate has no framework dependency and follows its own semantic versions.
- The adapter depends on the framework's current minor: `laravel-rust = { version = "0.2", default-features
  = false }` (`>=0.2.0, <0.3`) since 0.2.0 shipped on 4 December 2026. Before 1.0, a framework minor may
  break its API (its `docs/upgrade.md` lists each change), so each framework minor gets an adapter minor; the
  previous one gets fixes for a month. The packages project's rule follows the framework's current minor.
- CI runs every day against the framework's `0.x` branch, against the newest release and against the oldest
  supported one. A break gets a patch release the same day; the adapter is small on purpose.
- The production app keeps its exact framework pin and upgrades in its own pull request.
- 0.1 ships when the production app's P1 shell renders byte-identically; 1.0 requires production use, conformance
  coverage for every row of the parity matrix, and the security review.

## Name

**`oxblade`**, the owner's choice on 4 December 2026. It is a deliberate exception to the packages project's
`laravel-rust-<thing>` naming rule (3 December 2026), which suits 1:1 ports of PHP packages. Rust Blade is
not one: it adjusts Blade where Rust needs it, and the engine works without the framework, so a name of its
own fits. It is also distinct from `rustblade`. Search is covered by the crates.io description, keywords (`blade`, `laravel`,
`templates`) and GitHub topics, and by the adapter's descriptive suffix. The crates, all free on crates.io on
3 December 2026:

| Crate | What |
| --- | --- |
| `oxblade` | The engine: lexer, parser, compiler, VM, collections, `check`. No framework dependency |
| `oxblade-laravel` | The adapter for Laravel for Rust; re-exports the core. What an app adds |
| `oxblade-macros` | The derives and attribute macros, re-exported by `oxblade` |
| `oxblade-cli` | The `oxblade` binary: `migrate`, `lang`, `report` |
| `oxblade-mail` | Laravel's Markdown mail components (M9) |

Code in this plan writes `oxblade::` for the engine and its macros (such as `#[oxblade::component]`) and
`oxblade_laravel::` for the adapter. "Rust Blade" stays the descriptive phrase in the README ("Blade templates
for Rust").

Two things to know, as before: `ox` may suggest the Oxc JavaScript toolchain, and `oxblade-laravel` uses
Laravel's mark as a descriptive suffix. [Laravel's trademark policy](https://laravel.com/legal/trademark)
requires permission for names that start with "Laravel" and doesn't address a descriptive suffix; permission
has not been asked, and that status is recorded on the name gate. The trademark read happens before M3
rather than before publishing, since the adapter's name ends up in every app's `Cargo.toml`. The README says the project is a community
package, not affiliated with Laravel. Other names checked: `rustblade`, `blade`, `blade-engine` and `blade-syntax` are
taken; `rust-blade` is one hyphen away from `rustblade`; `bladework` is free but an unrelated GitHub project
uses it; `laravel-rust-blade` is free and would follow the naming rule. crates.io discourages reserving names
without code, so none is reserved early; creating the repository still waits for the owner's approval (Linear:
"Blade: the owner confirms crate name and scope").

## Licence, credits and the README

**Licence:** MIT. Copyright (c) 2026 Bowerbird SI.

**What we build on.**

| Source | Licence | What we take |
| --- | --- | --- |
| Laravel's Blade ([`illuminate/view`](https://github.com/illuminate/view), part of [`laravel/framework`](https://github.com/laravel/framework)) | MIT | The syntax, directive set and semantics; test cases adapted from its compiler tests; the whitespace and escaping behaviour, measured against it |
| Laravel's `Collection`, `Arr`, `Str`, `Number`, `Translator`/`MessageSelector`, pagination views and mail Markdown components and themes (`illuminate/collections`, `illuminate/support`, `illuminate/translation`, `illuminate/pagination`, `illuminate/mail`) | MIT | Their behaviour, ported; the pagination views, mail templates and theme CSS adapted as files, with Laravel's notice |
| [`rustblade`](https://github.com/Arsalan-Khan17/RustBlade) | MIT OR Apache-2.0 | Ideas: trusted-only `{!! !!}`, strict missing keys with `??`/`?.`, `format` as Rust's `format!`, the migrate-with-TODO approach, the benchmark scenarios, the security test list. Code only if a later decision copies it (for example its `format` test cases) |
| [`blade-syntax`](https://github.com/roderio/blade-rs) | MIT OR Apache-2.0 | Lexing rules for Blade's edge cases, and its corpus list of 879 templates |

The brief described `rustblade` as Apache-2.0; its `Cargo.toml` says `MIT OR Apache-2.0` (both licence
files are present, and neither project has a `NOTICE` file). Where we copy code from it we follow the
stricter Apache-2.0 terms anyway: keep its copyright and licence notice and mark the files we changed. Ideas
need no licence, but they are credited.

- **Laravel's tests.** Test cases adapted from Laravel's Blade tests ship with Laravel's MIT copyright and
  permission notice (Taylor Otwell), in the repository and in each published crate that contains them.
- **Laravel's files.** The pagination views (in `oxblade-laravel`) and the mail components and theme CSS (in
  `oxblade-mail`) are copied files, adapted, so those two crates carry Laravel's MIT notice themselves.
- **Per crate.** Every published crate ships with the MIT `LICENSE` and any required third-party notices.
- **Corpora** (`blade-syntax`'s list of 879 templates) are fetched at pinned commits and never redistributed.
- **Dependencies:** `mago-syntax` 1.62 and `inventory` are `MIT OR Apache-2.0`; `oxblade-mail` adds a
  CommonMark parser and a CSS inliner, chosen in M9 by licence (MIT, Apache-2.0 or BSD only) and by how
  close their output comes to Laravel's.
- **The formatting package** (`laravel-rust-format`) carries its own notices: Doctrine's inflector rules,
  `voku/portable-ascii` and Carbon, all MIT; `sprintf` adds PHP's behaviour (PHP licence: behaviour only, no
  code copied).

The [README](../README.md) records the verified parity scope and credits. The
[upstream notice index](../CREDITS.md) points to the notices included in the release archives.

## Repository layout

One repository, `bowerbird-si/oxblade` (the GitHub org for our Laravel for Rust packages; creating it needs
the owner's approval). The migration CLI lives in it because it shares the lexer.

```text
oxblade/
  Cargo.toml                workspace
  crates/oxblade/           lexer, parser, compiler, VM, values, escaping, whitespace, checker, collections, lang
  crates/oxblade-macros/    #[derive(View)], #[derive(Shared)], #[oxblade::methods], #[oxblade::component]
  crates/oxblade-laravel/   Engine, service provider, framework helpers, route aliases, abilities, pagination views, blade:check, blade:cache
  crates/oxblade-mail/      Laravel's Markdown mail components and themes (M9)
  crates/oxblade-cli/       the `oxblade` binary: migrate, report
  conformance/php/          minimal Laravel 13 app and render.php (Composer-pinned)
  conformance/cases/        *.blade.php, *.blade.html, *.json, *.expected.html
  conformance/corpora.toml  external corpora at pinned commits
  benches/                  Criterion, against MiniJinja
  fuzz/                     cargo-fuzz targets
  examples/demo/            a small Laravel for Rust app with components, slots, stacks and check
  docs/                     SYNTAX.md, COMPONENTS.md, COLLECTIONS.md, EXTENDING.md, CHECK.md, MIGRATION.md, COMPATIBILITY.md (the parity matrix)
  CREDITS.md                LICENSE  README.md  CHANGELOG.md
```

CI runs on GitHub-hosted Actions runners (`ubuntu-latest`), since the repository is public (the owner, 4 December
2026). Actions are pinned by SHA, with no
repository secrets. It covers build, test, clippy and rustfmt on every pull request; the
conformance suite against committed expectations; the daily framework job; nightly fuzzing; a weekly drift
report against the newest Laravel 13; and an **external consumer test**: a separate crate that depends on the
published API with the supported `laravel-rust` releases and on `0.x`, both engines registered, so a use of a framework
internal (as the first draft's `url::route_to` would have been) fails CI.

## Milestones and effort

"Focused weeks" are one stream of agent work with review, as in the rewrite plan. Milestone numbers M0 to M6
are those of the first plan (and of the Linear issues); full parity added M7 to M9.

| # | Milestone | Content | Focused weeks |
| --- | --- | --- | ---: |
| M0 | Spike and naming | Both designs measured on three production views against MiniJinja; conformance harness with typed fixture pairs and the first 60 cases (W1 to W12, escaping, `@json`/`@js`, stacks across depths, arithmetic and float printing); the generated parity inventory; proofs with public API only of the trust transport, `@inject` of built services, the core's `Shape` impls for framework types in an external consumer, and one partial called with two receiver types; app-method receivers measured both ways (deserialized and cached, against generated borrowed accessors over the JSON); a migration sample (a shell, a collection-heavy page, a partial with several callers, several historical PHP changes replayed by hand, and a CLI dry run counting TODOs by kind) recording manual minutes, byte mismatches and replay conflicts; name confirmed | 1.5 to 2 |
| M1 | Core language | Lexer (compiler phases, case-insensitive names), parser with recovery, the expression language with Rust's semantics (`bool` conditions, Rust arithmetic, `+` rules, `as`, `?`, closures with block bodies, `match`, ranges, constants and enum cases), lists and maps, `php::` calls, brace-aware echoes, escaping, control flow, `@while`, `@let`, `@code` (assignment, indexed assignment, `push`, destructuring), `@unset`, attribute directives, whitespace W1 to W12, errors with lines | 2.5 to 3.5 |
| M2 | Components and layouts | Tags, typed props, the whole attribute bag, named and bound slots, slot attributes, `@aware`, dynamic, index, class (exposed methods, `should_render`) and inline components, legacy `@component`/`@slot`, every include form, stacks by depth, `@once`, full inheritance, fragments, `@json`/`@js` | 2.5 to 3 |
| M3 | Laravel adapter | Engine, finder, data layers, framework helpers, alias table and `route()`, auth, abilities snapshot, features, `@env`/`@session`/`@context`, `@inject` and `#[inject]`, trusted-HTML provenance, hot reload, package views, the typed fast path, `blade:cache` | 1 to 1.5 |
| M4 | `check` | The `Shape` trait and derive (serde's attributes), the other derives, narrowing and its invalidation by mutation, `Int \| Float`, `Array<K, V>` and generic collection types through closures, methods, `@code` rules, specialization per caller type, components, includes, routes, abilities, composers, stable unchecked-path identifiers, diagnostics, the test and the console command | 3.5 to 5 |
| M5 | Speed and hardening | Benchmarks to target (collections included), fuzzing of the larger language, security tests, `COMPATIBILITY.md` | 1 to 1.5 |
| M7 | Library | Laravel's `Collection` and `Arr` methods by name (about 140) with Rust's semantics, Laravel's `filled`/`blank`, date values over the formatting package, the PHP-function table (about 80), `@json` flags, each tested against PHP's output where it formats | 2 to 3.5 |
| M8a | Laravel features needed by the production app | Composers, the paginator rebuilt with Laravel's Tailwind view and the app's custom view, translations (`Translator`, JSON loader, plural rules, `@lang`/`@choice`), component registration API, `@vite` | 1 to 1.5 |
| M8b | Laravel features for the community | Template and function directives, conditions, `stringable`, `prepare_source` and precompilers, creators, Bootstrap and simple pagination views, `@dd`/`@dump` | 1.5 to 2 |
| | **Engine** | | **16.5 to 23.5** |
| M6a | Migration CLI, first stage | Lossless mode, `mago-syntax` translation into the Rust-first language (with `match`, array building, destructuring, constants), the type-driven choice between Rust's form and a `php::` call, rules, the PHP-function table, config, TODO markers, report; migrates the P1 shell | 3 to 4 |
| M6b | Migration CLI, second stage | The method and class work list, view-model skeletons, diff mode and its rehearsal on a real `main` change, the run on all 490 views and the 879-template corpus | 1.5 to 2.5 |
| U | Upstream pull request | [#828](https://github.com/laravel/rust-framework/pull/828), open; review rounds and a follow-up if the maintainers ask for another shape | 0.5 to 1 |
| F | Formatting package, the rest | The `php` compatibility helpers oxblade needs (`echo` for every scalar, `boolval`, `intval`, `floatval`, `strval`, `loose_eq`, `sprintf`, a `PhpValue` type, `array_filter`, `array_values`, `json_encode`), agreed with that package's session on 4 December (GIN-3075). `laravel-rust-format` exists with `number_format`, `round`, PHP's float echo, the common `Str` methods (inflector, slugs, limits, case), `Number` and Carbon's `format` and `diffForHumans`. Full parity adds `sprintf`, the rest of `Str` (about 120 methods in all), and an enumerated Carbon and `Number` scope (arithmetic, comparisons, `isoFormat`, `translatedFormat`, the `Number` methods that depend on ICU data, pinned to PHP's libicu); the scope list is written in M0 | 3 to 4.5 |
| M9 | Mail Markdown components | `oxblade-mail`: Laravel's mail components and themes, CommonMark, CSS inlining, the plain-text version, tested against Laravel's output | 1.5 to 2 |
| | **View stack** | | **26 to 37.5** |

The migration-only plan said 14 to 21 (and its first draft 9 to 14), with 2 to 4 for formatting. Full parity
adds the expression language (about 1.5 to 2 weeks in M1 and 1.5 to 2.5 in M4), the library (M7), the
Laravel features (M8a, M8b) and mail (M9). The second review round raised M1, M4, M7 and F; Fable would plan
30 to 45 weeks in all. These remain hypotheses until M0. Part of that may come back in the migration: an estimated 4 to 8 focused weeks less hand work in P1 to P3,
because call sites convert where they are ([manual work](#the-report)). That is a hypothesis, not a
commitment: counts of method names can't price receiver-specific ports or merge conflicts, so M0 measures it. M0
re-estimates everything once one shell, one component-heavy page, one htmx partial and one replayed PHP change
have run.

**Against the rewrite's roadmap.** M0 to M3 and M6a run **before P1**, beside P0 (they live in their own
repository and touch nothing on `main`): 10.5 to 14 focused weeks, about 6 to 8 weeks of calendar time with
two streams in parallel. P1 starts when M3 renders the production app's shell byte-identically, and migrates the shell
with M6a.

**The critical path, honestly.** P2 doesn't start before `check` (M4), the library (M7), the Laravel features
needed by the app (M8a), the CLI's second stage (M6b) and the part of F its views use, since P2's sections are
where the migration runs at scale. That is 10 to 15.5 focused weeks, about 5 to 8 calendar weeks with two
streams, while the rewrite plan gives P1 3 to 4 weeks. So P2 starts 1 to 4 weeks after P1's own work is
done, unless a third stream takes M7. Everything only the community needs (M5's public polish, M8b, M9 and
the rest of F) runs off that path, during P2. The migration saving is not in the committed schedule; M0's
sample decides whether it is real.

## Risks

| Risk | Mitigation |
| --- | --- |
| **Byte parity is harder than it looks**: whitespace, escaping in props and slots, float printing, rounding, `@js`. | Conformance cases from M0, before features; every rule measured against Laravel 13. Rare leftovers can fall back to the normalised diff for a listed case. |
| **Full parity is a large scope**: 87 directives, the attribute bag, inheritance, the collection library, translations, mail. It can delay P1. | The parity matrix is the scope, fixed and versioned; anything outside it is a new decision. The order follows the production migration: what P1 needs (M0 to M3, M6a) comes first, the rest during P1. Every row has an owner milestone and conformance cases, so "done" is measurable. |
| **The expression language becomes a programming language**: closures, `@code`, mutation, collections. Templates grow logic that should be tested. | The app's policy ([where logic should go](#where-logic-should-go)) and review keep page logic in view models; `check` types all of it; no I/O, no recursion beyond components, render limits on loops and output. |
| **Migrated templates fill up with `php::` calls**, and the code reads like PHP in Rust's clothes. | The CLI inserts one only where the types prove Rust's answer differs; `check` reports the count per template; a cleanup pass (by hand or by agent) replaces them with typed view-model fields once nobody compares bytes against PHP. |
| **Rust-first semantics make the migration less mechanical** (truthiness, `/`, loose `==`). | The CLI decides from the view model's types; where it can't, it falls back to the `php::` helper, which is always correct, never to a guess. |
| **Methods on app types cost a deserialization per receiver**, and need a lossless round trip (`skip`, `skip_serializing_if`, `Html` fields and custom serializers break one). | M0 measures two designs: deserialize and cache per node, against borrowed accessors the `Shape` derive generates over the JSON (no round trip, `Html` fields read as trusted nodes). The faster correct one wins; hot paths get computed fields. |
| **PHP settings change the bytes**: `precision`, `serialize_precision`, the ICU version behind `Number`, the time zone and locale. | The conformance app pins them; the weekly drift job reports a change. |
| **Laravel 14** moves the target. | The drift job covers Laravel 13.x; a new major gets its own conformance branch, and the engine documents which Blade it matches. |
| **Bus factor of one** on a public crate that promises all of Blade. | `COMPATIBILITY.md` and the conformance suite make the contract checkable by anyone; issue templates ask for a failing case; the README states the maintainers. |
| **Hoisting changes meaning**: a binding hoisted out of a PHP block widens its type and changes `isset()`. | `isset()` of an unassigned hoisted binding is false, as in PHP; reading it is an error; the CLI reports every hoist. |
| **Performance falls short.** | M0 measures the design on real views first. The production app's HTML is edge-cached, so MiniJinja-level speed is enough for the app; the target matters for the public crate. |
| **Type checking has gaps**: `serde_json::Value` fields, ad hoc `data!` maps. | `Any` warnings; a view model per page as the production app requires; the runtime stays strict. |
| **Framework churn**: releases almost daily. | A thin adapter, public API only, the daily CI job, same-day patches. |
| **The upstream pull request is slow or declined.** | The alias table, formatting package and shared data let the migration proceed independently. |
| **Laravel ships its own Blade for Rust.** | The migration CLI and conformance suite stay useful; the app's templates are Blade either way. Watch the framework's roadmap; keep the engine small. |
| **Agent-migrated templates go wrong quietly.** | `check`, the byte-level full-HTML diff, the parity crawl. |
| **The migration is bigger than the CLI**: 150 to 250 model methods and app classes to port, I/O blocks and composers to move. | The CLI lists each distinct one with its PHP source; the rewrite phases carry the work; M0 measures it on real pages before the estimates are trusted. |
| **Semantics drift silently in migration**: PHP's loose `==`, `?:`, truthiness, numeric strings, kept keys. | Rust's semantics with `check` errors on mixed types and non-`bool` conditions; the CLI picks Rust's form only when the types prove it equal to PHP's, else the `php::` helper; conformance cases for each helper. |
| **Trusted HTML leaks or is forged.** | Provenance per render, never a marker in the data; `Html` without `Deserialize`; forgery tests; the outside review. |
| **The framework's `Template` API moves** (pull request #554 already changes how data layers are held). | The external consumer test against `0.x` every day; the adapter is the only place that touches `Template`. |
| **Diff mode degrades** once `@php` blocks are gone and expressions moved: three-way merges near removed blocks conflict often. | Hunk-level conflict reports with the PHP change shown beside the Rust file; a conflict never loses hand edits; the M6 rehearsal measures the conflict rate before P2 relies on it. |
| **Sunk cost on a young framework**: 26 to 37.5 weeks on a 0.x framework that reached 0.2.0 on 4 December 2026 and still releases almost daily. | M0 and a go/no-go after M1; the engine core has no framework dependency, so a framework change costs the adapter, not the engine. |
| **MSRV.** The framework needs Rust 1.99. | The adapter follows the framework's MSRV; the core crate states its own, tested in CI. |
| **Byte-identical claims outrun the evidence.** | Documentation examples generated from conformance files; a byte difference is a bug or a listed exception with a reason. |
| **Name confusion with `rustblade`.** | A distinct name and a clear README credit. |
| **Maintenance of a public crate.** | Honest scope in the README, issue templates, the same CI as our other packages; the trust line only when true. |
| **Two engines in one app.** | One rule: app views `.blade.html`, framework and package mail views `.html`. |

## Compared with rustblade and MiniJinja

| | MiniJinja (framework default) | `rustblade` 0.2.1 | Rust Blade (this plan) |
| --- | --- | --- | --- |
| Syntax | Jinja | Blade with Rust-style expressions | Blade with Rust-style expressions |
| Blade coverage | n/a | A subset: its `COMPATIBILITY.md` leaves out `@for`, `@while`, `@php`, `@inject`, `@use`, `@auth`/`@can`, `@component`/`@slot`, `@stop`/`@append`/`@overwrite`, custom directives, and methods on app data | All of Blade, per the parity matrix |
| Expressions | Jinja's (arithmetic, filters, tests) | No arithmetic, `format` | Arithmetic with PHP semantics, closures, casts, collection methods, `@code` |
| Components | Macros with one `caller()` body | Blade components, slots, stacks, Rust-backed components | Blade components, slots, stacks, typed props, class and inline components |
| Named slots in the production corpus (890) and `@push` (48) | `{% set %}` captures; no push | Yes | Yes |
| Whitespace | Jinja's | Own rule (directive lines removed) | PHP Blade's, byte for byte |
| Escaping of `'` | `&#039;` (the framework's own formatter) | `&#39;` | `&#039;` (as PHP) |
| PHP-exact number formatting | n/a | Removed in 0.2.0 (0.1.0's matched PHP); its `format('{:.2}', x)` rounds as Rust (2.675 gives 2.67) | PHP's, through `laravel-rust-format` (2.68) |
| `route()` | Handler paths | None | Alias table now, handler paths after the upstream PR |
| Extending | Functions, filters, tests | Helpers; custom directives "not supported (initially)" | Template and function directives, conditions, helpers, methods, composers, precompilers |
| Type checking | None | None | `check` against view models in CI |
| Speed | Baseline | 2 to 2.7 times MiniJinja's time on loops, includes, components | Gate: within 1.3 times MiniJinja; aim: parity |
| Hot reload | Yes (debug) | Yes (path, mtime and length) | Yes (content hash, per dependency) |
| Data | Converted to its own values per render | Converted per render | Borrowed from the framework's JSON; no second conversion |
| Migration from PHP Blade | None | `migrate` with TODO markers | `migrate` into the full language, TODO markers, config mappings, diff mode |
| Maturity | Established (50 million downloads) | One author, published 3 December 2026, no real users yet (its own roadmap) | Planned |
| Licence | Apache-2.0 | MIT OR Apache-2.0 | MIT |

**Fork `rustblade`, or build fresh?** Build fresh, and credit it. Its whitespace rule (D-8) is built into
its parser, its value model converts all data on every render, its interpreter walks the AST (whether that
explains its timings is unproven: its author excluded serialization, included a map clone and left the gap
unprofiled), and its strictness choices differ from parity (booleans print `true`, stacks assemble late).
Its design decisions also run against full parity: no arithmetic or concatenation (its D-2), no methods on
application data (D-6), no `@for`, `@while` or `@php`. Changing all of that is a rewrite of its core; what remains (the directive table, the migrate idea, the test
list) we take as credited ideas. It is also, by the package rule, a random community project: one author,
created the day before this plan.

Fork instead only with the owner's approval and evidence: the M0 spike shows `rustblade`'s parser can take the
PHP whitespace model in under three days, borrowed values fit without changing its public value type, and the
conformance suite shows a lower maintenance cost than our own engine. Then contribute upstream rather than
fork.

## Reviews

Two rounds of independent, read-only review. Each reviewer got the plan, the brief's goals and constraints,
and the sources to check (the framework, `rustblade`, `blade-syntax`, the production views, Laravel's PHP Blade in
`vendor/`), and was asked to challenge it; none was given this plan's own conclusions. Their points were
checked against the sources before acting.

### First round, 3 December 2026

On the migration-only draft: **GPT-6.2 Astra** (xhigh reasoning; the review the owner asked for), **Claude Fable
5.2** and **Gemini 4 Neon**.

#### Taken on board

| Point | Raised by | Change in this plan |
| --- | --- | --- |
| The secret token for trusted HTML leaks through `@json`, API responses, logs and caches, after which user data can forge it | all three | Replaced by per-render provenance ([trusted markup](#trusted-markup-in-view-models)); `Html` has no `Deserialize` |
| The `@json`/`@js` example was corrupted (a tool decoded the `\u` escapes); it was invalid HTML and JavaScript | all three | Restored from the PHP render; every expected-HTML block re-checked by script against the renders; examples will be generated from conformance files |
| `url::route_to` and `HandlerId` aren't re-exported by `laravel`; the alias table can't use them | all three | The alias table calls the public, typed `laravel::url::route`; an external consumer test guards against internals |
| The route listing already exists (`Application::routes()`, `handled_by`) | all three | Dropped from the upstream proposal |
| The upstream pull request was too wide | all three | Narrowed to route lookup by name (issue #784 first); other gaps become separate issues only when hit |
| `session::token_field` is `pub(crate)`; `csrf_field()` reads ambient request state | all three | `@csrf` built from `Template::session()` only |
| The framework's `Attributes` can't match Blade (`disabled` against `disabled="disabled"`, whole-string class merging, escape on entry) | all three | An own port of `ComponentAttributeBag`, with its rules written down |
| Whitespace rules were incomplete: per-directive newline handling, `ltrim` of every rendered view, PHP's trim byte set, case-insensitive names, swallowed parentheses, slot-tag spaces, `@switch`, `@verbatim`, `@@` | all three | W2 rewritten, W9 to W12 added, conformance cases for each |
| Stacks are grouped by render depth (`ACB`, not `ABC`) | Astra, Gemini | Stated and given a case |
| `schemars` doesn't compile with the framework's `jiff` 1, and knows nothing of `ulid`, paginators or models; the orphan rule blocks fixes | Astra, Gemini (Fable flagged it unverified) | Own `oxblade::Shape` trait and derive |
| `check` must state what it can't prove; absent, nullable and required differ; `HashMap` breaks parity; untyped views slip past `inventory`; partials included from many places produce noise | all three | "What it can't prove", an unchecked-path budget, `Shape` not implemented for `HashMap`, a walk of the views on disk, memoized partial checks |
| Migration semantics drift: `empty('0')`, empty slots truthy, `1 === 1.0`, `?:`, loose `==` with `old()` | Astra, Fable, Gemini | PHP truthiness kept; strict `==` with a type error; the CLI flags loose `==` and `?:` |
| Manual migration work is 1,500 to 2,500 sites, not a few hundred; pagination, `request()`, `now()`, `auth()`, composers and `nl2br` were missing | Fable, Gemini | Counts in the CLI section, a table of these constructs, new TODO kinds, view-model skeletons |
| `format` with precision brings Rust's rounding into templates | Gemini (Astra: bound it) | `format` is interpolation only; numbers go through `number_format` and `round` |
| Echoes must be brace- and string-aware; `if` without `else`; drop `Some(…)`; one index form | Fable | Done |
| Class components need attributes and slots, and a fast path for `<x-ico>` | all three | View-backed components get attributes and slots; direct-render components added |
| The layout's values depend on its props and slots, not only on request data | Astra, Gemini | Request facts shared, final values computed in the layout's class component |
| Conditional and camelCase named slots (`pageHeader`, `leftSidebar`) | Gemini | Run-time slot capture; camelCase to snake_case |
| Model route parameters must not fall back to `id` (a topic's key is its slug); `route(.., false)` for relative URLs | Astra, Gemini | Declared keys, no fallback; third argument supported |
| Hot reload misses same-length edits and new overrides; compile-time links between programs go stale | Astra, Gemini | Content hashes, finder lookups per render in debug, a program table with generations |
| Borrowing avoids only the second conversion; measure end to end; compare an AST evaluator too | all three | Said plainly; M0 measures both designs warm and end to end |
| "At or below MiniJinja" is a hope | Fable, Astra | The gate is 1.3 times; parity is the aim |
| Effort was low: `check` 2 to 3 weeks, CLI 3 to 5, formatting 2 to 4 | all three | View stack 14 to 21 focused weeks (was 9 to 14); CLI in two stages so P1 gets its first stage |
| Laravel's MIT notice must ship with adapted tests; credits must travel in each crate; a non-affiliation line; the trademark policy | all three | In the licence section and the README draft |
| `bladers` reads as `blade-rs`; `laravel-blade` needs permission; `ox` suggests Oxc | Gemini, Fable | Fallback was `bladework`; the owner chose `oxblade` on 4 December ([name](#name)) |
| The framework's MiniJinja already escapes `'` as `&#039;`; `view::js` uses backticks | Gemini | Corrected |
| Blade double-escapes an echo in a literal component attribute (35 sites in production views, counted again in the second round) | Gemini | Rust Blade escapes once; those attributes become bound ones in PHP on `main` first |

#### Rejected, with reasons

| Point | Raised by | Why not |
| --- | --- | --- |
| Relax whitespace parity to normalised HTML, keeping byte parity only for content | Gemini | Byte-identical whitespace is the owner's requirement in the brief, and the reason to build this engine rather than use `rustblade`. The cost is real (W1 to W12) but bounded and tested in M0; a `clean` whitespace mode for other users can come later. |
| Allow `+ - * %` in templates (about 136 sites in production views) | Fable, Gemini (Fable: "the owner's call") | Kept out on 3 December. **Overturned on 4 December** by the owner's full-parity decision: arithmetic is in, with PHP's number semantics. |
| A second upstream pull request now for `feature::shared`, `token_field` and `validation_error` | Gemini | Each has a workaround (shared map, `Template::session()`, shared `errors`); opened as separate issues only if a package actually needs them, per the owner's one-change-per-PR rule. |
| Defer diff mode until P2 proves line-diffing | Gemini | Following `main` week by week is the reason for Blade syntax; diff mode is planned with a rehearsal and conflict reporting, and its conflict rate is measured before P2 depends on it. |
| Fork `rustblade` if it gains contributors | (first draft) | Astra was right that outside contributions alone don't settle it; the fork option now needs the owner's approval and a measured lower maintenance cost on the conformance suite. |
| `bladework` as the first choice | Gemini | Free on crates.io, but an unrelated GitHub project (`imhilla/bladework`) already calls itself a Blade template engine. The owner chose `oxblade` on 4 December. |

### Second round, 4 December 2026

On the full-parity plan (this version's second draft): **GPT-6.2 Astra** (xhigh), **Claude Fable 5.2** and
**Gemini 4 Neon**, with the same brief and sources plus the upstream pull request. Each point was checked
against the sources before acting.

#### Taken on board

| Point | Raised by | Change in this plan |
| --- | --- | --- |
| Nested trusted HTML had no channel from `oxblade::view` to the render, a `Serialize` impl can't know its path, and paths break under sorting and overrides | all three | The engine's own serializer records path and exact string; the record travels as a reserved markup entry; trust is checked against the final layers and then follows the node ([trusted markup](#trusted-markup-in-view-models)); M0 proves it with public API |
| `@inject` and `#[inject]` can't await `laravel::resolve` in a synchronous render | all three | Built services (`app.instance`) only; the rest through the view model |
| The adapter can't implement the core's `Shape` for framework types (orphan rule) | Astra | The impls live in the core behind a `laravel-rust` feature |
| JSON loses PHP's array keys, collection identity (an empty `Collection` is truthy) and mutation | Astra, Fable | A PHP-array value model with keys, `oxblade::Collection<T>` against `Vec<T>`, mutation on `let mut` bindings ([values](#values)) |
| `+` on numeric strings concatenates where PHP adds; `"01" == "1"` is true in PHP | Fable, Astra | CLI rules per operator and proof; `check` rejects `+` on `Any` and `Text`; loose `==` becomes `loose_eq` unless proven |
| Int/float comparison, `%` on floats, `@json`'s float precision, `2.0 / 2` were unspecified; `sprintf` and `number_format` round differently | Fable, Astra | Specified under [expressions](#expressions); one PHP oracle per operation; `precision` and `serialize_precision` pinned |
| The app uses `match` (67), array building (99 + 36), destructuring (17), enum cases and constants (about 114), multi-statement closures (114) | Fable, Gemini | All added to the language and the CLI |
| `(a, b) in xs` was ambiguous between key/value and destructuring | Fable | Parentheses are key and value, brackets destructure |
| Missing parity rows: `{{{ }}}`, `@{!! !!}`, multi-argument `@isset`, `@break(2)`, `$component` in slots, render closures, `Blade::extend`, `renderSections`, `Htmlable` echoes, `@class` on component tags, `$errors`, higher-order messages, `addNamespace` | Astra, Fable | Added; two hooks (`prepare_source`, `precompiler`) as Laravel has; statuses `Differs` and `Deferred` added; M0 generates the inventory from the pinned Laravel |
| Statuses contradicted the plan: `{!! !!}`, single escaping, no I/O, strict `@switch`, `@json` flags, `@auth`, `@fonts`, `fragments` | Astra, Fable | Reclassified; the "two things only" claim is gone |
| A missing fragment renders the whole view in PHP; `Js::from` prints empty lists and maps as `[]`/`{}` | Astra | Corrected |
| The framework's paginator has none of Laravel's methods | Fable, Gemini | The engine rebuilds them from the serialized paginator (M8a) |
| Method dispatch can't be fixed by the first caller of a cached partial | Astra | Programs specialized per input type; untyped callers dispatch at run time |
| `check`: unions, mutation invalidating narrowing, optional slots, a budget by count | Astra | Added; unchecked paths get stable identifiers |
| Examples contradicted the rules (`@unlessweekend`, `href.is_some()`, W6 at compile time, ranges in loops, `serde(default = "info")`, two date forms) | Astra, Fable | Fixed; every published snippet runs through `check` and rendering in CI; typed fixture pairs for PHP and Rust |
| `should_render()` runs before slots in Laravel | Astra | Stated and given a case |
| Estimates and the critical path: P1 can't absorb the in-P1 milestones; the migration saving is unproven | all three | M1, M4, M7, F raised (26 to 37.5 in all); M8 split into app and community needs; the critical path stated; the saving is a hypothesis M0 measures |
| Bare `users/index` fails the finder; `blade:clear` has nothing to clear; text-version mail needs `Template::format()`; `rustblade`'s slowness isn't proven to be AST walking; work limits for collections | Astra, Fable | Corrected |
| Pull request #828: a name pushed twice was documented wrongly; no build with MiniJinja off | Astra, Fable | Fixed in the pull request: wording, a test, an outside crate built without MiniJinja |
| Receivers need a lossless round trip and cost a deserialization each | Fable, Gemini | M0 measures deserialization against generated borrowed accessors |
| Risks: PHP ini settings, Laravel 14, bus factor, hoisting and `isset`, slot bindings leaking | Fable | Added to [risks](#risks) and the slot rules |
| PHP's `strtoupper` and `ucfirst` are ASCII-only; Rust's `len()` counts bytes, not characters; `.to_string()` of a bool or `None`; keywords as map keys | Gemini | Specified; the example uses `to_ascii_uppercase()` |
| A list literal passed to a tuple-typed prop; `date` as module, function and variable; `loop.parent`'s type; optional and variadic helper arguments; closures need bidirectional inference | Gemini | List literals fit tuples; one date form, `date(x)`; `loop.parent` typed by nesting; `Option` and slice parameters; bidirectional inference for closures |
| The program cache keyed by a finder pointer can be reused across tests; the core needs `preserve_order` itself; the lexer must survive `>` in quoted attributes and tags over several lines | Gemini | A `Weak` key; `preserve_order` in the core; the lexer's tag forms listed |
| Full parity is a product decision that the app barely uses. Keep it off the migration's critical path | Gemini | Said in the summary; community-only work runs off the critical path |
| Facts: the app has 35 double-escaped component attributes, not 84; `rustblade` 0.2.0 removed `number_format` (0.1.0 matched PHP), has Rust-backed components and checks path, mtime and length; `Collection` lives in `illuminate/collections`; the framework already has `view::exists`; more missing rows (`<x:name>`, `@extends` with data, `@use` for functions, keyless `@pushOnce`, bag `when`/`unless`/`[]`, `$except`, `View::nest`, `renderWhen`) | Gemini | Corrected and added |

#### Rejected, with reasons

| Point | Raised by | Why not |
| --- | --- | --- |
| Keep the typed model itself (`Arc<dyn Any>`) beside the JSON so methods run on the real struct | Fable | A `View` carries only data and markup through public API, renders later (mail) and can be cloned, so a side table keyed by view is unsafe. Generated borrowed accessors get the same speed without that; M0 measures them. |
| Drop the "Generated with Claude Code" line from the upstream pull request | Fable | Disclosing how a contribution was made is our standing rule for pull requests. |
| Drop M9 until `Template::format()` is public | Fable | Kept, but off the critical path and with an integration gate; the HTML part doesn't need it. |
| Plan 30 to 45 weeks (Fable), 32 to 48 (Gemini) | Fable, Gemini | Partly: raised to 26 to 37.5. The higher ranges assume the formatting package from scratch; most of it exists. M0 re-estimates. |
| `laravel::url::Params` beside the prelude's `routing::Params` fails to compile | Gemini | It doesn't: an explicit `use laravel::url::Params` shadows the prelude's glob import. Two glob imports would be ambiguous, though, so the pull request now says so and offers a rename. |
| Mark trusted HTML from the view model's static `Shape` at render time instead of recording it | Gemini | The view name doesn't fix the data's type: `.with()` overrides, shared data and ad hoc `data!` maps change it. The recorded path, checked against the exact string in the final data, holds for all of them. |
| Make `{post:slug}` public for other engines in the same pull request | Gemini | A separate, later issue: the alias table declares route keys, so the app doesn't need it, and the pull request stays one change. |

### After the reviews: Rust first, 4 December 2026

The owner, after the second round: "we still bend Rust towards PHP's strangeness sometimes"; the engine should be
Blade for Laravel for Rust, easy to port to, but Rust first. Several second-round fixes had pulled PHP's
semantics into the language (PHP truthiness, `7 / 2` as `3.5`, PHP's float echo, PHP array keys and collection
identity). This version moves all of them into explicit `php::` helpers from `laravel-rust-format`, the package
for PHP's behaviour, tested against PHP ([principles](#blade-first-laravel-first-rust-first)); the language
follows Rust, Blade's markup and Laravel's helpers stay exact. The byte-parity cases stay, now passing
through the helpers the CLI inserts. The effort stays at 26 to 37.5 weeks: the language gets simpler (M1,
M7), the CLI and the `php` helpers get bigger (M6a, F).

## Sources

- A production Laravel codebase supplied the view counts and the basis for the directory example.
- Laravel 13 renders the PHP examples. The [by-example](#rust-blade-by-example) cases use a frozen clock,
  a test layout, partials and components registered via `View::addLocation` and
  `Blade::anonymousComponentPath`, and the custom `@money` and `@weekend` examples.
- Laravel 13's `Illuminate/View/Compilers`: the 87 directive methods in `Concerns/`, the
  `BladeCompiler` and `ComponentTagCompiler` API.
- Laravel for Rust 0.2.0 (`6156f0e`, 4 December 2026): `docs/upgrade.md`, `docs/authorization.md`,
  `docs/context.md`, `docs/container.md`, `crates/http/src/routing/{url,table}.rs`; no view changes since
  `abdcdee`.
- Laravel for Rust 0.1.6, `laravel/rust-framework` branch `0.x` at `abdcdee` (3 December 2026):
  `docs/views.md`, `docs/templates.md`, `docs/feature-flags.md`, `crates/http/src/view/{engine,finder,config,jinja,routes}.rs`,
  `crates/http/src/view/jinja/{routes,dates}.rs`, `crates/http/src/routing/{url,table,handler}.rs`,
  `crates/feature/src/feature/middleware.rs`, `Cargo.toml`.
- `rustblade` 0.2.1 at `9f0f007`: `README.md`, `docs/` (SYNTAX, COMPATIBILITY, ARCHITECTURE, MIGRATION,
  ROADMAP), `crates/rustblade-laravel/README.md`, `benchmarks/README.md`,
  `crates/rustblade-cli/tests/snapshots/cli__migrated.snap`, `Cargo.toml`.
- `blade-syntax` 0.1.1 (`roderio/blade-rs` at `ad48e71`): `README.md`, `corpus/sources.toml`, `crates/`.
- Upstream: issue [#784](https://github.com/laravel/rust-framework/issues/784), pull requests
  [#828](https://github.com/laravel/rust-framework/pull/828) (ours), [#516](https://github.com/laravel/rust-framework/pull/516),
  [#554](https://github.com/laravel/rust-framework/pull/554).
- crates.io API, 3 December 2026: the names under [name](#name); `mago-syntax`, `schemars`, `inventory`,
  `askama`, `sailfish`, `minijinja`.
