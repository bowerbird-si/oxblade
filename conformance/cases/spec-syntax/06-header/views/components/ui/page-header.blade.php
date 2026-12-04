@props(['title', 'subtitle' => null, 'badge' => null, 'crumbs' => [], 'icon' => null, 'art' => null])
{{--
    Page title block. Renders the page's single <h1>: use with <x-layouts.app :visible-heading="true">. art: the name of
    a section's painted horizon (components/art.css), drawn behind the header with its scenery along the bottom.
--}}
@php
    $showCrumbs = count($crumbs) > 0 && ! (
        count($crumbs) === 1
        && empty($crumbs[0][1])
        && mb_strtolower(trim((string) $crumbs[0][0])) === mb_strtolower(trim((string) $title))
    );
@endphp
<header {{ $attributes->class(['ui-page-header']) }}>
    @if ($art)<div class="ui-page-art art-img art-horizon art-{{ $art }}" aria-hidden="true"></div>@endif
    @if ($showCrumbs)
        <nav class="ui-crumbs" aria-label="Breadcrumb">
            @foreach ($crumbs as $crumb)
                @if (! $loop->last && ! empty($crumb[1]))
                    <a href="{{ $crumb[1] }}">{{ $crumb[0] }}</a><span aria-hidden="true">/</span>
                @else
                    <span @if ($loop->last) aria-current="page" @endif>{{ $crumb[0] }}</span>
                @endif
            @endforeach
        </nav>
    @endif
    @if (count($crumbs))
        <x-ui.crumbs-schema :crumbs="$crumbs" />
    @endif
    <div class="ui-page-header-row">
        <div class="ui-page-header-main">
            <div class="ui-page-title">
                @if ($badge)<x-ui.code :code="$badge" size="lg" />@endif
                @if ($icon)<x-ico :name="$icon" :size="22" />@endif
                <div class="ui-page-title-text">
                    <h1>{{ $title }}</h1>
                    @isset($pills)<div class="ui-pills">{{ $pills }}</div>@endisset
                </div>
            </div>
            @if ($subtitle)<p class="ui-page-sub">{{ $subtitle }}</p>@endif
        </div>
        @isset($actions)<div class="ui-actions">{{ $actions }}</div>@endisset
    </div>
    @isset($tabs){{ $tabs }}@endisset
</header>
