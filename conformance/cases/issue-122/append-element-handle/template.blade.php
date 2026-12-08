@php
$c = collect(['a']);
$b = $c;
$b[] = 'b';
@endphp
{{ $c }}|{{ $b }}
