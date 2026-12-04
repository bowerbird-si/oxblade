@props(['variant' => 'primary', 'href' => null])
@if ($href)
<a {{ $attributes->merge(['class' => 'btn btn-'.$variant])->except('type') }} href="{{ $href }}">{{ $slot }}</a>
@else
<button {{ $attributes->merge(['type' => 'button', 'class' => 'btn btn-'.$variant]) }}>{{ $slot }}</button>
@endif
