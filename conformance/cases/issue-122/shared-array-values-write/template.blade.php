@php
$c = collect(['x' => 1]);
$a = array_values(['k' => $c]);
$a[0]['x'] = 7;
@endphp
{{ $c['x'] }}
