<p>{{ $cities->where('country', 'Portugal')->sortByDesc('score')->pluck('name')->join(', ', ' and ') }}</p>
<p>{{ $cities->filter(fn ($c) => $c->score >= 80)->count() }} of {{ $cities->count() }} score 80+</p>
