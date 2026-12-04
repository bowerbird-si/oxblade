@php
    $summary = number_format($missions).' '.Str::plural('mission', $missions).' from '.number_format($groups).' '.Str::plural('country', $groups);
@endphp
<p class="ui-page-sub">{{ $summary }}.</p>
