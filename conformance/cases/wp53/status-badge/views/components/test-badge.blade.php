@props(['kind' => 'neutral', 'label' => null, 'status' => null])
@php
$colors = ['neutral' => 'gray', 'warning' => 'amber'];
@endphp
<span class="{{ $colors[$kind] ?? $colors['neutral'] }}">{{ collect([$label, $status])->filter()->join(' ') }}</span>
