@php
    $rhs = ['slot' => [[3 => 4]]];
    ['slot' => [$a]] = $rhs;
@endphp
@foreach($a as $k => $v)
    {{ $k === 3 ? 'Y' : 'N' }}:{{ $v }}
@endforeach
