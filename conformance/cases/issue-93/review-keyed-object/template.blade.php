@php($r = ['key' => collect([])])
@php(['key' => $x] = $r){{ $x ? 1 : 0 }}|
@foreach([$r] as ['key' => $item]){{ $item ? 1 : 0 }}@endforeach
