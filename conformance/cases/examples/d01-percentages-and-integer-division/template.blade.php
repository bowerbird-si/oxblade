@foreach ($answers as $label => $votes)
<li>{{ $label }}: {{ round($votes / $total * 100) }}% ({{ intdiv($votes, 10) }} tens, {{ $votes % 10 }} left)</li>
@endforeach
