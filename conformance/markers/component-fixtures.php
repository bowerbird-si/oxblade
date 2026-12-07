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
