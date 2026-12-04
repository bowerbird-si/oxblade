<h1>{{ $name }}</h1>
<p title="{{ $name }}">{!! $bio !!}</p>
<p>{{ $missing ?? 'Unknown' }} · {{ $score }} · {{ $country?->name }}</p>
