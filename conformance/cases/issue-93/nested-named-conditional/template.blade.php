@php $other = []; if (!isset($field['attributes']['autocomplete'])) { $field['attributes']['autocomplete'] = 'off'; } if (!isset($other['attributes']['autocomplete'])) { $other['attributes']['autocomplete'] = 'off'; } @endphp
@json($field)|@json($other)
