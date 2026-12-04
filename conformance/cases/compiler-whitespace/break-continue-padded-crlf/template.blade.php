A|@foreach ([0, 1, 2, 3] as $i) 
@continue(($i == 0)) 
{{ $i }}@break(($i == 2)) 
<i>x</i>@endforeach 
