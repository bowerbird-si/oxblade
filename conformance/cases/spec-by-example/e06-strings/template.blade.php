<p>{{ Str::limit($title, 24) }} · {{ Str::of($slug)->replace('-', ' ')->title() }} · {{ ucfirst($word) }} · {{ strtoupper($code) }} · {{ sprintf('%05.1f', $score) }}</p>
<p>{{ \Illuminate\Support\Carbon::parse($published)->format('j M Y') }} · {{ \Illuminate\Support\Carbon::parse($published)->diffForHumans() }} · {{ now()->year }}</p>
