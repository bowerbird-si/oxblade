{{ json_encode([is_numeric($numeric), is_numeric($not_numeric), is_numeric('0xFF'), is_numeric(true), is_numeric(1.0), is_numeric('1e400')]) }}
{{ json_encode([is_array($keys), is_array(json_decode($object)), is_array(json_decode($object, true)), is_string($object), is_string(42), is_null(json_decode('oops'))]) }}
{{ json_encode([array_key_exists('08', $keys), array_key_exists(8, $keys), array_key_exists(0, $keys), array_key_exists('0', [null])]) }}
{{ json_encode(array_slice($keys, 1, -1)) }}
{{ json_encode(array_slice($keys, -2, null, true)) }}
{{ json_encode(array_slice($keys, 0, 0)) }}
{{ json_encode(array_fill(-2, 4, ['name' => 'Anne'])) }}
{{ json_encode(array_fill(0, 2, null)) }}
{{ json_encode(array_column($rows, 'name', 'id')) }}
{{ json_encode(array_column($rows, 'name')) }}
{{ json_encode(array_column(json_decode($object_rows), 'name')) }}
{{ json_encode(array_column($rows, null, 'id')) }}
{{ json_encode(array_column([[0 => 'zero', 1 => 'one']], false)) }}
{{ json_encode(array_column([['id' => PHP_INT_MAX, 'name' => 'max'], ['name' => 'skip']], 'name', 'id')) }}
{{ json_encode(json_decode($object)) }}
{{ json_encode(json_decode($object, true)) }}
{{ json_encode(json_decode($list_object, null, 2, JSON_OBJECT_AS_ARRAY)) }}
{{ json_encode(json_decode($object, false, 1)) }}
{{ json_encode(json_decode($big, null, 512, JSON_BIGINT_AS_STRING)) }}
{{ json_encode([preg_match($pattern, 'Été ÉTÉ'), preg_match($pattern, 'Été hiver'), preg_match('/^$/', ''), @preg_match('/[/', 'a')]) }}
{{ json_encode(boolval(json_decode($object_rows))) }}
