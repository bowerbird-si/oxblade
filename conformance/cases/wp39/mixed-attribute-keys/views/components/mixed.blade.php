<div {{ $attributes->class([4 => 'extra', 'active' => true])->style([9 => 'color: red', 'margin: 0' => true]) }}></div>
<div {{ $attributes->class($classes ?? ['fallback', 'active' => true]) }}></div>
<div {{ $attributes->merge([4 => 'x-cloak', 'class' => 'icon', -3 => 'hidden', '01' => 'named']) }}></div>
