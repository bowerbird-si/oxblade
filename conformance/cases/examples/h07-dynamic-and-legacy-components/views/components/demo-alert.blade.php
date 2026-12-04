@props(['type' => 'info', 'title' => null])
<div {{ $attributes->class(['alert', 'alert-'.$type]) }}>@if ($title)<b>{{ $title }}</b> @endif{{ $slot }}</div>
