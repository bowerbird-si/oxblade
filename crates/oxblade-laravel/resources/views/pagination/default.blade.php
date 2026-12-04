{{-- Ported from Illuminate/Pagination/resources/views/bootstrap-3.blade.php (MIT). --}}@if (paginator.has_pages())
    <nav>
        <ul class="pagination">
            {{-- Previous Page Link --}}
            @if (paginator.on_first_page())
                <li class="disabled" aria-disabled="true" aria-label="@lang('pagination.previous')">
                    <span aria-hidden="true">&lsaquo;</span>
                </li>
            @else
                <li>
                    <a href="{{ paginator.previous_page_url() }}" rel="prev" aria-label="@lang('pagination.previous')">&lsaquo;</a>
                </li>
            @endif

            {{-- Pagination Elements --}}
            @foreach (element in elements)
                {{-- "Three Dots" Separator --}}
                @if (element.is_gap())
                    <li class="disabled" aria-disabled="true"><span>...</span></li>
                @endif

                {{-- Array Of Links --}}
                @if (!element.is_gap())
                    @foreach ((page, url) in element.pages())
                        @if (page == paginator.current_page())
                            <li class="active" aria-current="page"><span>{{ page }}</span></li>
                        @else
                            <li><a href="{{ url }}">{{ page }}</a></li>
                        @endif
                    @endforeach
                @endif
            @endforeach

            {{-- Next Page Link --}}
            @if (paginator.has_more_pages())
                <li>
                    <a href="{{ paginator.next_page_url() }}" rel="next" aria-label="@lang('pagination.next')">&rsaquo;</a>
                </li>
            @else
                <li class="disabled" aria-disabled="true" aria-label="@lang('pagination.next')">
                    <span aria-hidden="true">&rsaquo;</span>
                </li>
            @endif
        </ul>
    </nav>
@endif
