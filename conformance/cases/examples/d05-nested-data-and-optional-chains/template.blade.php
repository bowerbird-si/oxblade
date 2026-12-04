<p>{{ $city->country->name }} · {{ $city->mayor?->name ?? 'No mayor listed' }} · {{ $city->stats['population'] ?? 'unknown' }} · {{ $city->tags[0] ?? 'untagged' }}</p>
