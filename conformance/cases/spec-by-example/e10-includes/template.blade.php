<ul>
    @include('demo-row', ['label' => 'Rent', 'value' => $rent])
    @includeWhen($show_food, 'demo-row', ['label' => 'Food', 'value' => 320])
    @includeFirst(['missing-row', 'demo-row'], ['label' => 'Coworking', 'value' => 150])
    @each('demo-item', $tags, 'item', 'demo-empty')
    @each('demo-item', [], 'item', 'demo-empty')
</ul>
