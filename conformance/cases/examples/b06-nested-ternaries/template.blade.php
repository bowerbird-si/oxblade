@foreach ($scores as $score)
<li>{{ $score }}: {{ $score >= 80 ? 'great' : ($score >= 60 ? 'good' : 'needs work') }}</li>
@endforeach
