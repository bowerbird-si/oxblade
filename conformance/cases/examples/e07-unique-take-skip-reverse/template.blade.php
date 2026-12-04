<p>{{ $tags->unique()->implode(', ') }} · {{ $tags->take(2)->implode(', ') }} · {{ $tags->skip(3)->implode(', ') }} · {{ $tags->reverse()->implode(', ') }}</p>
