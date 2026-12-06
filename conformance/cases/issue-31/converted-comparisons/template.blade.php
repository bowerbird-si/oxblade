@foreach ($pairs as $pair)
    {{ $pair[0] <=> $pair[1] }} {{ $pair[0] < $pair[1] ? 'LT' : '-' }} {{ $pair[0] == $pair[1] ? 'EQ' : '-' }} {{ $pair[0] != $pair[1] ? 'NE' : '-' }}
@endforeach
