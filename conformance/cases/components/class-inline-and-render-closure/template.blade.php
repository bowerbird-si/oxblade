@php
class Wp10Inline extends \Illuminate\View\Component
{
    protected $except = ['secret'];

    public function __construct(public string $label, public ?string $secret = null) {}

    public function labelText(): string
    {
        return strtoupper($this->label);
    }

    public function shouldRender(): bool
    {
        return $this->secret !== 'skip';
    }

    public function render(): string
    {
        return "<i>{{ \$labelText() }}:{{ \$secret ?? 'hidden' }}:{{ \$slot }}</i>";
    }
}
class Wp10Closure extends \Illuminate\View\Component
{
    public function __construct(public string $label) {}

    public function render(): Closure
    {
        return fn (array $data): string => '<b>'.e($this->label).':'.$data['slot'].'</b>';
    }
}
class_alias(Wp10Inline::class, 'OxbladeWp10\\Wp10Inline');
\Illuminate\Support\Facades\Blade::component('OxbladeWp10\\Wp10Inline', 'wp10-inline');
class_alias(Wp10Closure::class, 'OxbladeWp10\\Wp10Closure');
\Illuminate\Support\Facades\Blade::component('OxbladeWp10\\Wp10Closure', 'wp10-closure');
@endphp
@include('example')