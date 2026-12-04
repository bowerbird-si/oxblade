<p>{{ number_format($n) }} {{ Str::plural('mission', $n) }} · {{ number_format($price, 2) }} · {{ number_format(2.675, 2) }} · {{ number_format(1.005, 2) }}</p>
<p>{{ Str::limit($text, 20) }} · {{ round($score * 10) / 10 }}</p>
