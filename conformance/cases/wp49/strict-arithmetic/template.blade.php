<x-arithmetic />
<x-arithmetic :columns="3.0" />
@php($number = 2)
{{ $number === 2.0 ? 'same' : 'different' }}|{{ $number !== 2.0 ? 'different' : 'same' }}|{{ $number === 3 - 1 ? 'same' : 'different' }}
