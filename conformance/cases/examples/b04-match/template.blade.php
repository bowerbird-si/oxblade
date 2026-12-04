@foreach ($tones as $tone)
<span class="{{ match ($tone) { 'ok' => 'green', 'warn', 'bad' => 'red', default => 'grey' } }}">{{ $tone }}</span>
@endforeach
