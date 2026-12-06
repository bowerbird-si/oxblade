@php($rows = [[1, 2], [3, 4], [1 => 8, 0 => 7]])
@foreach([0, 1, 2] as $index)
    @php([$a, $b] = $rows[$index])
    @php($a = $a + 1)
@endforeach
{{ $a }}:{{ $b }}
