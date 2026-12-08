@php
$a = [Illuminate\Support\Collection::empty(), Illuminate\Support\Collection::wrap('hi'), Illuminate\Support\Collection::make(['a' => 1])];
@endphp
{{ $a[0] ? 1 : 0 }}|{{ $a[0] }}|{{ $a[1] }}|{{ $a[2] }}
