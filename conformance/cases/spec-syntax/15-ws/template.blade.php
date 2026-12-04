A
{{-- c --}}
B
    {{-- c2 --}}
C
@php $x = 1; @endphp
D
@php
    $y = 2;
@endphp
E {{ $x }}
F {{ $y }}
G
<x-ui.pill>P</x-ui.pill>
H
    <x-ui.pill>
        Q
    </x-ui.pill>
I
@include("inline-pill", ["slot" => "inc"])
J
@if(true)K @endif L
@verbatim{{ raw }}@endverbatim
M