<p>@foreach (range(1, 5) as $n){{ $n }}{{ $loop->last ? '' : ', ' }}@endforeach</p>
<p>@foreach (array_reverse(range(1, 3)) as $n){{ $n }}@endforeach</p>
