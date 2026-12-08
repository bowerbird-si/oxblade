@php
$c = collect(['x' => 1]);
$a = array_slice([$c], 0);
$a[0]['x'] = 7;
@endphp
{{ $c['x'] }}
