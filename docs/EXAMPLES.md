# oxblade by example

PHP Blade next to oxblade, the Blade engine for Laravel for Rust planned in [SPEC.md](SPEC.md).
63 examples, from one line to a whole form, grouped by topic.

**How to read them.** Each example shows the PHP Blade first, then the oxblade version, then the HTML. The HTML
was rendered by Nomad Watch's own Laravel 13 from the PHP version on 4 December 2026 (58 of the
examples; the rest need a database, a paginator or a request and say so). oxblade must render the same bytes
from its version; the engine's conformance suite will check exactly these cases. Two settings held for the
renders: the clock was frozen at 2026-12-04 10:00 UTC, and the app ran with `APP_ENV=local`.

**The rules behind the differences** ([principles](SPEC.md#blade-first-laravel-first-rust-first)):

- Markup and directives are Blade's: components, slots, stacks, layouts, `@csrf`, escaping. Most lines don't change at all.
- Helpers are Laravel's: `number_format`, `Str`, `Number`, `__`, `route`, collection methods by name.
- Expressions are Rust's: no `$`, `.` for fields, `bool` conditions (`filled(x)` where PHP tested truthiness),
  integer division on integers, `as f64` to mix, strict `==`, `|x|` closures, `match`, `@code` for `@php`.
- PHP's oddities appear only as `php::…` calls (from `laravel-rust-format`), where a migrated template needs
  PHP's exact answer: `php::echo`, `php::boolval`, `php::intval`, `php::loose_eq`, `php::array_filter`, `php::sprintf`.

## Contents

- [Echoes and text](#echoes-and-text)
  - [Escaped and raw echoes](#escaped-and-raw-echoes)
  - [Missing values and defaults](#missing-values-and-defaults)
  - [Comments, literal braces and @verbatim](#comments-literal-braces-and-verbatim)
  - [Printing bools and floats: Rust's Display or PHP's echo](#printing-bools-and-floats-rusts-display-or-phps-echo)
- [Conditionals](#conditionals)
  - [if, elseif, else on strings](#if-elseif-else-on-strings)
  - [unless, isset, empty](#unless-isset-empty)
  - [switch](#switch)
  - [match](#match)
  - [Numbers in conditions](#numbers-in-conditions)
  - [Nested ternaries](#nested-ternaries)
- [Loops](#loops)
  - [The loop variable](#the-loop-variable)
  - [forelse](#forelse)
  - [Keys and values](#keys-and-values)
  - [Destructuring each element](#destructuring-each-element)
  - [for, while, break and continue](#for-while-break-and-continue)
  - [Nested loops and loop.parent](#nested-loops-and-loopparent)
  - [Ranges](#ranges)
- [Expressions](#expressions)
  - [Percentages and integer division](#percentages-and-integer-division)
  - [Building strings](#building-strings)
  - [Comparisons, strict and loose](#comparisons-strict-and-loose)
  - [Casts](#casts)
  - [Nested data and optional chains](#nested-data-and-optional-chains)
  - [Closures](#closures)
  - [PHP functions you meet in views](#php-functions-you-meet-in-views)
- [Collections](#collections)
  - [Filter, sort, pluck, join](#filter-sort-pluck-join)
  - [Group, key and map with keys](#group-key-and-map-with-keys)
  - [Aggregates](#aggregates)
  - [Chunks for a grid](#chunks-for-a-grid)
  - [Kept keys: where Rust and PHP differ](#kept-keys-where-rust-and-php-differ)
  - [first, firstWhere, contains, isEmpty](#first-firstwhere-contains-isempty)
  - [unique, take, skip, reverse](#unique-take-skip-reverse)
- [Str, numbers and dates](#str-numbers-and-dates)
  - [Str helpers](#str-helpers)
  - [Fluent strings](#fluent-strings)
  - [Numbers](#numbers)
  - [Dates](#dates)
- [From @php to @code](#from-php-to-code)
  - [One-line @php](#one-line-php)
  - [A block that builds a list](#a-block-that-builds-a-list)
  - [A block with match and a class list](#a-block-with-match-and-a-class-list)
- [Components](#components)
  - [Props and attribute merging](#props-and-attribute-merging)
  - [Named slots and slot attributes](#named-slots-and-slot-attributes)
  - [@aware: a child reads its parent's prop](#aware-a-child-reads-its-parents-prop)
  - [Index components](#index-components)
  - [Shorthand, Alpine and bare attributes](#shorthand-alpine-and-bare-attributes)
  - [Splitting the attribute bag](#splitting-the-attribute-bag)
  - [Dynamic and legacy components](#dynamic-and-legacy-components)
  - [A class component](#a-class-component)
- [Layouts, includes and stacks](#layouts-includes-and-stacks)
  - [Template inheritance](#template-inheritance)
  - [Includes in every form](#includes-in-every-form)
  - [Stacks, @once and @pushOnce](#stacks-once-and-pushonce)
  - [A page that extends a layout and includes a row](#a-page-that-extends-a-layout-and-includes-a-row)
- [Forms, auth and the request](#forms-auth-and-the-request)
  - [CSRF, method spoofing, old input and errors](#csrf-method-spoofing-old-input-and-errors)
  - [Auth and abilities](#auth-and-abilities)
  - [Environment and session flashes](#environment-and-session-flashes)
- [JSON, JavaScript, Alpine and htmx](#json-javascript-alpine-and-htmx)
  - [@json and @js](#json-and-js)
  - [An Alpine and htmx widget](#an-alpine-and-htmx-widget)
- [Translations and custom directives](#translations-and-custom-directives)
  - [Translations](#translations)
  - [Custom directives and conditions](#custom-directives-and-conditions)
- [Fragments, pagination and debugging](#fragments-pagination-and-debugging)
  - [Fragments for htmx](#fragments-for-htmx)
  - [Pagination](#pagination)
  - [Dumping while debugging](#dumping-while-debugging)
- [Longer, real-world examples](#longer-real-world-examples)
  - [A city card in a loop](#a-city-card-in-a-loop)
  - [A settings form with components, errors and old input](#a-settings-form-with-components-errors-and-old-input)
- [What doesn't port](#what-doesnt-port)
  - [Queries, objects and class strings in a view](#queries-objects-and-class-strings-in-a-view)

## Echoes and text

### Escaped and raw echoes

PHP Blade:

```blade
<h1>{{ $name }}</h1>
<p title="{{ $name }}">{!! $bio !!}</p>
```

oxblade:

```blade
<h1>{{ name }}</h1>
<p title="{{ name }}">{!! bio !!}</p>
```

Both render:

```html
<h1>O&#039;Reilly &amp; &lt;Sons&gt;</h1>
<p title="O&#039;Reilly &amp; &lt;Sons&gt;"><em>Trusted</em> markup</p>
```

`bio` is an `oxblade::Html` field in the view model; `{!! !!}` refuses a plain string.

### Missing values and defaults

PHP Blade:

```blade
<p>{{ $nickname ?? 'No nickname' }} · {{ $city?->name }} · {{ $meta['title'] ?? 'Untitled' }} · {{ $user->nickname ?? $user->name }}</p>
```

oxblade:

```blade
<p>{{ nickname ?? 'No nickname' }} · {{ city?.name }} · {{ meta['title'] ?? 'Untitled' }} · {{ user.nickname ?? user.name }}</p>
```

Both render:

```html
<p>No nickname ·  · Untitled · Ana</p>
```

`??` is `Option::unwrap_or` that also guards a missing key; `?.` short-circuits on `None`. `None` prints nothing.

### Comments, literal braces and @verbatim

PHP Blade:

```blade
{{-- This comment never reaches the page --}}
<p>@{{ vue_variable }} and @@media in CSS.</p>
@verbatim
<div class="client">{{ rendered_by_js }}</div>
@endverbatim
```

oxblade:

```blade
{{-- This comment never reaches the page --}}
<p>@{{ vue_variable }} and @@media in CSS.</p>
@verbatim
<div class="client">{{ rendered_by_js }}</div>
@endverbatim
```

Both render:

```html
<p>{{ vue_variable }} and @media in CSS.</p>

<div class="client">{{ rendered_by_js }}</div>

```

Identical. Blade's text rules are Blade's.

### Printing bools and floats: Rust's Display or PHP's echo

PHP Blade:

```blade
<p>{{ $flag }}|{{ $off }}|{{ $third }}|{{ $half }}|{{ $big }}</p>
```

oxblade:

```blade
<p>{{ php::echo(flag) }}|{{ php::echo(off) }}|{{ php::echo(third) }}|{{ half }}|{{ php::echo(big) }}</p>
```

Both render:

```html
<p>1||0.33333333333333|0.5|1.0E+20</p>
```

Rust's `Display` would print `true|false|0.3333333333333333|0.5|100000000000000000000`. Where PHP's bytes are wanted, the migration CLI writes `php::echo(..)`; `half` prints the same either way, so it stays plain. A new template would just write `{{ third }}` or format it with `number_format`.

## Conditionals

### if, elseif, else on strings

PHP Blade:

```blade
@if ($title)
<h2>{{ $title }}</h2>
@elseif ($fallback)
<h2>{{ $fallback }}</h2>
@else
<h2>Untitled</h2>
@endif
```

oxblade:

```blade
@if (filled(title))
<h2>{{ title }}</h2>
@elseif (filled(fallback))
<h2>{{ fallback }}</h2>
@else
<h2>Untitled</h2>
@endif
```

Both render:

```html
<h2>Lisbon</h2>
```

A condition is a `bool`. `filled()` is Laravel's own test (not `None`, not empty, not only whitespace) and says what PHP's truthiness meant here.

### unless, isset, empty

PHP Blade:

```blade
@unless ($hidden)<p>Visible</p>@endunless
@isset($subtitle)<p>{{ $subtitle }}</p>@endisset
@empty($tags)<p>No tags yet</p>@endempty
```

oxblade:

```blade
@unless (hidden)<p>Visible</p>@endunless
@isset(subtitle)<p>{{ subtitle }}</p>@endisset
@empty(tags)<p>No tags yet</p>@endempty
```

Both render:

```html
<p>Visible</p><p>No tags yet</p>
```

`@empty(x)` is `blank(x)` in Rust Blade: `None`, `''` and empty lists are blank, `0` and `'0'` are not.

### switch

PHP Blade:

```blade
@switch($plan)
    @case('pro')
        <b>Pro</b>
        @break
    @case('team')
        <b>Team</b>
        @break
    @default
        <b>Free</b>
@endswitch
```

oxblade:

```blade
@switch(plan)
    @case('pro')
        <b>Pro</b>
        @break
    @case('team')
        <b>Team</b>
        @break
    @default
        <b>Free</b>
@endswitch
```

Both render:

```html
<b>Team</b>
        
```

Cases compare strictly; the CLI rewrites a case PHP would only match loosely.

### match

PHP Blade:

```blade
@foreach ($tones as $tone)
<span class="{{ match ($tone) { 'ok' => 'green', 'warn', 'bad' => 'red', default => 'grey' } }}">{{ $tone }}</span>
@endforeach
```

oxblade:

```blade
@foreach (tone in tones)
<span class="{{ match tone { 'ok' => 'green', 'warn' | 'bad' => 'red', _ => 'grey' } }}">{{ tone }}</span>
@endforeach
```

Both render:

```html
<span class="green">ok</span>
<span class="red">bad</span>
<span class="grey">new</span>
```

PHP's `match` is strict, like Rust's; `default` is `_`, and several values share an arm with `|`.

### Numbers in conditions

PHP Blade:

```blade
@if ($count)
<p>{{ $count }} {{ $count > 1 ? 'cities' : 'city' }}</p>
@else
<p>No cities</p>
@endif
```

oxblade:

```blade
@if (count != 0)
<p>{{ count }} {{ if count > 1 { 'cities' } else { 'city' } }}</p>
@else
<p>No cities</p>
@endif
```

Both render:

```html
<p>3 cities</p>
```

A number isn't a `bool`; say what you test.

### Nested ternaries

PHP Blade:

```blade
@foreach ($scores as $score)
<li>{{ $score }}: {{ $score >= 80 ? 'great' : ($score >= 60 ? 'good' : 'needs work') }}</li>
@endforeach
```

oxblade:

```blade
@foreach (score in scores)
<li>{{ score }}: {{ if score >= 80 { 'great' } else if score >= 60 { 'good' } else { 'needs work' } }}</li>
@endforeach
```

Both render:

```html
<li>91: great</li>
<li>64: good</li>
<li>12: needs work</li>
```

## Loops

### The loop variable

PHP Blade:

```blade
<ol>
@foreach ($cities as $city)
    <li @class(['first' => $loop->first, 'last' => $loop->last, 'even' => $loop->even])>{{ $loop->iteration }}/{{ $loop->count }} {{ $city }} ({{ $loop->remaining }} left)</li>
@endforeach
</ol>
```

oxblade:

```blade
<ol>
@foreach (city in cities)
    <li @class(['first' => loop.first, 'last' => loop.last, 'even' => loop.even])>{{ loop.iteration }}/{{ loop.count }} {{ city }} ({{ loop.remaining }} left)</li>
@endforeach
</ol>
```

Both render:

```html
<ol>
    <li class="first">1/3 Lisbon (2 left)</li>
    <li class="even">2/3 Porto (1 left)</li>
    <li class="last">3/3 Faro (0 left)</li>
</ol>
```

### forelse

PHP Blade:

```blade
<ul>
@forelse ($events as $event)
    <li>{{ $event }}</li>
@empty
    <li>Nothing planned</li>
@endforelse
</ul>
```

oxblade:

```blade
<ul>
@forelse (event in events)
    <li>{{ event }}</li>
@empty
    <li>Nothing planned</li>
@endforelse
</ul>
```

Both render:

```html
<ul>
    <li>Nothing planned</li>
</ul>
```

### Keys and values

PHP Blade:

```blade
<dl>
@foreach ($costs as $item => $price)
    <dt>{{ $item }}</dt><dd>€{{ number_format($price, 2) }}</dd>
@endforeach
</dl>
```

oxblade:

```blade
<dl>
@foreach ((item, price) in costs)
    <dt>{{ item }}</dt><dd>€{{ number_format(price, 2) }}</dd>
@endforeach
</dl>
```

Both render:

```html
<dl>
    <dt>Rent</dt><dd>€1,450.00</dd>
    <dt>Coffee</dt><dd>€2.50</dd>
    <dt>Metro pass</dt><dd>€40.00</dd>
</dl>
```

A pair in parentheses is always key and value; over a list the key is the index.

### Destructuring each element

PHP Blade:

```blade
@foreach ($tabs as [$label, $icon])
<a href="#{{ $icon }}">{{ $label }}</a>
@endforeach
```

oxblade:

```blade
@foreach ([label, icon] in tabs)
<a href="#{{ icon }}">{{ label }}</a>
@endforeach
```

Both render:

```html
<a href="#home">Overview</a>
<a href="#wallet">Costs</a>
```

Brackets destructure the element, PHP's `as [$a, $b]`.

### for, while, break and continue

PHP Blade:

```blade
@for ($i = 0; $i < 10; $i += 2)<b>{{ $i }}</b>@endfor
@php($n = 1)
@while ($n < 100)<i>{{ $n }}</i>@php($n *= 3)@endwhile
@foreach ($ids as $id)
@continue($id === 2)
@break($id > 4)
<u>{{ $id }}</u>
@endforeach
```

oxblade:

```blade
@for (i in (0..10).step_by(2))<b>{{ i }}</b>@endfor
@let(mut n = 1)
@while (n < 100)<i>{{ n }}</i>@code(n *= 3)@endwhile
@foreach (id in ids)
@continue(id == 2)
@break(id > 4)
<u>{{ id }}</u>
@endforeach
```

Both render:

```html
<b>0</b><b>2</b><b>4</b><b>6</b><b>8</b><i>1</i><i>3</i><i>9</i><i>27</i><i>81</i><u>1</u>
<u>3</u>
```

### Nested loops and loop.parent

PHP Blade:

```blade
@foreach ($regions as $region => $cities)
<h4>{{ $loop->iteration }}. {{ $region }}</h4>
@foreach ($cities as $city)
<p>{{ $loop->parent->iteration }}.{{ $loop->iteration }} {{ $city }} (depth {{ $loop->depth }})</p>
@endforeach
@endforeach
```

oxblade:

```blade
@foreach ((region, cities) in regions)
<h4>{{ loop.iteration }}. {{ region }}</h4>
@foreach (city in cities)
<p>{{ loop.parent.iteration }}.{{ loop.iteration }} {{ city }} (depth {{ loop.depth }})</p>
@endforeach
@endforeach
```

Both render:

```html
<h4>1. Europe</h4>
<p>1.1 Lisbon (depth 2)</p>
<p>1.2 Berlin (depth 2)</p>
<h4>2. Asia</h4>
<p>2.1 Da Nang (depth 2)</p>
```

### Ranges

PHP Blade:

```blade
<p>@foreach (range(1, 5) as $n){{ $n }}{{ $loop->last ? '' : ', ' }}@endforeach</p>
<p>@foreach (array_reverse(range(1, 3)) as $n){{ $n }}@endforeach</p>
```

oxblade:

```blade
<p>@foreach (n in 1..=5){{ n }}{{ if loop.last { '' } else { ', ' } }}@endforeach</p>
<p>@foreach (n in (1..=3).rev()){{ n }}@endforeach</p>
```

Both render:

```html
<p>1, 2, 3, 4, 5</p>
<p>321</p>
```

A Blade trap that holds in both: `@endif@endforeach` is not two directives, because an `@` straight after a letter is text (rule W7), so the first draft of this example failed to compile in PHP.

## Expressions

### Percentages and integer division

PHP Blade:

```blade
@foreach ($answers as $label => $votes)
<li>{{ $label }}: {{ round($votes / $total * 100) }}% ({{ intdiv($votes, 10) }} tens, {{ $votes % 10 }} left)</li>
@endforeach
```

oxblade:

```blade
@foreach ((label, votes) in answers)
<li>{{ label }}: {{ round(votes as f64 / total as f64 * 100.0) }}% ({{ votes / 10 }} tens, {{ votes % 10 }} left)</li>
@endforeach
```

Both render:

```html
<li>Remote: 61% (6 tens, 1 left)</li>
<li>Hybrid: 27% (2 tens, 7 left)</li>
<li>Office: 12% (1 tens, 2 left)</li>
```

Integer division is Rust's `/`; a share casts to `f64` first, as Rust code would. `round` is Laravel's (PHP-exact).

### Building strings

PHP Blade:

```blade
<p>{{ 'Hello '.$name.'!' }} · {{ "Welcome to {$city}" }} · {{ sprintf('%s has %d coworkings', $city, $count) }} · {{ $city.' ('.$count.')' }}</p>
```

oxblade:

```blade
<p>{{ 'Hello ' + name + '!' }} · {{ format('Welcome to {city}') }} · {{ php::sprintf('%s has %d coworkings', city, count) }} · {{ format('{} ({})', city, count) }}</p>
```

Both render:

```html
<p>Hello Ana! · Welcome to Lisbon · Lisbon has 42 coworkings · Lisbon (42)</p>
```

`+` joins two strings; a number goes through `format`. `sprintf` is PHP's, so it lives in `php::`.

### Comparisons, strict and loose

PHP Blade:

```blade
<p>{{ $a === $b ? 'same' : 'different' }} · {{ $a == $b ? 'loosely equal' : 'not equal' }} · {{ $x <=> $y }}</p>
```

oxblade:

```blade
<p>{{ if a == b { 'same' } else { 'different' } }} · {{ if php::loose_eq(a, b) { 'loosely equal' } else { 'not equal' } }} · {{ x.cmp(y) as i8 }}</p>
```

Both render:

```html
<p>different · loosely equal · -1</p>
```

`'01' == '1'` is true in PHP. Rust's `==` is strict, so a migrated loose comparison becomes `php::loose_eq`. `x.cmp(y)` is Rust's `Ordering`, and `as i8` gives `-1`, `0` or `1`, as `<=>` does.

### Casts

PHP Blade:

```blade
<p>{{ (int) $size }} · {{ (int) '12abc' }} · {{ (float) $price }} · {{ (bool) $zero ? 'yes' : 'no' }} · {{ (string) $count }}</p>
```

oxblade:

```blade
<p>{{ size.parse::<i64>()? }} · {{ php::intval('12abc') }} · {{ price.parse::<f64>()? }} · {{ if php::boolval(zero) { 'yes' } else { 'no' } }} · {{ count.to_string() }}</p>
```

Both render:

```html
<p>15 · 12 · 2.5 · no · 7</p>
```

Rust's `parse` for clean numbers (`?` makes a bad value a render error); PHP's forgiving conversions are `php::intval` and friends.

### Nested data and optional chains

PHP Blade:

```blade
<p>{{ $city->country->name }} · {{ $city->mayor?->name ?? 'No mayor listed' }} · {{ $city->stats['population'] ?? 'unknown' }} · {{ $city->tags[0] ?? 'untagged' }}</p>
```

oxblade:

```blade
<p>{{ city.country.name }} · {{ city.mayor?.name ?? 'No mayor listed' }} · {{ city.stats['population'] ?? 'unknown' }} · {{ city.tags[0] ?? 'untagged' }}</p>
```

Both render:

```html
<p>Portugal · No mayor listed · 545923 · untagged</p>
```

### Closures

PHP Blade:

```blade
<p>{{ implode(', ', array_map(fn ($c) => strtoupper($c), $codes)) }}</p>
<p>{{ collect($prices)->map(fn ($p, $item) => $item.': '.$p)->implode(' / ') }}</p>
```

oxblade:

```blade
<p>{{ codes.map(|c| c.to_ascii_uppercase()).join(', ') }}</p>
<p>{{ prices.map(|p, item| format('{item}: {p}')).join(' / ') }}</p>
```

Both render:

```html
<p>PT, ES, VN</p>
<p>Rent: 1450 / Food: 320</p>
```

A closure may take the value and the key, as Laravel passes both.

### PHP functions you meet in views

PHP Blade:

```blade
<p>{{ in_array('pt', $codes) ? 'has PT' : 'no PT' }} · {{ count($codes) }} · {{ implode('-', $codes) }} · {{ ucfirst($word) }} · {{ str_replace('-', ' ', $slug) }} · {{ trim($padded) }} · {{ str_contains($slug, 'visa') ? 'visa' : '' }}</p>
<p>{{ array_sum($nums) }} · {{ max($nums) }} · {{ min($nums) }} · {{ abs(-4) }} · {{ floor(2.7) }} · {{ ceil(2.1) }}</p>
<p>{!! nl2br(e($note)) !!}</p>
```

oxblade:

```blade
<p>{{ if codes.contains('pt') { 'has PT' } else { 'no PT' } }} · {{ codes.len() }} · {{ codes.join('-') }} · {{ word.ucfirst() }} · {{ slug.replace('-', ' ') }} · {{ padded.trim() }} · {{ if slug.contains('visa') { 'visa' } else { '' } }}</p>
<p>{{ nums.sum() }} · {{ nums.max() }} · {{ nums.min() }} · {{ (-4).abs() }} · {{ 2.7.floor() }} · {{ 2.1.ceil() }}</p>
<p>{!! nl2br(note) !!}</p>
```

Both render:

```html
<p>has PT · 2 · pt-es · Lisbon · digital nomad visa · hi · visa</p>
<p>16 · 9 · 3 · 4 · 2 · 3</p>
<p>Line one<br />
Line &lt;two&gt;</p>
```

PHP's `floor` and `ceil` return the floats `2.0` and `3.0`; PHP's `echo` and Rust's `Display` both print them as `2` and `3`. `nl2br` escapes first and returns trusted HTML.

## Collections

### Filter, sort, pluck, join

PHP Blade:

```blade
<p>{{ $cities->where('country', 'Portugal')->sortByDesc('score')->pluck('name')->join(', ', ' and ') }}</p>
<p>{{ $cities->filter(fn ($c) => $c->score >= 80)->count() }} of {{ $cities->count() }} score 80+</p>
```

oxblade:

```blade
<p>{{ cities.where('country', 'Portugal').sort_by_desc('score').pluck('name').join(', ', ' and ') }}</p>
<p>{{ cities.filter(|c| c.score >= 80).len() }} of {{ cities.len() }} score 80+</p>
```

Both render:

```html
<p>Lisbon, Porto and Faro</p>
<p>3 of 4 score 80+</p>
```

Laravel's method names, Rust's semantics: `where` is strict, `count()` is `len()`.

### Group, key and map with keys

PHP Blade:

```blade
@foreach ($cities->groupBy('country') as $country => $group)
<h4>{{ $country }} ({{ $group->count() }})</h4>
@endforeach
<p>{{ $cities->keyBy('slug')->keys()->implode(', ') }}</p>
<p>{{ $cities->mapWithKeys(fn ($c) => [$c->slug => $c->score])->toJson() }}</p>
```

oxblade:

```blade
@foreach ((country, group) in cities.group_by('country'))
<h4>{{ country }} ({{ group.len() }})</h4>
@endforeach
<p>{{ cities.key_by('slug').keys().join(', ') }}</p>
<p>{{ cities.map_with_keys(|c| ({ [c.slug]: c.score })).to_json() }}</p>
```

Both render:

```html
<h4>Portugal (2)</h4>
<h4>Spain (1)</h4>
<p>lisbon, porto, valencia</p>
<p>{&quot;lisbon&quot;:84,&quot;porto&quot;:81,&quot;valencia&quot;:86}</p>
```

`{ [key]: value }` is a map literal with a computed key; after `|c|` a `{` opens a block, as in Rust, so the map sits in parentheses.

### Aggregates

PHP Blade:

```blade
<p>Total {{ $costs->sum('amount') }} · average {{ number_format($costs->avg('amount'), 1) }} · max {{ $costs->max('amount') }} · min {{ $costs->min('amount') }} · {{ $costs->sum(fn ($c) => $c->amount * 12) }}/year</p>
```

oxblade:

```blade
<p>Total {{ costs.sum('amount') }} · average {{ number_format(costs.avg('amount'), 1) }} · max {{ costs.max('amount') }} · min {{ costs.min('amount') }} · {{ costs.sum(|c| c.amount * 12) }}/year</p>
```

Both render:

```html
<p>Total 1855 · average 618.3 · max 1450 · min 85 · 22260/year</p>
```

### Chunks for a grid

PHP Blade:

```blade
@foreach ($photos->chunk(2) as $row)
<div class="row">@foreach ($row as $photo)<img src="{{ $photo }}">@endforeach</div>
@endforeach
```

oxblade:

```blade
@foreach (row in photos.chunk(2))
<div class="row">@foreach (photo in row)<img src="{{ photo }}">@endforeach</div>
@endforeach
```

Both render:

```html
<div class="row"><img src="/a.jpg"><img src="/b.jpg"></div>
<div class="row"><img src="/c.jpg"></div>
```

### Kept keys: where Rust and PHP differ

PHP Blade:

```blade
<script>window.big = @json($nums->filter(fn ($n) => $n > 1));</script>
<script>window.list = @json($nums->filter(fn ($n) => $n > 1)->values());</script>
```

oxblade:

```blade
<script>window.big = @json(php::array_filter(nums, |n| n > 1));</script>
<script>window.list = @json(nums.filter(|n| n > 1));</script>
```

Both render:

```html
<script>window.big = {"1":2,"2":3};</script>
<script>window.list = [2,3];</script>
```

Laravel's `filter` keeps the keys, so the JSON is an object; Rust Blade's `filter` returns a list. The CLI keeps PHP's shape with `php::array_filter` only where the keys reach the output, as in the first line.

### first, firstWhere, contains, isEmpty

PHP Blade:

```blade
<p>{{ $cities->first()->name }} · {{ $cities->firstWhere('slug', 'porto')->name }} · {{ $cities->contains('slug', 'faro') ? 'has Faro' : 'no Faro' }} · {{ $cities->isEmpty() ? 'empty' : 'not empty' }}</p>
```

oxblade:

```blade
<p>{{ cities.first().name }} · {{ cities.first_where('slug', 'porto').name }} · {{ if cities.contains('slug', 'faro') { 'has Faro' } else { 'no Faro' } }} · {{ if cities.is_empty() { 'empty' } else { 'not empty' } }}</p>
```

Both render:

```html
<p>Lisbon · Porto · no Faro · not empty</p>
```

### unique, take, skip, reverse

PHP Blade:

```blade
<p>{{ $tags->unique()->implode(', ') }} · {{ $tags->take(2)->implode(', ') }} · {{ $tags->skip(3)->implode(', ') }} · {{ $tags->reverse()->implode(', ') }}</p>
```

oxblade:

```blade
<p>{{ tags.unique().join(', ') }} · {{ tags.take(2).join(', ') }} · {{ tags.skip(3).join(', ') }} · {{ tags.rev().join(', ') }}</p>
```

Both render:

```html
<p>beach, food, surf, nightlife · beach, food · surf, nightlife · nightlife, surf, beach, food, beach</p>
```

Rust's names win where both exist (`rev`, `join`).

## Str, numbers and dates

### Str helpers

PHP Blade:

```blade
<p>{{ Str::limit($title, 30) }} · {{ Str::words($title, 4) }} · {{ Str::slug($title) }} · {{ Str::title($lower) }} · {{ Str::headline('cost_of_living') }} · {{ Str::plural('city', $n) }}</p>
```

oxblade:

```blade
<p>{{ str::limit(title, 30) }} · {{ str::words(title, 4) }} · {{ str::slug(title) }} · {{ str::title(lower) }} · {{ str::headline('cost_of_living') }} · {{ str::plural('city', n) }}</p>
```

Both render:

```html
<p>The 25 best cities for remote... · The 25 best cities... · the-25-best-cities-for-remote-work-in-2027 · São Paulo · Cost Of Living · cities</p>
```

Laravel's helpers, PHP-exact, from `laravel-rust-format`.

### Fluent strings

PHP Blade:

```blade
<p>{{ Str::of($slug)->replace('-', ' ')->title()->append('!') }} · {{ Str::of($email)->after('@')->upper() }}</p>
```

oxblade:

```blade
<p>{{ slug.replace('-', ' ').title().append('!') }} · {{ email.after('@').upper() }}</p>
```

Both render:

```html
<p>Digital Nomad Visa! · EXAMPLE.COM</p>
```

`Str::of(..)->…` chains are methods on strings.

### Numbers

PHP Blade:

```blade
<p>{{ number_format($n) }} · {{ number_format($price, 2) }} · {{ number_format($price, 2, ',', '.') }} · {{ Number::fileSize($bytes) }} · {{ Number::percentage($share, 1) }} · {{ Number::abbreviate($pop) }}</p>
```

oxblade:

```blade
<p>{{ number_format(n) }} · {{ number_format(price, 2) }} · {{ number_format(price, 2, ',', '.') }} · {{ number::file_size(bytes) }} · {{ number::percentage(share, 1) }} · {{ number::abbreviate(pop) }}</p>
```

Both render:

```html
<p>1,234,567 · 1,999.50 · 1.999,50 · 1 MB · 12.3% · 546K</p>
```

### Dates

PHP Blade:

```blade
@php($published = \Illuminate\Support\Carbon::parse($at))
<p>{{ $published->format('j M Y') }} · {{ $published->diffForHumans() }} · {{ $published->toDateString() }} · {{ $published->isPast() ? 'past' : 'future' }} · {{ $published->addDays(30)->format('D j M') }}</p>
```

oxblade:

```blade
@let(published = date(at))
<p>{{ published.format('j M Y') }} · {{ published.diff_for_humans() }} · {{ published.to_date_string() }} · {{ if published.is_past() { 'past' } else { 'future' } }} · {{ published.add_days(30).format('D j M') }}</p>
```

Both render:

```html
<p>20 Nov 2026 · 2 weeks ago · 2026-11-20 · past · Sun 20 Dec</p>
```

`date(..)` gives Carbon's API in snake_case with PHP's format letters; `now()` uses the framework's clock.

## From @php to @code

### One-line @php

PHP Blade:

```blade
@php($label = $count === 1 ? 'mission' : 'missions')
<p>{{ $count }} {{ $label }}</p>
```

oxblade:

```blade
@let(label = if count == 1 { 'mission' } else { 'missions' })
<p>{{ count }} {{ label }}</p>
```

Both render:

```html
<p>3 missions</p>
```

### A block that builds a list

PHP Blade:

```blade
@php
    $links = [];
    foreach ($sections as $key => $section) {
        if (! $section['enabled']) {
            continue;
        }
        $links[] = ['href' => '#'.$key, 'label' => ucfirst($section['title'])];
    }
    $summary = count($links).' of '.count($sections).' sections';
@endphp
<nav aria-label="{{ $summary }}">@foreach ($links as $link)<a href="{{ $link['href'] }}">{{ $link['label'] }}</a>@endforeach</nav>
```

oxblade:

```blade
@code
    let mut links = [];
    for (key, section) in sections {
        if !section['enabled'] {
            continue;
        }
        links.push({ href: '#' + key, label: section['title'].ucfirst() });
    }
    let summary = format('{} of {} sections', links.len(), sections.len());
@endcode
<nav aria-label="{{ summary }}">@foreach (link in links)<a href="{{ link['href'] }}">{{ link['label'] }}</a>@endforeach</nav>
```

Both render:

```html
<nav aria-label="2 of 3 sections"><a href="#costs">Costs</a><a href="#visas">Visas</a></nav>
```

`$links[] = …` is `links.push(..)` on a `let mut` binding; `foreach` is `for … in`.

### A block with match and a class list

PHP Blade:

```blade
@php
    $tone = match (true) {
        $score >= 80 => 'ok',
        $score >= 50 => 'warn',
        default => 'bad',
    };
    $classes = ['score', 'score-'.$tone];
    if ($highlight) {
        $classes[] = 'is-highlighted';
    }
@endphp
<b class="{{ implode(' ', $classes) }}">{{ $score }}</b>
```

oxblade:

```blade
@code
    let tone = match () {
        _ if score >= 80 => 'ok',
        _ if score >= 50 => 'warn',
        _ => 'bad',
    };
    let mut classes = ['score', 'score-' + tone];
    if highlight {
        classes.push('is-highlighted');
    }
@endcode
<b class="{{ classes.join(' ') }}">{{ score }}</b>
```

Both render:

```html
<b class="score score-warn is-highlighted">67</b>
```

PHP's `match (true)` is a chain of guards; in Rust that is `match` with `if` guards (or an `if … else if` chain).

## Components

### Props and attribute merging

PHP Blade:

```blade
<x-demo-button class="is-wide" wire:click="save" disabled>Save</x-demo-button>
<x-demo-button variant="ghost" href="/help" type="submit" :data-count="3">Help</x-demo-button>
```

The component `components/demo-button`, in PHP:

```blade
@props(['variant' => 'primary', 'href' => null])
@if ($href)
<a {{ $attributes->merge(['class' => 'btn btn-'.$variant])->except('type') }} href="{{ $href }}">{{ $slot }}</a>
@else
<button {{ $attributes->merge(['type' => 'button', 'class' => 'btn btn-'.$variant]) }}>{{ $slot }}</button>
@endif
```

and in oxblade:

```blade
@props(variant: String = 'primary', href: Option<String> = None)
@if (filled(href))
<a {{ attributes.merge({ class: 'btn btn-' + variant }).except('type') }} href="{{ href }}">{{ slot }}</a>
@else
<button {{ attributes.merge({ type: 'button', class: 'btn btn-' + variant }) }}>{{ slot }}</button>
@endif
```

oxblade:

```blade
<x-demo-button class="is-wide" wire:click="save" disabled>Save</x-demo-button>
<x-demo-button variant="ghost" href="/help" type="submit" :data-count="3">Help</x-demo-button>
```

Both render:

```html
<button type="button" class="btn btn-primary is-wide" wire:click="save" disabled="disabled">Save</button>
<a class="btn btn-ghost" data-count="3" href="/help">Help</a>
```

Call sites don't change. Props are typed; `class` merges, other attributes replace.

### Named slots and slot attributes

PHP Blade:

```blade
<x-demo-card title="Lisbon" class="is-featured">
    <x-slot:header class="is-dark">Top pick</x-slot>
    <p>Sunny, walkable, great coffee.</p>
    <x-slot name="footer"><a href="/cities/lisbon">Read more</a></x-slot>
</x-demo-card>
```

The component `components/demo-card`, in PHP:

```blade
@props(['title' => null])
<article {{ $attributes->class(['card']) }}>
    @isset($header)<header {{ $header->attributes->class(['card-head']) }}>{{ $header }}</header>@endisset
    @if ($title)<h3>{{ $title }}</h3>@endif
    <div class="card-body">{{ $slot }}</div>
    @isset($footer)<footer>{{ $footer }}</footer>@endisset
</article>
```

and in oxblade:

```blade
@props(title: Option<String> = None)
<article {{ attributes.class(['card']) }}>
    @isset(header)<header {{ header.attributes.class(['card-head']) }}>{{ header }}</header>@endisset
    @if (filled(title))<h3>{{ title }}</h3>@endif
    <div class="card-body">{{ slot }}</div>
    @isset(footer)<footer>{{ footer }}</footer>@endisset
</article>
```

oxblade:

```blade
<x-demo-card title="Lisbon" class="is-featured">
    <x-slot:header class="is-dark">Top pick</x-slot>
    <p>Sunny, walkable, great coffee.</p>
    <x-slot name="footer"><a href="/cities/lisbon">Read more</a></x-slot>
</x-demo-card>
```

Both render:

```html
<article class="card is-featured">
    <header class="card-head is-dark">Top pick</header>    <h3>Lisbon</h3>    <div class="card-body"><p>Sunny, walkable, great coffee.</p></div>
    <footer><a href="/cities/lisbon">Read more</a></footer></article>
```

### @aware: a child reads its parent's prop

PHP Blade:

```blade
<x-demo-menu color="purple">
    <x-demo-menu-item>Home</x-demo-menu-item>
    <x-demo-menu-item>Cities</x-demo-menu-item>
</x-demo-menu>
```

The component `components/demo-menu`, in PHP:

```blade
@props(['color' => 'gray'])
<ul class="menu menu-{{ $color }}">{{ $slot }}</ul>
```

and in oxblade:

```blade
@props(color: String = 'gray')
<ul class="menu menu-{{ color }}">{{ slot }}</ul>
```

The component `components/demo-menu-item`, in PHP:

```blade
@aware(['color' => 'gray'])
<li class="item text-{{ $color }}">{{ $slot }}</li>
```

and in oxblade:

```blade
@aware(color: String = 'gray')
<li class="item text-{{ color }}">{{ slot }}</li>
```

oxblade:

```blade
<x-demo-menu color="purple">
    <x-demo-menu-item>Home</x-demo-menu-item>
    <x-demo-menu-item>Cities</x-demo-menu-item>
</x-demo-menu>
```

Both render:

```html
<ul class="menu menu-purple"><li class="item text-purple">Home</li>
    <li class="item text-purple">Cities</li></ul>
```

### Index components

PHP Blade:

```blade
<x-demo-tabs>
    <x-demo-tabs.tab :active="true">Overview</x-demo-tabs.tab>
    <x-demo-tabs.tab>Costs</x-demo-tabs.tab>
</x-demo-tabs>
```

The component `components/demo-tabs/index`, in PHP:

```blade
<div class="tabs" role="tablist">{{ $slot }}</div>
```

and in oxblade:

```blade
<div class="tabs" role="tablist">{{ slot }}</div>
```

The component `components/demo-tabs/tab`, in PHP:

```blade
@props(['active' => false])
<button @class(['tab', 'is-active' => $active]) role="tab">{{ $slot }}</button>
```

and in oxblade:

```blade
@props(active: bool = false)
<button @class(['tab', 'is-active' => active]) role="tab">{{ slot }}</button>
```

oxblade:

```blade
<x-demo-tabs>
    <x-demo-tabs.tab :active="true">Overview</x-demo-tabs.tab>
    <x-demo-tabs.tab>Costs</x-demo-tabs.tab>
</x-demo-tabs>
```

Both render:

```html
<div class="tabs" role="tablist"><button class="tab is-active" role="tab">Overview</button>
    <button class="tab" role="tab">Costs</button></div>
```

### Shorthand, Alpine and bare attributes

PHP Blade:

```blade
<x-demo-badge :$count pill x-show="open" ::class="{ 'is-new': fresh }" />
<x-demo-badge :count="$count * 2" />
```

The component `components/demo-badge`, in PHP:

```blade
@props(['count' => 0, 'pill' => false])
<span {{ $attributes->class(['badge', 'badge-pill' => $pill]) }}>{{ $count }}</span>
```

and in oxblade:

```blade
@props(count: i64 = 0, pill: bool = false)
<span {{ attributes.class(['badge', 'badge-pill' => pill]) }}>{{ count }}</span>
```

oxblade:

```blade
<x-demo-badge :$count pill x-show="open" ::class="{ 'is-new': fresh }" />
<x-demo-badge :count="count * 2" />
```

Both render:

```html
<span class="badge badge-pill" x-show="open" :class="{ 'is-new': fresh }">4</span>
<span class="badge">8</span>
```

`:$count` keeps its `$`: in a tag it marks the shorthand, not a variable. `::class` passes Alpine's `:class` through.

### Splitting the attribute bag

PHP Blade:

```blade
<x-demo-input label="Email" class="field" name="email" required placeholder="you@example.com" />
```

The component `components/demo-input`, in PHP:

```blade
@props(['label'])
<label {{ $attributes->only('class') }}>{{ $label }}
    <input {{ $attributes->except('class')->merge(['type' => 'text']) }}>
    @if ($attributes->has('required'))<abbr title="required">*</abbr>@endif
</label>
```

and in oxblade:

```blade
@props(label: String)
<label {{ attributes.only('class') }}>{{ label }}
    <input {{ attributes.except('class').merge({ type: 'text' }) }}>
    @if (attributes.has('required'))<abbr title="required">*</abbr>@endif
</label>
```

oxblade:

```blade
<x-demo-input label="Email" class="field" name="email" required placeholder="you@example.com" />
```

Both render:

```html
<label class="field">Email
    <input type="text" name="email" required="required" placeholder="you@example.com">
    <abbr title="required">*</abbr></label>
```

### Dynamic and legacy components

PHP Blade:

```blade
<x-dynamic-component :component="$kind" class="mt-4">Hi</x-dynamic-component>
@component('components.demo-alert', ['type' => 'error'])
    @slot('title') Oops @endslot
    Something went wrong.
@endcomponent
```

The component `components/demo-alert`, in PHP:

```blade
@props(['type' => 'info', 'title' => null])
<div {{ $attributes->class(['alert', 'alert-'.$type]) }}>@if ($title)<b>{{ $title }}</b> @endif{{ $slot }}</div>
```

and in oxblade:

```blade
@props(type: String = 'info', title: Option<String> = None)
<div {{ attributes.class(['alert', 'alert-' + type]) }}>@if (filled(title))<b>{{ title }}</b> @endif{{ slot }}</div>
```

oxblade:

```blade
<x-dynamic-component :component="kind" class="mt-4">Hi</x-dynamic-component>
@component('components.demo-alert', { type: 'error' })
    @slot('title') Oops @endslot
    Something went wrong.
@endcomponent
```

Both render:

```html
<div class="alert alert-info mt-4">Hi</div>
<div class="alert alert-error"><b>Oops</b> Something went wrong.</div>
```

### A class component

PHP Blade:

```blade
<x-alert type="error" message="Card declined" />
```

oxblade:

```blade
<x-alert type="error" message="Card declined" />
```

PHP:

```php
class Alert extends Component
{
    public function __construct(public string $type = 'info', public ?string $message = null) {}

    public function isError(): bool { return $this->type === 'error'; }

    public function shouldRender(): bool { return $this->message !== null; }

    public function render(): View { return view('components.alert'); }
}
```

```blade
<div @class(['alert', 'alert-danger' => $isError()])>{{ $message }}</div>
```

Rust:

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

```blade
<div @class(['alert', 'alert-danger' => is_error()])>{{ message }}</div>
```

## Layouts, includes and stacks

### Template inheritance

PHP Blade:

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

oxblade:

```blade
@extends('demo-layout')
@section('title', 'Lisbon')
@section('sidebar')
    @parent
    <p>City links</p>
@endsection
@section('content')
    <h1>{{ name }}</h1>
@endsection
```

Both render:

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

The layout uses `@yield`, `@section … @show` and `@hasSection`; it is the same file in both.

### Includes in every form

PHP Blade:

```blade
<ul>
    @include('demo-row', ['label' => 'Rent', 'value' => $rent])
    @includeIf('missing-partial', ['label' => 'x'])
    @includeWhen($showFood, 'demo-row', ['label' => 'Food', 'value' => 320])
    @includeUnless($showFood, 'demo-row', ['label' => 'Food', 'value' => 'hidden'])
    @includeFirst(['missing-row', 'demo-row'], ['label' => 'Coworking', 'value' => 150])
    @each('demo-item', $tags, 'item', 'demo-empty')
</ul>
```

oxblade:

```blade
<ul>
    @include('demo-row', { label: 'Rent', value: rent })
    @includeIf('missing-partial', { label: 'x' })
    @includeWhen(show_food, 'demo-row', { label: 'Food', value: 320 })
    @includeUnless(show_food, 'demo-row', { label: 'Food', value: 'hidden' })
    @includeFirst(['missing-row', 'demo-row'], { label: 'Coworking', value: 150 })
    @each('demo-item', tags, 'item', 'demo-empty')
</ul>
```

Both render:

```html
<ul>
    <li>Rent: 1450</li>
            <li>Food: hidden</li>
    <li>Coworking: 150</li>
    <li>Coastal</li>
<li>Walkable</li>
</ul>
```

### Stacks, @once and @pushOnce

PHP Blade:

```blade
<x-demo-script />
<x-demo-script />
@pushOnce('styles', 'map-css')<link rel="stylesheet" href="/css/map.css">@endPushOnce
@pushOnce('styles', 'map-css')<link rel="stylesheet" href="/css/map.css">@endPushOnce
@prepend('scripts')<script src="/js/app.js"></script>@endprepend
<head>@stack('styles')</head>
<footer>@stack('scripts')</footer>
```

oxblade:

```blade
<x-demo-script />
<x-demo-script />
@pushOnce('styles', 'map-css')<link rel="stylesheet" href="/css/map.css">@endPushOnce
@pushOnce('styles', 'map-css')<link rel="stylesheet" href="/css/map.css">@endPushOnce
@prepend('scripts')<script src="/js/app.js"></script>@endprepend
<head>@stack('styles')</head>
<footer>@stack('scripts')</footer>
```

Both render:

```html
<div class="map"></div>
<div class="map"></div>
<head><link rel="stylesheet" href="/css/map.css"></head>
<footer><script src="/js/app.js"></script>        <script src="/js/map.js"></script>
    </footer>
```

Identical, as is the component that pushes once:

```blade
@once
    @push('scripts')
        <script src="/js/map.js"></script>
    @endpush
@endonce
<div class="map"></div>
```

### A page that extends a layout and includes a row

PHP Blade:

```blade
@include('demo-page', ['city' => $city])
```

The component `demo-page`, in PHP:

```blade
@extends('demo-layout')
@section('title', $city->name.' cost of living')
@section('content')
    @include('demo-row', ['label' => 'Rent', 'value' => number_format($city->rent)])
@endsection
```

and in oxblade:

```blade
@extends('demo-layout')
@section('title', city.name + ' cost of living')
@section('content')
    @include('demo-row', { label: 'Rent', value: number_format(city.rent) })
@endsection
```

oxblade:

```blade
@include('demo-page', { city })
```

Both render:

```html
<html>
<title>Porto cost of living</title>
<body>
            <p>Main sidebar</p>
        <main>    <li>Rent: 1,100</li>
</main>
    </body>
</html>
```

## Forms, auth and the request

### CSRF, method spoofing, old input and errors

PHP Blade:

```blade
<form method="POST" action="/reviews">
    @csrf
    @method('PATCH')
    <input name="email" value="{{ old('email', $email) }}" @class(['input', 'is-invalid' => $errors->has('email')])>
    @error('email')<p class="error">{{ $message }}</p>@enderror
    <select name="months">@foreach ([1, 3, 6] as $m)<option value="{{ $m }}" @selected(old('months', 3) == $m)>{{ $m }}</option>@endforeach</select>
    <input type="checkbox" name="remote" @checked(old('remote'))>
</form>
```

oxblade:

```blade
<form method="POST" action="/reviews">
    @csrf
    @method('PATCH')
    <input name="email" value="{{ old('email', email) }}" @class(['input', 'is-invalid' => errors.has('email')])>
    @error('email')<p class="error">{{ message }}</p>@enderror
    <select name="months">@foreach (m in [1, 3, 6])<option value="{{ m }}" @selected(php::loose_eq(old('months', 3), m))>{{ m }}</option>@endforeach</select>
    <input type="checkbox" name="remote" @checked(filled(old('remote')))>
</form>
```

Both render:

```html
<form method="POST" action="/reviews">
    <input type="hidden" name="_token" value="csrf-token-for-docs" autocomplete="off">    <input type="hidden" name="_method" value="PATCH">    <input name="email" value="ana@" class="input is-invalid">
    <p class="error">The email field must be a valid email address.</p>    <select name="months"><option value="1" >1</option><option value="3" >3</option><option value="6" selected>6</option></select>
    <input type="checkbox" name="remote" checked>
</form>
```

Old input is always a string (`'6'`), and PHP's `==` matched it against the integer `6`. The CLI keeps that with `php::loose_eq`; a hand-written template would compare `old('months', '3') == m.to_string()`.

### Auth and abilities

PHP Blade:

```blade
@auth<a href="/me">{{ auth()->user()->name }}</a>@else<a href="/login">Sign in</a>@endauth
@guest<p>Guests see the summary only.</p>@endguest
@can('edit-city')<a href="/admin/cities/lisbon">Edit</a>@endcan
@cannot('delete-city')<span>Can't delete</span>@endcannot
```

oxblade:

```blade
@auth<a href="/me">{{ auth_user.name }}</a>@else<a href="/login">Sign in</a>@endauth
@guest<p>Guests see the summary only.</p>@endguest
@can('edit-city')<a href="/admin/cities/lisbon">Edit</a>@endcan
@cannot('delete-city')<span>Can't delete</span>@endcannot
```

Both render:

```html
<a href="/me">Ana</a><a href="/admin/cities/lisbon">Edit</a><span>Can't delete</span>
```

The user is shared by middleware as `auth_user`; `@can` reads the abilities snapshot the handler built with the framework's policies.

### Environment and session flashes

PHP Blade:

```blade
@env('local')<p>Local build</p>@endenv
@production<script defer src="/e.js"></script>@endproduction
@session('status')<p class="flash">{{ $value }}</p>@endsession
```

oxblade:

```blade
@env('local')<p>Local build</p>@endenv
@production<script defer src="/e.js"></script>@endproduction
@session('status')<p class="flash">{{ value }}</p>@endsession
```

Both render:

```html
<p>Local build</p><p class="flash">Saved!</p>
```

## JSON, JavaScript, Alpine and htmx

### @json and @js

PHP Blade:

```blade
<script type="application/json" id="data">@json($payload)</script>
<script>window.pretty = @json($small, JSON_PRETTY_PRINT);</script>
<div x-data="{ tabs: @js($tabs), active: @js($active), none: @js([]) }"></div>
```

oxblade:

```blade
<script type="application/json" id="data">@json(payload)</script>
<script>window.pretty = @json(small, [pretty_print]);</script>
<div x-data="{ tabs: @js(tabs), active: @js(active), none: @js([]) }"></div>
```

Both render:

```html
<script type="application/json" id="data">{"name":"S\u00e3o Paulo \u0026 Co\u0027s","path":"\/cities\/sao-paulo","html":"\u003C\/script\u003E\u003Cb\u003E"}</script>
<script>window.pretty = {
    "a": 1
};</script>
<div x-data="{ tabs: JSON.parse('[\u0022overview\u0022,\u0022costs\u0022]'), active: 'it\u0027s', none: [] }"></div>
```

Laravel's output exactly: `JSON_HEX_*` escapes, `\/`, and `JSON.parse('…')` for `@js`.

### An Alpine and htmx widget

PHP Blade:

```blade
<div x-data="{ open: false, tab: @js($tabs[0]) }" class="widget">
    @foreach ($tabs as $tab)
    <button @click="tab = '{{ $tab }}'" :class="{ 'is-active': tab === '{{ $tab }}' }">{{ ucfirst($tab) }}</button>
    @endforeach
    <div hx-get="/cities/{{ $slug }}/costs" hx-trigger="revealed" hx-swap="outerHTML">Loading…</div>
    <p x-show="open" x-cloak>@{{ not_blade }}</p>
</div>
```

oxblade:

```blade
<div x-data="{ open: false, tab: @js(tabs[0]) }" class="widget">
    @foreach (tab in tabs)
    <button @click="tab = '{{ tab }}'" :class="{ 'is-active': tab === '{{ tab }}' }">{{ tab.ucfirst() }}</button>
    @endforeach
    <div hx-get="/cities/{{ slug }}/costs" hx-trigger="revealed" hx-swap="outerHTML">Loading…</div>
    <p x-show="open" x-cloak>@{{ not_blade }}</p>
</div>
```

Both render:

```html
<div x-data="{ open: false, tab: 'overview' }" class="widget">
        <button @click="tab = 'overview'" :class="{ 'is-active': tab === 'overview' }">Overview</button>
        <button @click="tab = 'costs'" :class="{ 'is-active': tab === 'costs' }">Costs</button>
        <div hx-get="/cities/lisbon/costs" hx-trigger="revealed" hx-swap="outerHTML">Loading…</div>
    <p x-show="open" x-cloak>{{ not_blade }}</p>
</div>
```

Alpine and htmx attributes pass through untouched. HTML escaping doesn't make data safe inside JavaScript, so `check` warns on `'{{ tab }}'` in `@click` and suggests `{{ js(tab) }}` (the function form of `@js`), which a new template should use.

## Translations and custom directives

### Translations

PHP Blade:

```blade
<p>{{ __('Welcome back, :name', ['name' => $name]) }} · {{ __('Welcome back, :Name', ['name' => $name]) }}</p>
<p>@choice('{0} No cities|{1} One city|[2,*] :count cities', $n) · {{ trans_choice('{0} No cities|{1} One city|[2,*] :count cities', 0) }}</p>
```

oxblade:

```blade
<p>{{ __('Welcome back, :name', { name }) }} · {{ __('Welcome back, :Name', { name }) }}</p>
<p>@choice('{0} No cities|{1} One city|[2,*] :count cities', n) · {{ trans_choice('{0} No cities|{1} One city|[2,*] :count cities', 0) }}</p>
```

Both render:

```html
<p>Welcome back, ana · Welcome back, Ana</p>
<p>14 cities · No cities</p>
```

### Custom directives and conditions

PHP Blade:

```blade
<p>@money($price)</p>
@weekend($day)<p>Closed</p>@elseweekend('Sun')<p>Sunday</p>@else<p>Open</p>@endweekend
```

oxblade:

```blade
<p>@money(price)</p>
@weekend(day)<p>Closed</p>@elseweekend('Sun')<p>Sunday</p>@else<p>Open</p>@endweekend
```

Both render:

```html
<p>1,999.50 €</p>
<p>Closed</p>
```

Registered in PHP with `Blade::directive('money', fn ($e) => "<?php echo number_format($e, 2).' €'; ?>")` and `Blade::if('weekend', fn ($day) => in_array($day, ['Sat', 'Sun'], true))`; in Rust with `.directive("money", "{{ number_format({0}, 2) }} €")` and `.condition("weekend", |day: &str| matches!(day, "Sat" | "Sun"))`.

## Fragments, pagination and debugging

### Fragments for htmx

PHP Blade:

```blade
<ul id="results">
    @fragment('results')
        @foreach ($users as $user)
            <li>{{ $user->name }}</li>
        @endforeach
    @endfragment
</ul>
```

oxblade:

```blade
<ul id="results">
    @fragment('results')
        @foreach (user in users)
            <li>{{ user.name }}</li>
        @endforeach
    @endfragment
</ul>
```

The handler asks for one block: `view('users.index', data)->fragmentIf($request->hasHeader('HX-Request'), 'results')` in PHP, `view("users.index", data).fragment_if(partial, "results")` in Rust.

### Pagination

PHP Blade:

```blade
<p>Showing {{ $cities->firstItem() }} to {{ $cities->lastItem() }} of {{ $cities->total() }}</p>
@foreach ($cities as $city)<a href="{{ route('cities.show', $city) }}">{{ $city->name }}</a>@endforeach
@if ($cities->hasPages()){{ $cities->onEachSide(1)->links() }}@endif
```

oxblade:

```blade
<p>Showing {{ cities.first_item() }} to {{ cities.last_item() }} of {{ cities.total() }}</p>
@foreach (city in cities)<a href="{{ route('cities.show', city) }}">{{ city.name }}</a>@endforeach
@if (cities.has_pages()){{ cities.on_each_side(1).links() }}@endif
```

The engine rebuilds Laravel's paginator methods from the framework's serialized paginator; `@foreach` iterates its items.

### Dumping while debugging

PHP Blade:

```blade
@dump($city)
@dd($city->country)
```

oxblade:

```blade
@dump(city)
@dd(city.country)
```

Debug mode only. `@dd` stops the render with the framework's debug page; `check` flags both before a deploy.

## Longer, real-world examples

### A city card in a loop

PHP Blade:

```blade
<section class="cards">
@forelse ($cities as $city)
    @php
        $score = round($city->score / 10, 1);
        $tone = $score >= 8 ? 'ok' : ($score >= 6 ? 'warn' : 'bad');
        $monthly = $city->costs['rent'] + $city->costs['food'] + $city->costs['coworking'];
    @endphp
    <article @class(['card', 'card-'.$tone, 'is-first' => $loop->first]) data-slug="{{ $city->slug }}">
        <header>
            <h3>{{ $loop->iteration }}. {{ $city->name }}, {{ $city->country }}</h3>
            @if ($city->badge)<span class="badge">{{ Str::upper($city->badge) }}</span>@endif
        </header>
        <p class="score">{{ number_format($score, 1) }} / 10 · {{ Str::plural('review', $city->reviews) }}: {{ number_format($city->reviews) }}</p>
        <ul class="costs">
            @foreach ($city->costs as $item => $price)
                <li>{{ Str::headline($item) }} <b>€{{ number_format($price) }}</b></li>
            @endforeach
        </ul>
        <p class="total">About €{{ number_format($monthly) }} a month ({{ round($monthly / $budget * 100) }}% of your budget)</p>
        @if (count($city->tags))
            <p class="tags">{{ implode(' · ', array_map('ucfirst', $city->tags)) }}</p>
        @endif
        <footer>Updated {{ \Illuminate\Support\Carbon::parse($city->updated_at)->diffForHumans() }}</footer>
    </article>
@empty
    <p>No cities match your filters.</p>
@endforelse
</section>
```

oxblade:

```blade
<section class="cards">
@forelse (city in cities)
    @code
        let score = round(city.score as f64 / 10.0, 1);
        let tone = if score >= 8.0 { 'ok' } else if score >= 6.0 { 'warn' } else { 'bad' };
        let monthly = city.costs['rent'] + city.costs['food'] + city.costs['coworking'];
    @endcode
    <article @class(['card', 'card-' + tone, 'is-first' => loop.first]) data-slug="{{ city.slug }}">
        <header>
            <h3>{{ loop.iteration }}. {{ city.name }}, {{ city.country }}</h3>
            @if (filled(city.badge))<span class="badge">{{ str::upper(city.badge) }}</span>@endif
        </header>
        <p class="score">{{ number_format(score, 1) }} / 10 · {{ str::plural('review', city.reviews) }}: {{ number_format(city.reviews) }}</p>
        <ul class="costs">
            @foreach ((item, price) in city.costs)
                <li>{{ str::headline(item) }} <b>€{{ number_format(price) }}</b></li>
            @endforeach
        </ul>
        <p class="total">About €{{ number_format(monthly) }} a month ({{ round(monthly as f64 / budget as f64 * 100.0) }}% of your budget)</p>
        @if (!city.tags.is_empty())
            <p class="tags">{{ city.tags.map(|t| t.ucfirst()).join(' · ') }}</p>
        @endif
        <footer>Updated {{ date(city.updated_at).diff_for_humans() }}</footer>
    </article>
@empty
    <p>No cities match your filters.</p>
@endforelse
</section>
```

Both render:

```html
<section class="cards">
        <article class="card card-ok is-first" data-slug="lisbon">
        <header>
            <h3>1. Lisbon, Portugal</h3>
            <span class="badge">TOP PICK</span>        </header>
        <p class="score">8.4 / 10 · reviews: 1,284</p>
        <ul class="costs">
                            <li>Rent <b>€1,450</b></li>
                            <li>Food <b>€380</b></li>
                            <li>Coworking <b>€160</b></li>
                    </ul>
        <p class="total">About €1,990 a month (80% of your budget)</p>
                    <p class="tags">Coastal · Walkable</p>
                <footer>Updated 3 days ago</footer>
    </article>
        <article class="card card-bad" data-slug="da-nang">
        <header>
            <h3>2. Da Nang, Vietnam</h3>
                    </header>
        <p class="score">5.8 / 10 · review: 1</p>
        <ul class="costs">
                            <li>Rent <b>€520</b></li>
                            <li>Food <b>€210</b></li>
                            <li>Coworking <b>€90</b></li>
                    </ul>
        <p class="total">About €820 a month (33% of your budget)</p>
                <footer>Updated 1 month ago</footer>
    </article>
</section>
```

Every rule at once: a `@code` block, Rust arithmetic with one explicit cast for the share, `filled` for an optional string, `is_empty` for a list, Laravel's `Str` and `number_format`, a closure instead of `array_map('ucfirst', …)`, and a date.

### A settings form with components, errors and old input

PHP Blade:

```blade
<form method="POST" action="/settings" class="settings">
    @csrf
    @method('PUT')
    <x-demo-card title="Profile">
        <x-demo-input label="Display name" class="field" name="name" :value="old('name', $user->name)" required />
        @error('name')<p class="error">{{ $message }}</p>@enderror
        <x-demo-input label="Website" class="field" name="website" type="url" :value="old('website', $user->website)" />
        <x-slot name="footer">
            <label><input type="checkbox" name="public" @checked(old('public', $user->public))> Public profile</label>
        </x-slot>
    </x-demo-card>
    <x-demo-card title="Home base">
        <select name="city">
            @foreach ($cities as $slug => $name)
                <option value="{{ $slug }}" @selected(old('city', $user->city) === $slug)>{{ $name }}</option>
            @endforeach
        </select>
        <p>{{ trans_choice('{0} No saved cities|{1} One saved city|[2,*] :count saved cities', count($user->saved)) }}</p>
    </x-demo-card>
    <x-demo-button type="submit" :disabled="$errors->any()">Save</x-demo-button>
</form>
```

oxblade:

```blade
<form method="POST" action="/settings" class="settings">
    @csrf
    @method('PUT')
    <x-demo-card title="Profile">
        <x-demo-input label="Display name" class="field" name="name" :value="old('name', user.name)" required />
        @error('name')<p class="error">{{ message }}</p>@enderror
        <x-demo-input label="Website" class="field" name="website" type="url" :value="old('website', user.website)" />
        <x-slot name="footer">
            <label><input type="checkbox" name="public" @checked(php::boolval(old('public', user.public)))> Public profile</label>
        </x-slot>
    </x-demo-card>
    <x-demo-card title="Home base">
        <select name="city">
            @foreach ((slug, name) in cities)
                <option value="{{ slug }}" @selected(old('city', user.city) == slug)>{{ name }}</option>
            @endforeach
        </select>
        <p>{{ trans_choice('{0} No saved cities|{1} One saved city|[2,*] :count saved cities', user.saved.len()) }}</p>
    </x-demo-card>
    <x-demo-button type="submit" :disabled="errors.any()">Save</x-demo-button>
</form>
```

Both render:

```html
<form method="POST" action="/settings" class="settings">
    <input type="hidden" name="_token" value="csrf-token-for-docs" autocomplete="off">    <input type="hidden" name="_method" value="PUT">    <article class="card">
        <h3>Profile</h3>    <div class="card-body"><label class="field">Display name
    <input type="text" name="name" value="Ana &amp; Co" required="required">
    <abbr title="required">*</abbr></label>
        <p class="error">The name has already been taken.</p>        <label class="field">Website
    <input type="url" name="website" value="https://ana.dev">
    </label></div>
    <footer><label><input type="checkbox" name="public" checked> Public profile</label></footer></article>
    <article class="card">
        <h3>Home base</h3>    <div class="card-body"><select name="city">
                            <option value="lisbon" >Lisbon</option>
                            <option value="porto" selected>Porto</option>
                    </select>
        <p>2 saved cities</p></div>
    </article>
    <button type="submit" class="btn btn-primary" disabled="disabled">Save</button>
</form>
```

`old('public', user.public)` can be a string from the session or a `bool` from the model, so the migrated `@checked` keeps PHP's truthiness with `php::boolval`. The `value` attributes are bound (`:value="old(..)"`): written as a literal with an echo (`value="{{ old(..) }}"`), Blade would escape `Ana & Co` twice (`Ana &amp;amp; Co`), where oxblade escapes once.

## What doesn't port

### Queries, objects and class strings in a view

PHP Blade:

```blade
@php
    $recent = \App\Models\Review::where('city_id', $city->id)->latest()->take(3)->get();
    $formatter = new \NumberFormatter('pt_PT', \NumberFormatter::CURRENCY);
    $labels = $labelsClass::OWNERSHIP;
@endphp
```

oxblade:

```blade
{{-- RUST-BLADE-TODO(io): a database query; move it to the view model as `recent_reviews` --}}
{{-- RUST-BLADE-TODO(php-raw): `new NumberFormatter`; use number::currency(..) or a view-model field --}}
{{-- RUST-BLADE-TODO(static-call): a class name held in a variable; pass the labels in the view model --}}
```

Rendering is synchronous and does no I/O; PHP objects and class strings have no Rust equivalent in a template. The CLI leaves the original PHP inside each marker, and `check` fails until every marker is gone.
