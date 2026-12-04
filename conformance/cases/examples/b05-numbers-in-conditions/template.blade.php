@if ($count)
<p>{{ $count }} {{ $count > 1 ? 'cities' : 'city' }}</p>
@else
<p>No cities</p>
@endif
