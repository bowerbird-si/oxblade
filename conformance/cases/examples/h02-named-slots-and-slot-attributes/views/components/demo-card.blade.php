@props(['title' => null])
<article {{ $attributes->class(['card']) }}>
    @isset($header)<header {{ $header->attributes->class(['card-head']) }}>{{ $header }}</header>@endisset
    @if ($title)<h3>{{ $title }}</h3>@endif
    <div class="card-body">{{ $slot }}</div>
    @isset($footer)<footer>{{ $footer }}</footer>@endisset
</article>
