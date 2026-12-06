@php($pair = [1, 2])
@foreach([0] as $i)
    @php([$a, $b] = $pair)
    {{ $a }}{{ $b }}
@endforeach
