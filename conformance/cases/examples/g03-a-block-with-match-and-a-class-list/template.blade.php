@php
    $tone = match (true) {
        $score >= 80 => 'ok',
        $score >= 50 => 'warn',
        default => 'bad',
    };
    $classes = ['score', 'score-'.$tone];
    if ($highlight) {
        $classes[] = 'is-highlighted';
    }
@endphp
<b class="{{ implode(' ', $classes) }}">{{ $score }}</b>
