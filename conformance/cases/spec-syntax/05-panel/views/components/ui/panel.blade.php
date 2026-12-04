@props(['title' => null, 'subtitle' => null, 'icon' => null, 'flush' => false, 'level' => 2])
{{-- Card with optional header (title, subtitle, icon, actions slot) and footer slot (its attributes land on the footer). flush = no body padding (tables, maps). --}}
<section {{ $attributes->class(['ui-panel']) }}>
    @if ($title || isset($actions))
        <header class="ui-panel-head">
            <div class="ui-panel-heading">
                @if ($title)
                    <h{{ (int) $level }} class="ui-panel-title">@if ($icon)<span class="ui-tint tint-{{ \OxbladeOracle\IconMap::tint($icon) }}" aria-hidden="true"><x-ico :name="$icon" :emoji="$icon" :size="15" /></span>@endif{{ $title }}</h{{ (int) $level }}>
                @endif
                @if ($subtitle)<p class="ui-panel-sub">{{ $subtitle }}</p>@endif
            </div>
            @isset($actions)<div class="ui-panel-actions">{{ $actions }}</div>@endisset
        </header>
    @endif
    <div @class(['ui-panel-body', 'is-flush' => $flush])>{{ $slot }}</div>
    @isset($footer)<footer {{ $footer->attributes->class(['ui-panel-foot']) }}>{{ $footer }}</footer>@endisset
</section>
