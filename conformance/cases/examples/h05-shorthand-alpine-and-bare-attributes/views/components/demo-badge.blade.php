@props(['count' => 0, 'pill' => false])
<span {{ $attributes->class(['badge', 'badge-pill' => $pill]) }}>{{ $count }}</span>
