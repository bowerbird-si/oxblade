@php($statuses = [10 => ['Ready', 'success'], 20 => ['Down', 'error']])
@foreach([10, 20] as $id)
    @php([$status, $type] = $statuses[$id])
    {{ $status }}:{{ $type }}|
@endforeach
@foreach([20, 10] as $id)
    @php([$status, $type] = $statuses[$id])
    @if($type === 'error'){{ $status }}@else{{ $type }}@endif|
@endforeach
