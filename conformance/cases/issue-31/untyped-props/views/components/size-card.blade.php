@props(['size' => 40])
@php $s = is_numeric($size) ? $size . 'px' : $size; @endphp
<div style="width:{{ $s }}"></div>
