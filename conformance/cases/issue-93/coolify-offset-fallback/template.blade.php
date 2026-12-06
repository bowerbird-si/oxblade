@php($badges = ['action' => ['Needs action', 'warning']])
@foreach(['action', 'missing'] as $step)
    @php([$label, $tone] = $badges[$step] ?? ['Not checked yet', 'neutral'])
    {{ $label }}:{{ $tone }}|
@endforeach
