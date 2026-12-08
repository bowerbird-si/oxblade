@php
$a = [collect([])];
@endphp
@if($a[0])T @else F @endif|{{ $a[0] ? 'T' : 'F' }}|{{ $a[0] ?: 'F' }}|@empty($a[0])E @else NE @endempty
