@props(['count' => 2, 'labels' => ['<Default>', 'Next']])
@for ($i = 0; $i < (int) $count; $i++)
    [{{ $labels[$i] ?? 'Missing' }}]
@endfor
