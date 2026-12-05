{{ json_encode([pow('2', 10), pow(2, -3), pow(2, 63), pow(-2, 63), pow(-1, 9007199254740993)], 1024) }}
{{ json_encode(array_merge([9 => 'a', 'name' => 'first'], [3 => 'b', 'name' => 'last', '03' => 'kept'])) }}
{{ json_encode(array_unique([1, '1', false, null, '01', 1.0], SORT_STRING)) }}
{{ json_encode(array_unique(['a', 'a', 'b'])) }}
{{ json_encode([array_search(0, ['0', 'x']), array_search(0, ['0', 'x'], true), array_search('01', ['name' => 1]), array_search(0, ['x']), array_search(['a' => 1, 'b' => 2], [['b' => 2, 'a' => 1]], true), array_search(['a' => 1, 'b' => 2], [['b' => 2, 'a' => 1]])]) }}
