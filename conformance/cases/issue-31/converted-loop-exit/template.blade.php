@php
    $n = 0.5;
    for ($i = 0; $i < 2; $i++) {
        if ($flag) {
            $n = +$x;
            break;
        }
        $n = 0.0;
    }
    $n += 1.0;
@endphp
{{ $n }}
