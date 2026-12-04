@props(['label', 'value', 'sub' => null, 'tone' => null, 'href' => null])
@php $tag = $href ? 'a' : 'div'; @endphp
<{{ $tag }} {{ $attributes->class(['ui-kpi', 'tone-'.$tone => $tone]) }} @if ($href) href="{{ $href }}" @endif>
    <span class="ui-kpi-label">{{ $label }}</span>
    <b class="ui-kpi-value">{{ $value }}</b>
    {{ $slot }}
    @if ($sub)<span class="ui-kpi-sub">{{ $sub }}</span>@endif
</{{ $tag }}>
