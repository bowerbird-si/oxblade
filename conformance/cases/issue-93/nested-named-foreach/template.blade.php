@php
    $seen = '';
    foreach ($details as $key => $detail) {
        $seen = $seen.($details[0]['class'] ?? 'none').'|';
        $details[$key]['element'] = $detail['element'] ?? 'span';
        $details[$key]['class'] = $detail['class'] ?? 'text-reset';
    }
@endphp
@json($details)|{{ $seen }}
