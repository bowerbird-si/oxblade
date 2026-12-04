<p>{{ $published->copy()->addMonthsNoOverflow()->toISOString() }}</p>
<p>{{ $published->copy()->addMonth()->subDays(2)->format('Y-m-d H:i:s.u P') }}</p>
<p>{{ $published->copy()->addDays(0)->startOfQuarter()->toDateString() }}</p>
<p>{{ $published->copy()->locale('fr')->addMonthsNoOverflow()->isoFormat('dddd D MMMM YYYY') }}</p>
<p>{{ $published->copy()->locale('de')->translatedFormat('l, j. F Y') }}</p>
<p>{{ $published->copy()->locale('fr')->diffForHumans($other) }}</p>
<p>{{ $published->copy()->locale('de')->calendar($other) }}</p>
<p>{{ json_encode([$published->betweenIncluded($published, $other), $published->betweenExcluded($published, $other), $published->diffInDays($other), $other->isFuture()]) }}</p>
<p>{{ $extreme->copy()->subYear()->toDateString() }}</p>
