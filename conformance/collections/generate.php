<?php

declare(strict_types=1);

// Oracle: PHP 8.5.12 and Laravel 13.39.0.
// php conformance/collections/generate.php /path/to/laravel/vendor/autoload.php > conformance/collections/laravel13.jsonl
require $argv[1] ?? __DIR__.'/../php/vendor/autoload.php';

use Illuminate\Support\Arr;
use Illuminate\Support\Collection;

function callback(string $name): Closure
{
    return match ($name) {
        'positive' => fn ($v) => $v > 0,
        'even' => fn ($v) => $v % 2 === 0,
        'key_b' => fn ($v, $k) => $k === 'b',
        'twice' => fn ($v) => $v * 2,
        'plus_index' => fn ($v, $k) => $v + $k,
        'pairs' => fn ($v, $k) => [$k => $v * 2],
        'parity_groups' => fn ($v) => [$v % 2 ? 'odd' : 'even' => $v],
        'around' => fn ($v) => [$v, -$v],
        'add' => fn ($a, $b) => $a + $b,
        'fold' => fn ($total, $v, $key) => $total.$key.$v,
        'spread_fold' => fn ($total, $count, $v) => [$total + $v, $count + 1],
        'same_bucket' => fn ($v, $key, $group) => $v === $group->last(),
        'descending' => fn ($a, $b) => $b <=> $a,
        'case_insensitive' => fn ($a, $b) => strcasecmp($a, $b),
        'size' => fn ($array) => count($array),
        'fallback' => fn () => 'fallback',
        'identity' => fn ($v) => $v,
        default => throw new LogicException("Unknown callback $name"),
    };
}

function cb(string $name): array
{
    return ['$callback' => $name];
}

function resolveArgument(mixed $arg): mixed
{
    if (! is_array($arg)) {
        return $arg;
    }

    return isset($arg['$callback']) ? callback($arg['$callback']) : array_map(resolveArgument(...), $arg);
}

function probe(string $surface, string $method, mixed $input, mixed ...$args): void
{
    $original = $args;
    $args = array_map(resolveArgument(...), $args);
    $laravel = match ($method) {
        'len' => 'count',
        'rev' => 'reverse',
        'where_by' => 'filter',
        'contains_key' => 'has',
        default => lcfirst(str_replace(' ', '', ucwords(str_replace('_', ' ', $method)))),
    };

    $receiver = $surface === 'method' ? new Collection($input) : $input;
    try {
        $expected = match ($surface) {
            'method' => $receiver->$laravel(...$args),
            'arr' => Arr::$laravel($receiver, ...$args),
            'collection' => Collection::$laravel(...$args),
        };
        if (($surface === 'arr' && in_array($method, ['set', 'forget', 'pull', 'push'], true))
            || ($surface === 'method' && in_array($method, ['pull', 'pop', 'shift', 'splice', 'offset_set', 'offset_unset', 'get_or_put'], true))) {
            $expected = $receiver;
        }
        $fixture = compact('surface', 'method', 'input') + ['args' => $original, 'expected' => $expected];
    } catch (Throwable $e) {
        // Only cases explicitly marked as error probes are allowed to fail.
        if (! in_array($method, ['sole', 'first_or_fail', 'combine', 'ensure', 'integer', 'sliding'], true)) {
            throw $e;
        }
        $fixture = compact('surface', 'method', 'input') + ['args' => $original, 'error' => $e::class];
    }

    echo json_encode($fixture, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION), "\n";
}

$list = [1, 2, 3, 4];
$map = ['b' => 2, 'a' => 1, 'c' => 3];
$cities = [
    ['id' => 'porto', 'geo' => ['country' => 'Portugal'], 'score' => 81],
    ['id' => 'lisbon', 'geo' => ['country' => 'Portugal'], 'score' => 84],
    ['id' => 'valencia', 'geo' => ['country' => 'Spain'], 'score' => 84],
];
$keyedCities = array_column($cities, null, 'id');
$livable = ['big' => ['score' => 9], 'small' => ['score' => 3], 'missing' => ['score' => null]];

$methods = [
    ['len', $list], ['len', []], ['is_empty', []], ['is_empty', $map], ['is_not_empty', $map],
    ['all', $map], ['collect', $list], ['to_base', $map], ['to_array', $cities], ['json_serialize', $cities],
    ['to_json', $map], ['to_pretty_json', $cities],
    ['filter', $map, cb('even')], ['reject', $map, cb('key_b')], ['reject', $map, 3],
    ['where', $keyedCities, 'geo.country', 'Portugal'], ['where', $keyedCities, 'score', '>=', 84],
    ['where_by', $map, cb('key_b')], ['where_strict', $keyedCities, 'score', 84],
    ['where_null', $livable, 'score'], ['where_not_null', $livable, 'score'],
    ['where_in', $keyedCities, 'score', [81]], ['where_in_strict', $keyedCities, 'score', [84]],
    ['where_not_in', $keyedCities, 'score', [84]], ['where_not_in_strict', $keyedCities, 'score', [81]],
    ['where_between', array_slice($livable, 0, 2), 'score', [3, 7]], ['where_not_between', array_slice($livable, 0, 2), 'score', [3, 7]],
    ['where_instance_of', $cities, stdClass::class],
    ['first_where', $cities, 'geo.country', 'Spain'], ['first_where', $cities, 'score', 81],
    ['first', $map], ['first', $list, cb('even')], ['first', [], null, cb('fallback')],
    ['last', $map], ['last', $list, cb('even')], ['last', [], null, 'fallback'],
    ['sole', [1]], ['sole', $map, cb('key_b')], ['sole', []], ['sole', $list],
    ['has_sole', $map, cb('key_b')], ['has_sole', $list, cb('even')],
    ['has_many', $list, cb('even')], ['has_many', $cities, 'score', '>', 81],
    ['first_or_fail', $cities, 'id', 'porto'], ['first_or_fail', []],
    ['contains', $list, 3], ['contains', $cities, 'geo.country', 'Japan'], ['contains_strict', $list, '2'],
    ['doesnt_contain', $list, 9], ['doesnt_contain_strict', $list, '2'], ['some', $map, cb('key_b')],
    ['contains_one_item', $map, cb('key_b')], ['contains_many_items', $list, cb('even')],
    ['every', [], cb('even')], ['every', $list, cb('positive')], ['every', $list, cb('even')],
    ['partition', $map, cb('even')], ['partition', $map, cb('key_b')],
    ['percentage', [1, 2, 3], cb('even'), 3], ['percentage', [], cb('even')],
    ['ensure', $list, ['int', 'float']], ['ensure', $list, 'string'],
    ['before', $map, 1], ['after', $map, 1], ['search', $map, 3], ['search', $list, cb('even')],
    ['diff', $map, [2]], ['diff_using', ['a' => 'Hi', 'b' => 'yes'], ['HI'], cb('case_insensitive')],
    ['diff_assoc', $map, ['a' => 1, 'c' => 9]], ['diff_keys', $map, ['b' => null]],
    ['diff_assoc_using', $map, ['B' => 2], cb('case_insensitive')], ['diff_keys_using', $map, ['B' => 0], cb('case_insensitive')],
    ['intersect', $map, [3, 2]], ['intersect_using', ['a' => 'Hi', 'b' => 'yes'], ['HI'], cb('case_insensitive')],
    ['intersect_assoc', $map, ['a' => 1, 'b' => 3]], ['intersect_by_keys', $map, ['b' => false, 'a' => null]],
    ['intersect_assoc_using', $map, ['B' => 2, 'a' => 2], cb('case_insensitive')],
    ['map', $map, cb('twice')], ['map', $list, cb('plus_index')], ['transform', $map, cb('twice')],
    ['map_spread', [[2, 5], [1, 3]], cb('add')], ['map_with_keys', $map, cb('pairs')],
    ['map_to_dictionary', $list, cb('parity_groups')], ['map_to_groups', $list, cb('parity_groups')],
    ['flat_map', $list, cb('around')], ['pluck', $cities, 'geo.country'], ['pluck', $cities, 'score', 'id'],
    ['key_by', $cities, 'id'], ['group_by', $cities, 'geo.country'], ['group_by', $keyedCities, 'geo.country', true],
    ['group_by', $cities, ['geo.country', 'id']], ['count_by', $cities, 'geo.country'],
    ['keys', $map], ['values', $map], ['flip', ['one' => 'x', 'two' => 'x', 'three' => 'z']],
    ['select', $keyedCities, ['score', 'absent', 'id']],
    ['sum', []], ['sum', $list], ['sum', $cities, 'score'], ['sum', $list, cb('plus_index')], ['sum', [0.5, 1.0]],
    ['avg', array_slice($cities, 0, 2), 'score'], ['average', [null, 1, 2]], ['avg', []],
    ['min', $cities, 'score'], ['max', $cities, 'score'], ['max', ['b', 'a', 'c']], ['min', []],
    ['median', $list], ['median', [1, 7, 9]], ['median', [null]], ['mode', [null, 2, 1, 2, 1, 7]],
    ['reduce', $list, cb('add'), 10], ['reduce', [], cb('identity'), 'seed'],
    ['reduce_with_keys', $map, cb('fold'), ''], ['reduce_spread', $list, cb('spread_fold'), 0, 0],
    ['pipe', $map, cb('size')], ['pipe_through', $map, [cb('size'), cb('twice')]], ['when', $map, true, cb('size')], ['when', $map, false, cb('fallback')],
    ['unless', $map, false, cb('size')], ['unless', $map, true, cb('size'), cb('fallback')],
    ['when_empty', [], cb('fallback')], ['when_not_empty', $map, cb('size')],
    ['unless_empty', $map, cb('size')], ['unless_not_empty', [], cb('fallback')],
    ['join', ['a', 'b', 'c'], ', ', ' and '], ['join', ['a', 'b'], '|'], ['join', [], ','],
    ['rev', $map], ['sort', $map], ['sort', $map, cb('descending')], ['sort_desc', $map],
    ['sort_by', $keyedCities, 'score'], ['sort_by_desc', $keyedCities, 'score'],
    ['sort_by', $keyedCities, [['score', 'desc'], ['id', 'asc']]],
    ['sort_keys', $map], ['sort_keys_desc', $map], ['sort_keys_using', $map, cb('descending')],
    ['unique', ['a' => 3, 'b' => 1, 'c' => 1, 'd' => 3]], ['unique_strict', [3, '3', 3.0]],
    ['duplicates', ['a' => 'red', 'b' => 'red', 'c' => 'blue']],
    ['duplicates_strict', ['a' => 3, 'b' => '3', 'c' => 3]],
    ['chunk', $map, 2], ['chunk', $map, 2, false], ['chunk', $map, 0],
    ['chunk_while', ['a' => 1, 'b' => 1, 'c' => 0], cb('same_bucket')],
    ['chunk_by', $keyedCities, 'geo.country'], ['split', $map, 2], ['split_in', $map, 2],
    ['sliding', $map], ['sliding', $map, 2, 2], ['sliding', $map, 0], ['sliding', [], 4],
    ['take', $map, -2], ['take', $list, 2], ['take_until', $list, 3], ['take_while', $list, cb('positive')],
    ['skip', $map, -2], ['skip_until', $map, 1], ['skip_while', $map, cb('even')], ['slice', $map, -3, -1],
    ['slice', $list, 8], ['for_page', $map, 2, 1], ['nth', $list, 2, 1],
    ['flatten', [[1, [2]], 3]], ['flatten', [[1, [2]], 3], 1], ['collapse', [[1, 2], 'ignore', [3]]],
    ['collapse_with_keys', [['a' => 1, 'b' => 2], ['b' => 3, 'c' => 4]]],
    ['dot', ['user' => ['name' => 'Ada', 'roles' => ['dev', 'lead']]]],
    ['undot', ['a.first' => 1, 'a.second' => 2]], ['zip', $list, [5, 6], [7, 8, 9]],
    ['cross_join', ['a', 'b'], [1, 2], ['x']], ['cross_join', ['a'], []],
    ['prepend', $map, 10, 'first'], ['push', $list, 5, 6], ['unshift', $list, 0, -1], ['add', $list, 5],
    ['put', $map, 'a', 9], ['forget', $map, ['a', 'b']], ['concat', $list, $map],
    ['merge', $map, ['b' => 9, 'd' => 10]], ['merge', $list, [5, 6]],
    ['merge_recursive', ['a' => ['v' => 1]], ['a' => ['v' => 2, 'w' => 3]]],
    ['replace', $list, [9]], ['replace_recursive', ['a' => ['v' => 1, 'w' => 2]], ['a' => ['v' => 3]]],
    ['union', $map, ['b' => 0, 'd' => 4]], ['combine', ['a', 'b'], [1, 2]], ['combine', ['a'], []],
    ['multiply', $list, 2], ['multiply', $list, 0], ['pad', $list, -5, 0],
    ['get_or_put', $map, 'a', 9], ['get_or_put', $map, 'd', 9],
    ['pull', $map, 'a'], ['pop', $map], ['shift', $map], ['splice', $map, 1, 1],
    ['offset_get', $map, 'a'], ['offset_exists', ['a' => null], 'a'],
    ['offset_set', $map, 'a', 8], ['offset_unset', $map, 'a'],
    ['get', $map, 'a'], ['get', $map, 'missing', cb('fallback')], ['value', $cities, 'geo.country'],
    ['contains_key', $map, 'a'], ['offset_exists', $map, 'a'],
    ['has', $map, ['a', 'b']], ['has', $map, []], ['has_any', $map, ['z', 'a']], ['only', $map, ['a', 'c']], ['except', $map, ['a']],
];

$arrays = [
    ['accessible', $map], ['arrayable', 'text'], ['wrap', 'text'], ['wrap', null], ['from', $cities],
    ['add', ['a' => ['b' => null]], 'a.b', 8], ['add', ['a' => 8], 'a', 0],
    ['array', $cities, 0], ['boolean', ['t' => false], 't'], ['float', ['n' => 2.5], 'n'],
    ['integer', $map, 'a'], ['integer', ['a' => '1'], 'a'], ['string', $cities, '0.id'],
    ['string', $map, 'missing', 'default'], ['exists', ['a' => null], 'a'], ['has_all', $map, ['a', 'b']],
    ['get', ['a' => ['b' => 2], 'a.b' => 1], 'a.b'], ['get', ['a' => ['b' => 2]], 'a.b'],
    ['get', $cities, '2.geo.country'], ['get', null, 'a', cb('fallback')],
    ['is_assoc', $map], ['is_list', $list], ['is_list', []], ['divide', $map],
    ['only_values', $map, [1, 2]], ['except_values', $map, [2]], ['prepend_keys_with', $map, 'id_'],
    ['sort', $keyedCities, 'score'], ['sort_desc', $keyedCities, 'score'],
    ['sort_recursive', ['z' => [3, 1], 'a' => ['v' => 3, 'b' => 2]]],
    ['sort_recursive_desc', ['a' => [3, 1], 'z' => ['b' => 2, 'v' => 3]]],
    ['forget', ['a' => ['b' => 1, 'c' => 2]], 'a.b'], ['except', ['a' => ['b' => 1, 'c' => 2]], 'a.b'], ['pull', ['a' => ['b' => 1, 'c' => 2]], 'a.b'],
    ['set', ['a' => ['b' => 1]], 'a.b', 9], ['push', ['a' => [1]], 'a', 2, 3], ['push', [1, 2], null, 3],
    ['dot', ['x' => ['y' => 1]], 'pre.'], ['where', $map, cb('even')], ['where_not_null', ['a' => null, 'b' => false]],
    ['to_css_classes', 'foo'], ['to_css_classes', ['wide' => false, 'round' => true]],
    ['to_css_styles', ['display: block' => true, 'color: red;' => true]],
    ['collapse', [[1, 2], [3]]], ['cross_join', ['a', 'b'], [1, 2]],
    ['every', $list, cb('positive')], ['some', $map, cb('even')], ['first', $map], ['last', $map],
    ['flatten', [[1, [2]], 3]], ['has', ['a' => ['b' => 1]], 'a.b'], ['has_any', $map, ['z', 'a']],
    ['join', ['a', 'b'], ', ', ''], ['key_by', $cities, 'id'],
    ['map', $map, cb('twice')], ['map_spread', [[2, 5], [1, 3]], cb('add')], ['map_with_keys', $map, cb('pairs')],
    ['only', $map, ['a']], ['partition', $map, cb('even')], ['pluck', $cities, 'score'],
    ['prepend', $map, 0, 'start'], ['reject', $map, cb('even')], ['select', $keyedCities, ['score', 'id']],
    ['sole', [1]], ['take', $map, -2], ['undot', ['a.b' => 1]],
    ['query', ['q' => 'a b', 'f' => ['city' => 'México', 'page' => 2], 'active' => true, 'ignored' => null]],
];

foreach ($methods as $fixture) {
    probe('method', ...$fixture);
}

foreach ($arrays as $fixture) {
    probe('arr', ...$fixture);
}

foreach ([
    ['make', null, [1, 2]], ['make', null], ['wrap', null, 'city'], ['unwrap', null, ['a' => 1]],
    ['empty', null], ['times', null, 4, cb('twice')], ['times', null, 0],
    ['range', null, 2, 6, 2], ['range', null, 6, 2, 2], ['from_json', null, '{"city":"Lisbon"}'],
] as $fixture) {
    probe('collection', ...$fixture);
}
