@php
class Wp10Destination
{
    public function __construct(private string $name) {}
    public function title(string $suffix): string { return $this->name.$suffix; }
}
$destination = new Wp10Destination($destination['name']);
@endphp
{{ $destination->title('!') }}{{ $destination->title('?') }}