<ol>
@foreach ($cities as $city)
    <li @class(['first' => $loop->first, 'last' => $loop->last, 'even' => $loop->even])>{{ $loop->iteration }}/{{ $loop->count }} {{ $city }} ({{ $loop->remaining }} left)</li>
@endforeach
</ol>
