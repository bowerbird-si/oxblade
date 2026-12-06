@php
    $grouped = collect(['a' => 1, 'b' => 2]);
    $services = collect(['a', 'skip'])->filter(fn ($name) => $name !== 'skip')->values()->all();
    foreach ($grouped->keys() as $name) {
        if (! in_array($name, $services, true)) {
            $services[] = $name;
        }
    }
@endphp
@json($services)
