@if ($title)
<h2>{{ $title }}</h2>
@elseif ($fallback)
<h2>{{ $fallback }}</h2>
@else
<h2>Untitled</h2>
@endif
