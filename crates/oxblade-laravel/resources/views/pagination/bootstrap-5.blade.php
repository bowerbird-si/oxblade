{-- Ported from Illuminate/Pagination/resources/views/bootstrap-5.blade.php (MIT). --}@if (paginator.has_pages())
    <nav class="d-flex justify-items-center justify-content-between">
        <div class="d-flex justify-content-between flex-fill d-sm-none">
            <ul class="pagination">
                {{-- Previous Page Link --}}
                @if (paginator.on_first_page())
                    <li class="page-item disabled" aria-disabled="true">
                        <span class="page-link">@lang('pagination.previous')</span>
                    </li>
                @else
                    <li class="page-item">
                        <a class="page-link" href="{{ paginator.previous_page_url() }}" rel="prev">@lang('pagination.previous')</a>
                    </li>
                @endif

                {{-- Next Page Link --}}
                @if (paginator.has_more_pages())
                    <li class="page-item">
                        <a class="page-link" href="{{ paginator.next_page_url() }}" rel="next">@lang('pagination.next')</a>
                    </li>
                @else
                    <li class="page-item disabled" aria-disabled="true">
                        <span class="page-link">@lang('pagination.next')</span>
                    </li>
                @endif
            </ul>
        </div>

        <div class="d-none flex-sm-fill d-sm-flex align-items-sm-center justify-content-sm-between">
            <div class="small text-muted">
                {!! __('Showing') !!}
                <span class="fw-semibold">{{ paginator.first_item() }}</span>
                {!! __('to') !!}
                <span class="fw-semibold">{{ paginator.last_item() }}</span>
                {!! __('of') !!}
                <span class="fw-semibold">{{ paginator.total() }}</span>
                {!! __('results') !!}
            </div>

            <div>
                <ul class="pagination">
                    {{-- Previous Page Link --}}
                    @if (paginator.on_first_page())
                        <li class="page-item disabled" aria-disabled="true" aria-label="@lang('pagination.previous')">
                            <span class="page-link" aria-hidden="true">&lsaquo;</span>
                        </li>
                    @else
                        <li class="page-item">
                            <a class="page-link" href="{{ paginator.previous_page_url() }}" rel="prev" aria-label="@lang('pagination.previous')">&lsaquo;</a>
                        </li>
                    @endif

                    {{-- Pagination Elements --}}
                    @foreach (element in elements)
                        {{-- "Three Dots" Separator --}}
                        @if (element.is_gap())
                            <li class="page-item disabled" aria-disabled="true"><span class="page-link">...</span></li>
                        @endif

                        {{-- Array Of Links --}}
                        @if (!element.is_gap())
                            @foreach ((page, url) in element.pages())
                                @if (page == paginator.current_page())
                                    <li class="page-item active" aria-current="page"><span class="page-link">{{ page }}</span></li>
                                @else
                                    <li class="page-item"><a class="page-link" href="{{ url }}">{{ page }}</a></li>
                                @endif
                            @endforeach
                        @endif
                    @endforeach

                    {{-- Next Page Link --}}
                    @if (paginator.has_more_pages())
                        <li class="page-item">
                            <a class="page-link" href="{{ paginator.next_page_url() }}" rel="next" aria-label="@lang('pagination.next')">&rsaquo;</a>
                        </li>
                    @else
                        <li class="page-item disabled" aria-disabled="true" aria-label="@lang('pagination.next')">
                            <span class="page-link" aria-hidden="true">&rsaquo;</span>
                        </li>
                    @endif
                </ul>
            </div>
        </div>
    </nav>
@endif
