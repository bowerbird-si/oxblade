@php($top = $cities->where('country', 'Portugal')->sortByDesc('score')->take(2))
<p>{{ $top->pluck('name')->join(', ', ' and ') }} · avg {{ number_format($cities->avg('score'), 1) }} · {{ $cities->filter(fn ($c) => $c->score >= 80)->count() }} above 80</p>
<ul>
@foreach ($cities->groupBy('country') as $country => $group)
    <li>{{ $country }}: {{ $group->count() }} (best {{ $group->max('score') }})</li>
@endforeach
</ul>
