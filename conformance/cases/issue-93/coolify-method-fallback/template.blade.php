@php($links = collect([['/docs', 'Docs']]))
@foreach([0, 1] as $step)
    @php([$link, $label] = $links->get($step) ?? [null, null])
    {{ $link ?? '-' }}:{{ $label ?? '-' }}|
@endforeach
