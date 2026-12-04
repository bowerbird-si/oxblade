@php
    $summary = number_format($hosted).' '.Str::plural('mission', $hosted).' from '.number_format($groups).' '.Str::plural('country', $groups);
    if ($responsible > 0) {
        $summary .= ', plus '.number_format($responsible).' covering '.$country.' from abroad';
    }
@endphp
<p>{{ $summary }}.</p>
