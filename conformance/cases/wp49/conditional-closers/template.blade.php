@php($label = 'set')
@isset($label)
    @unless(false){{ $label }}@endif
@else
    missing
@endif
<div @isset($label)title="{{ $label }}"@endif></div>
@empty('')empty @endif
@if(true)plain @endisset
