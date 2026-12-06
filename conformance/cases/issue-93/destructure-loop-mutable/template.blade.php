@php
    foreach ([1, 2] as $i) {
        [$x] = [$i];
    }
@endphp
{{ $x }}|@php($x = 9){{ $x }}
