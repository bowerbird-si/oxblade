@php
$c = collect(['x' => 1]);
$b = $c;
$b['x'] = 7;
@endphp
{{ $c['x'] }}|{{ $b['x'] }}
