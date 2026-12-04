<p>Showing {{ $cities->firstItem() }} to {{ $cities->lastItem() }} of {{ $cities->total() }}</p>
@foreach ($cities as $city)<a href="{{ route('cities.show', ['portugal', $city['slug']]) }}">{{ $city['name'] }}</a>@endforeach
@if ($cities->hasPages()){{ $cities->onEachSide(1)->links() }}@endif
