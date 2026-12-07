@php($r = data_get([['x' => [1]], ['x' => [2]]], ['*', 'x', '*']))@json($r)|{{ data_get([[9]], [0, 0], 5) }}|{{ data_get([], 'missing', 5) }}
