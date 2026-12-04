@for ($i = 1; $i <= 3; $i++)<b>{{ $i }}</b>@endfor
@php($n = 3)
@while ($n > 0)<i>{{ $n }}</i>@php($n--)@endwhile
@foreach ($rows as $row)
@foreach ($row as $cell)
{{ $loop->parent->iteration }}.{{ $loop->iteration }}={{ $cell }}@if (! $loop->last), @endif
@endforeach
@endforeach
