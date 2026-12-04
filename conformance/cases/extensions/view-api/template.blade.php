@php
    echo View::exists('row') ? '<ok>' : '<missing>';
    echo View::first(['missing', 'row'], ['key' => 0, 'item' => 'first'])->render();
    echo View::renderWhen(true, 'row', ['key' => 1, 'item' => 'when']);
    echo View::renderUnless(false, 'row', ['key' => 2, 'item' => 'unless']);
    echo View::renderEach('row', ['each'], 'item');
    echo View::make('container')->nest('child', 'row', ['key' => 3, 'item' => 'nested'])->render();
    echo View::make('sections')->renderSections()['body'];
    echo Blade::render('<u>{{ $value }}</u>', ['value' => 'inline'], true);
    echo Blade::renderComponent(new \Illuminate\View\AnonymousComponent('components.pill', ['label' => 'component']));
@endphp
