@for ($i = 0; $i < 10; $i += 2)<b>{{ $i }}</b>@endfor
@php($n = 1)
@while ($n < 100)<i>{{ $n }}</i>@php($n *= 3)@endwhile
@foreach ($ids as $id)
@continue($id === 2)
@break($id > 4)
<u>{{ $id }}</u>
@endforeach
