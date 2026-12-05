@php
$payload = match ('ready') {
    'ready' => ['class' => 'success'],
    default => ['class' => 'muted'],
};
$state = match (true) { false => [], true => ['selected' => [1, 2]], default => ['selected' => false] };
@endphp
{{ $payload['class'] }}
@json($state)
