<p>{{ implode(', ', array_map(fn ($c) => strtoupper($c), $codes)) }}</p>
<p>{{ collect($prices)->map(fn ($p, $item) => $item.': '.$p)->implode(' / ') }}</p>
