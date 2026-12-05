{{ true ? collect('blue') : 'fallback' }}|{{ collect(null) ?? 'fallback' }}|{{ collect(false) ?: 'fallback' }}
{{ collect($scalar) }}|{{ collect($missing_value) }}|{{ collect($rows) }}|{{ collect(collect([5 => 'keyed'])) }}
