@foreach ([1, 2, 3] as $i)
    @php
        if ($i === 2) {
            continue;
        }
    @endphp
    A{{ $i }}
@endforeach
@foreach ([1, 2, 3, 4] as $i)
    @php
        $n = $i + 1;
        if ($n === 2) {
            continue;
        }
        if ($n === 4) {
            continue;
        }
        $m = $n * 2;
    @endphp
    B{{ $m }}
@endforeach
@foreach ([1, 2] as $i)
    @php
        if ($i === 1) {
            $duplicate = true;
            continue;
        } else {
            $duplicate = false;
        }
        $seen = $i;
    @endphp
    C{{ $duplicate }}:{{ $seen }}
@endforeach
@php $result = 0.5; @endphp
@foreach ([1, 2] as $i)
    @php
        foreach ([2, 3] as $j) {
            if ($j === 2) {
                $result = $j;
                break 2;
            }
        }
        $result = 0.0;
    @endphp
    not reached
@endforeach
@php $result += 1.0; @endphp
D{{ $result }}
@foreach ([1, 2] as $i)
    @foreach ([1, 2] as $j)
        @php
            if ($j === 2) {
                continue 2;
            }
        @endphp
        E{{ $i }}{{ $j }}
    @endforeach
    not reached
@endforeach
@switch (1)
@case (1)
    F1
    @php
        break;
    @endphp
@default
    not reached
@endswitch
@foreach ([1, 2, 3, 4] as $i)
    @php
        if ($i === 2) {
            continue;
        } elseif ($i === 4) {
            break;
        }
    @endphp
    G{{ $i }}
@endforeach
END
