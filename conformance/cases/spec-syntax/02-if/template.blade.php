<div>
    @if ($title)
        <h2>{{ $title }}</h2>
    @elseif ($fallback)
        <h2>{{ $fallback }}</h2>
    @else
        <h2>Untitled</h2>
    @endif
    @unless ($hidden)<p>Shown</p>@endunless
    @isset($sub)<p>{{ $sub }}</p>@endisset
</div>
