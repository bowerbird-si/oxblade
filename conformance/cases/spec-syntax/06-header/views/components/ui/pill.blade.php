@props(['tone' => 'neutral', 'icon' => null])
{{-- tone: neutral | ok | warn | bad | info | pro | acc --}}
<span {{ $attributes->class(['ui-pill', 'tone-'.$tone]) }}>@if ($icon)<x-ico :name="$icon" :size="13" />@endif{{ $slot }}</span>
