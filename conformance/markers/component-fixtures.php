<?php

// The fixture is shared by the mounted app and the non-executing compiler.
// Laravel still reflects the real constructor to partition data and attributes.
final class Wp66ClassProbe extends Illuminate\View\Component
{
    public function __construct(public string $title = '', public string $fooBar = '')
    {
    }

    public function render()
    {
        return view('components.wp66-class-view');
    }
}

class_alias(Wp66ClassProbe::class, 'App\\View\\Components\\Wp66Class');


// Keep the path seeds identical in the mounted and compile-only oracles.
function wp66RegisterComponentViews(
    Illuminate\View\Compilers\BladeCompiler $blade,
    Illuminate\View\Factory $views,
): void {
    $root = __DIR__.'/component-views';
    $views->addLocation($root);
    $views->addExtension('blade.html', 'blade');
    $views->addNamespace('wp66-package', $root.'/package@if');
    $blade->anonymousComponentNamespace('widgets@if', 'ui');
    $blade->anonymousComponentNamespace('widgets@endif', 'ending');
    $blade->anonymousComponentPath($root.'/paths@if');
    $blade->anonymousComponentPath($root.'/paths@endif', 'wp66-path');
    $blade->anonymousComponentPath($root.'/paths@endif-second', 'wp66-path');
}
