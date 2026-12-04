<nav aria-label="{{ $label ?? 'Navigation' }}">
@foreach ($elements as $index => $element)
@if (is_string($element))
<span data-window="{{ $index }}">{{ $element }}</span>
@else
@foreach ($element as $page => $url)
<a data-window="{{ $index }}" href="{{ $url }}" @if ($page === $paginator->currentPage()) aria-current="page" @endif>{{ $page }}</a>
@endforeach
@endif
@endforeach
</nav>
