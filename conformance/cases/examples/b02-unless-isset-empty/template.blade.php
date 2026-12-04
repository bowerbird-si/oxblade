@unless ($hidden)<p>Visible</p>@endunless
@isset($subtitle)<p>{{ $subtitle }}</p>@endisset
@empty($tags)<p>No tags yet</p>@endempty
