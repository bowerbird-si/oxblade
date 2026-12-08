@php
$a = [collect([])];
@endphp
<div @class(['on' => $a[0], 'off' => false]) @style(['color: red' => $a[0]])></div>
