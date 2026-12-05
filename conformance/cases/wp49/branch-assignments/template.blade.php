@php
$pick = 2;
if ($pick === 1) {
    $label = 'first';
    $count = 1;
} elseif ($pick === 2) {
    if (true) {
        $label = 'second';
    } else {
        $label = 'unused';
    }
    $count = 2;
} else {
    $label = 'last';
    $count = 3;
}
@endphp
{{ $label }}:{{ $count + 1 }}
@php
if ($selection === 'initial') {
    $selection = 'changed';
} else {
    $selection = 'unexpected';
}
@endphp
{{ $selection }}
