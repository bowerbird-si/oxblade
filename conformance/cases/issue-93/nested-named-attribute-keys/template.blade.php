@php
    $field = ['attributes' => [2 => 'ignore', 'title' => 'Name'], 'object' => json_decode('{"2":"object"}')];
    $field['attributes']['class'] = $field['attributes']['class'] ?? 'form-control';
@endphp
@foreach($field['attributes'] as $key => $value)
    @if(is_string($key)){{ $key }}="{{ $value }}"@endif
@endforeach
@foreach($field['object'] as $key => $value)
    @if(is_string($key)){{ $key }}="{{ $value }}"@endif
@endforeach
