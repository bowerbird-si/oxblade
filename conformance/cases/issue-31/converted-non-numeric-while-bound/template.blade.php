@php($n = +$value)
@while ($n < $bound)
    <i>{{ $n }}</i>
    @break
@endwhile
