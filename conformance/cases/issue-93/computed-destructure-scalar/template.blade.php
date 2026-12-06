@php($rows = [['A', 'B'], 'not an array', false, null])
@foreach([0, 1, 2, 3] as $index)
    @php([$a, $b] = $rows[$index])
    {{ $a ?? '-' }}:{{ $b ?? '-' }}|
@endforeach
