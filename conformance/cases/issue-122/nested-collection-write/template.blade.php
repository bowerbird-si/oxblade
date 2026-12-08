@php
$inner = collect(['k' => 1]);
$outer = collect(['sub' => $inner]);
$outer['sub']['k'] = 9;
@endphp
{{ $inner['k'] }}|{{ $outer['sub']['k'] }}
