<nav aria-label="{{ $label ?? 'Navigation' }}" data-elements="{{ $elements ?? '' }}">
@if ($paginator->hasMorePages())
<a rel="next" href="{{ $paginator->nextPageUrl() }}">More</a>
@endif
</nav>
