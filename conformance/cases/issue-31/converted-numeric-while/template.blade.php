@php($n = +$value)
@while ($n < $bound)
    <i>{{ $n }}</i>
    @php($n++)
@endwhile
