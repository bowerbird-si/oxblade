@php
$a = [collect([]), collect(['k' => 'v'])];
@endphp
{{ $a[0] }}|{{ 'x=' . $a[0] }}|{{ $a[1] ?? 'none' }}|{{ (string) $a[1] }}
