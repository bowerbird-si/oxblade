@php
$inner = collect(['x' => 1]);
$c1 = collect(['a' => $inner, 'n' => 1]);
$c2 = collect($c1);
$c2['n'] = 9;
$c2['a']['x'] = 7;
@endphp
{{ $c1['n'] }}|{{ $c2['n'] }}|{{ $inner['x'] }}
