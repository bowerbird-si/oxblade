<ul>
    @include('demo-row', ['label' => 'Rent', 'value' => $rent])
    @includeIf('missing-partial', ['label' => 'x'])
    @includeWhen($showFood, 'demo-row', ['label' => 'Food', 'value' => 320])
    @includeUnless($showFood, 'demo-row', ['label' => 'Food', 'value' => 'hidden'])
    @includeFirst(['missing-row', 'demo-row'], ['label' => 'Coworking', 'value' => 150])
    @each('demo-item', $tags, 'item', 'demo-empty')
</ul>
