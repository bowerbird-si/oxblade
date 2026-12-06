@php $n = 0.5; $n += +$amount; @endphp
{{ $n }}|{{ floor(match($flag) { true => +$amount, default => 1.5 }) }}
