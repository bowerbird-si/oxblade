{{ collect($words)->map(fn ($value) => $value)->count() }}|{{ collect($words)->isEmpty() ? 'empty' : 'full' }}|{{ collect($words)->first() }}
{{ collect($words)->map(fn ($value) => $value)->join(', ', ' and ') }}
{{ collect($items)->pluck('name')->values()->join(', ') }}
{{ collect([true, null, false, 1.0])->join('|') }}|{{ collect([false])->join('|', ' and ') === false ? 'boolean' : 'not boolean' }}
{{ collect([3 => 'a', '03' => 'b'])->map(fn ($value, $key) => $key === 3 ? 'integer' : $value)->join(', ') }}
{{ collect([['n' => 'one', 'k' => false], ['n' => 'two', 'k' => true]])->pluck('n', 'k') }}
{{ collect([['n' => 'Ada'], ['n' => 'Bo']])->implode('n', ' / ') }}
{{ collect([4])->join(', ', null) === 4 ? 'integer' : 'not integer' }}
{{ collect([3 => 'a', '03' => 'b'])->first(fn ($value, $key) => $key === 3 ? 'truthy' : '') }}
{{ collect([3 => 'a', '03' => 'b'])->contains(fn ($value, $key) => $key === 3 ? 'truthy' : '') ? 'found' : 'missing' }}
{{ collect($words)->take(1) }}|{{ collect($words)->chunk(1) }}
