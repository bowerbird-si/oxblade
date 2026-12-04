<nav class="ui-crumbs" aria-label="Breadcrumb">
    @foreach ($crumbs as $crumb)
        @if (! $loop->last && ! empty($crumb[1]))
            <a href="{{ $crumb[1] }}">{{ $crumb[0] }}</a><span aria-hidden="true">/</span>
        @else
            <span @if ($loop->last) aria-current="page" @endif>{{ $crumb[0] }}</span>
        @endif
    @endforeach
</nav>
<ol>
    @forelse ($cities as $city)
        <li>{{ $loop->iteration }}. {{ $city->name }}</li>
    @empty
        <li>No cities</li>
    @endforelse
</ol>
