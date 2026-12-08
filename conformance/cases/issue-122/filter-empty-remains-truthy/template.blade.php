@php
$a = [collect([0, '', false])->filter()];
@endphp
@if($a[0])T @else F @endif|{{ $a[0] }}
