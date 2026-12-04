<p>{{ number_format($huge).'|'.number_format(-19449.5, -2) }}</p>
<p>{{ sprintf('%05.1f', 7.66).'|'.round(-2.5).'|'.(string)(0.1 + 0.2) }}</p>
<p>{{ json_encode(array_filter($keyed), JSON_UNESCAPED_UNICODE) }}</p>
<p>{{ json_encode(array_values(array_filter($keyed)), JSON_UNESCAPED_UNICODE) }}</p>
<p>{{ json_encode(['01' == 1, (bool) '0', (int) '12abc', (float) '2e-2x', (string) true]) }}</p>
