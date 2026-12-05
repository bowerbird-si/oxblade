{{ true ? collect(collect('blue'))->values() : 'fallback' }}|{{ collect([false, 'green'])->map(fn ($n) => $n)->filter()->values() ?: 'fallback' }}
{{ collect([['n' => 2], ['n' => 1]])->sortBy('n')->pluck('n') ?? 'fallback' }}|{{ collect(['tag' => 'green'])->keys()->merge(['blue']) }}
L{{ collect(false)->first() }}R|{{ collect(true)->last() }}|{{ collect([0.1 + 0.2])->get(0) }}|{{ collect([['on' => false]])->pluck('on')[0] ?? 'fallback' }}
{{ collect([2, 1])->sortBy(fn ($value) => $value) }}|{{ collect([false, 'green'])->filter() }}
{{ (true ? collect('blue') : null)?->values() ?? 'fallback' }}|{{ (false ? collect('blue') : null)?->values() ?? 'fallback' }}
{{ collect([2, 1])->sort()->keys() }}|{{ collect([5 => 'five', '00' => 'double zero'])->keys() }}
