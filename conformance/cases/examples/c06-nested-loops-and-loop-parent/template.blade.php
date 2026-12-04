@foreach ($regions as $region => $cities)
<h4>{{ $loop->iteration }}. {{ $region }}</h4>
@foreach ($cities as $city)
<p>{{ $loop->parent->iteration }}.{{ $loop->iteration }} {{ $city }} (depth {{ $loop->depth }})</p>
@endforeach
@endforeach
