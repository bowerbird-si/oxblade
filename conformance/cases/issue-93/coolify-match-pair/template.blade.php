@foreach(['running', 'success', 'failed', 'waiting'] as $latest)
    @php
        [$label, $tone] = match ($latest) {
            'running' => ['In progress', 'warning'],
            'success' => ['Success', 'success'],
            'failed' => ['Failed', 'error'],
            default => [$latest === 'waiting' ? 'Waiting' : 'Disabled', 'neutral'],
        };
    @endphp
    {{ $label }}:{{ $tone }}|
@endforeach
