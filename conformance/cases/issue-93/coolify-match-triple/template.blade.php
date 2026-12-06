@foreach(['gh', 'tea', 'lab'] as $kind)
    @php
        [$provider, $group, $href] = match ($kind) {
            'gh' => ['GitHub', 'team-a', '/github'],
            'tea' => ['Gitea', 'team-b', '/gitea'],
            default => ['GitLab', 'team-c', '/gitlab'],
        };
    @endphp
    {{ $provider }}:{{ $group }}:{{ $href }}|
@endforeach
