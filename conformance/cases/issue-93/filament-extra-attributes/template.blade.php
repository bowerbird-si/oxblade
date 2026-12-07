@php
    $actionAttributes = $action->getExtraAttributes();
    $actionAttributes['aria-describedby'] = trim(($actionAttributes['aria-describedby'] ?? '') . ' ' . 'group result');
@endphp
{{ $actionAttributes['aria-describedby'] }}|{{ $action->getExtraAttributes()['aria-describedby'] }}
