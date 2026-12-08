@php
$c = collect(['x' => 1]);
$a = [$c];
$a[0]['x'] = 7;
@endphp
{{ $c['x'] }}|{{ $a[0]['x'] }}
