@props(['columns' => 3])
@for($index = 0; $index < 3; $index++)
    {{ $index }}@if($index === $columns - 1) last @endif
@endfor
