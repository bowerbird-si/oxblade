@props(['enabled' => false, 'price' => 1.5])
[{{ $enabled ?? false }}][{{ $enabled ? 'on' : false }}][{{ $price ?: 0.5 }}]
