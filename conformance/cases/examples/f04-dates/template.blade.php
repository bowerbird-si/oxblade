@php($published = \Illuminate\Support\Carbon::parse($at))
<p>{{ $published->format('j M Y') }} · {{ $published->diffForHumans() }} · {{ $published->toDateString() }} · {{ $published->isPast() ? 'past' : 'future' }} · {{ $published->addDays(30)->format('D j M') }}</p>
