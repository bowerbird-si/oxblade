@php
$chunks = collect([1, 2])->chunk(1);
$first = $chunks->first();
@endphp
@if($first)T @else F @endif|{{ 'c=' . $first }}
