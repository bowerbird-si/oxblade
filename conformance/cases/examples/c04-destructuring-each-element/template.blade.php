@foreach ($tabs as [$label, $icon])
<a href="#{{ $icon }}">{{ $label }}</a>
@endforeach
