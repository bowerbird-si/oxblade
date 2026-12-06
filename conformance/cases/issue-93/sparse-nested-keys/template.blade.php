@php $a = [[5]]; $a[0][3] = 4; $b = $a[0]; @endphp
@foreach($a[0] as $k => $v){{ $k === 3 ? 'Y' : 'N' }}@endforeach
@foreach($b as $k => $v){{ $k === 3 ? 'Y' : 'N' }}@endforeach
