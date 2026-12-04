<section class="cards">
@forelse ($cities as $city)
    @php
        $score = round($city->score / 10, 1);
        $tone = $score >= 8 ? 'ok' : ($score >= 6 ? 'warn' : 'bad');
        $monthly = $city->costs['rent'] + $city->costs['food'] + $city->costs['coworking'];
    @endphp
    <article @class(['card', 'card-'.$tone, 'is-first' => $loop->first]) data-slug="{{ $city->slug }}">
        <header>
            <h3>{{ $loop->iteration }}. {{ $city->name }}, {{ $city->country }}</h3>
            @if ($city->badge)<span class="badge">{{ Str::upper($city->badge) }}</span>@endif
        </header>
        <p class="score">{{ number_format($score, 1) }} / 10 · {{ Str::plural('review', $city->reviews) }}: {{ number_format($city->reviews) }}</p>
        <ul class="costs">
            @foreach ($city->costs as $item => $price)
                <li>{{ Str::headline($item) }} <b>€{{ number_format($price) }}</b></li>
            @endforeach
        </ul>
        <p class="total">About €{{ number_format($monthly) }} a month ({{ round($monthly / $budget * 100) }}% of your budget)</p>
        @if (count($city->tags))
            <p class="tags">{{ implode(' · ', array_map('ucfirst', $city->tags)) }}</p>
        @endif
        <footer>Updated {{ \Illuminate\Support\Carbon::parse($city->updated_at)->diffForHumans() }}</footer>
    </article>
@empty
    <p>No cities match your filters.</p>
@endforelse
</section>
