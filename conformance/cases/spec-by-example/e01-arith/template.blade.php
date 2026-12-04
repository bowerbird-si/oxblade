@foreach ($shares as $item)
<li>{{ $item[0] }}: {{ round($item[1] / $total * 100, 1) }}% · {{ $item[1] * 2 }} · {{ intdiv($item[1], 3) }} · {{ $item[1] % 3 }}</li>
@endforeach
<p>{{ 7 / 2 }} · {{ 6 / 2 }} · {{ 2 ** 10 }} · {{ 10 / 4 * 2 }} · {{ 0.1 + 0.2 }}</p>
