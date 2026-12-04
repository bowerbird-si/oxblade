@props(['active' => false])
<button @class(['tab', 'is-active' => $active]) role="tab">{{ $slot }}</button>
