{{-- Ported from Illuminate/Pagination/resources/views/simple-bootstrap-3.blade.php (MIT). --}}@if (paginator.has_pages())
    <nav>
        <ul class="pagination">
            {{-- Previous Page Link --}}
            @if (paginator.on_first_page())
                <li class="disabled" aria-disabled="true"><span>@lang('pagination.previous')</span></li>
            @else
                <li><a href="{{ paginator.previous_page_url() }}" rel="prev">@lang('pagination.previous')</a></li>
            @endif

            {{-- Next Page Link --}}
            @if (paginator.has_more_pages())
                <li><a href="{{ paginator.next_page_url() }}" rel="next">@lang('pagination.next')</a></li>
            @else
                <li class="disabled" aria-disabled="true"><span>@lang('pagination.next')</span></li>
            @endif
        </ul>
    </nav>
@endif
