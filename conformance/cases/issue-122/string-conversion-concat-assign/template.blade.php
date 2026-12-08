@php
$a = [collect(['k' => 'v'])];
$s = 'p:';
$s .= $a[0];
@endphp
{{ $s }}
