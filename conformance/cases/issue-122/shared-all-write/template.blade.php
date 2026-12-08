@php
$c = collect(['x' => 1]);
$a = collect([$c])->all();
$a[0]['x'] = 7;
@endphp
{{ $c['x'] }}
