@php
class Wp10Ink
{
    public function __construct(public string $value) {}
}
class Wp10Icon extends \Illuminate\View\Component
{
    public function __construct(public int $size, private Wp10Ink $ink) {}

    public function withAttributes(array $attributes)
    {
        $attributes['data-ink'] = $this->ink->value;
        return parent::withAttributes($attributes);
    }

    public function render(): Closure
    {
        return function (array $data): string {
            return '<svg width="'.$this->size.'" '.$this->attributes.'>'.$data['slot'].'</svg>';
        };
    }
}
app()->instance(Wp10Ink::class, new Wp10Ink('navy'));
class_alias(Wp10Icon::class, 'OxbladeWp10\\Wp10Icon');
\Illuminate\Support\Facades\Blade::component('OxbladeWp10\\Wp10Icon', 'wp10-icon');
@endphp
@include('example')