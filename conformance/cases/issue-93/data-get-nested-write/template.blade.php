@php $a = data_get(['v' => [['x' => 1]]], 'v'); $a[0]['x'] = 7; @endphp
{{ $a[0]['x'] }}