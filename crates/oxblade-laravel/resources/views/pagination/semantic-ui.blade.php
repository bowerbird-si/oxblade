{{-- Ported from Illuminate/Pagination/resources/views/semantic-ui.blade.php (MIT). --}}@if (paginator.has_pages())
    <div class="ui pagination menu" role="navigation">
        {{-- Previous Page Link --}}
        @if (paginator.on_first_page())
            <a class="icon item disabled" aria-disabled="true" aria-label="@lang('pagination.previous')"> <i class="left chevron icon"></i> </a>
        @else
            <a class="icon item" href="{{ paginator.previous_page_url() }}" rel="prev" aria-label="@lang('pagination.previous')"> <i class="left chevron icon"></i> </a>
        @endif

        {{-- Pagination Elements --}}
        @foreach (element in elements)
            {{-- "Three Dots" Separator --}}
            @if (element.is_gap())
                <a class="icon item disabled" aria-disabled="true">...</a>
            @endif

            {{-- Array Of Links --}}
            @if (!element.is_gap())
                @foreach ((page, url) in element.pages())
                    @if (page == paginator.current_page())
                        <a class="item active" href="{{ url }}" aria-current="page">{{ page }}</a>
                    @else
                        <a class="item" href="{{ url }}">{{ page }}</a>
                    @endif
                @endforeach
            @endif
        @endforeach

        {{-- Next Page Link --}}
        @if (paginator.has_more_pages())
            <a class="icon item" href="{{ paginator.next_page_url() }}" rel="next" aria-label="@lang('pagination.next')"> <i class="right chevron icon"></i> </a>
        @else
            <a class="icon item disabled" aria-disabled="true" aria-label="@lang('pagination.next')"> <i class="right chevron icon"></i> </a>
        @endif
    </div>
@endif
