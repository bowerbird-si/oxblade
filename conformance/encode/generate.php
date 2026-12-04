<?php

// Run with PHP 8.5. Pass an alternate Laravel 13 vendor/autoload.php as argv[1].
require $argv[1] ?? '/home/ruttydm/.t3/worktrees/nomad/t3-beb08db0-4a85a18ed7f5fec1/vendor/autoload.php';

use Illuminate\Contracts\Support\CanBeEscapedWhenCastToString;
use Illuminate\Support\HtmlString;
use Illuminate\Support\Js;
use Illuminate\View\AppendableAttributeValue;
use Illuminate\View\Compilers\BladeCompiler;
use Illuminate\View\ComponentAttributeBag;

ini_set('serialize_precision', '-1');
ini_set('precision', '14');

final readonly class FixtureStringable implements Stringable
{
    public function __construct(private string $value) {}

    public function __toString(): string
    {
        return $this->value;
    }
}

final class FixtureEscapable implements Stringable, CanBeEscapedWhenCastToString
{
    private bool $escape = false;

    public function __construct(private readonly string $value) {}

    public function escapeWhenCastingToString($escape = true): static
    {
        $this->escape = $escape;
        return $this;
    }

    public function fixture(): array
    {
        return [$this->value, $this->escape];
    }

    public function __toString(): string
    {
        return $this->escape ? e($this->value) : $this->value;
    }
}

function entries(array $values): array
{
    $result = [];
    foreach ($values as $key => $value) {
        $result[] = [preg_match('//u', (string) $key) === 1 ? $key : tag($key), tag($value)];
    }
    return $result;
}

function tag(mixed $value): mixed
{
    return match (true) {
        is_float($value) => ['float' => bin2hex(pack('E', $value))],
        is_string($value) && preg_match('//u', $value) !== 1 => ['bytes' => bin2hex($value)],
        $value instanceof FixtureEscapable => ['escapable' => $value->fixture()],
        $value instanceof HtmlString => ['html' => (string) $value],
        $value instanceof FixtureStringable => ['stringable' => (string) $value],
        $value instanceof AppendableAttributeValue => ['prepended' => tag($value->value)],
        is_array($value) => ['array' => entries($value)],
        is_object($value) => ['object' => entries((array) $value)],
        default => $value,
    };
}

function fixture(string $name, mixed $value, ?array $flags = null, ?int $depth = null, ?array $encodedInput = null): array
{
    $options = 0;
    foreach ($flags ?? [] as $flag) {
        $options |= constant('JSON_'.strtoupper($flag));
    }
    $blade = JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT;
    $result = static function (Closure $encode): array {
        try {
            $output = $encode();
            return $output === false ? ['error' => json_last_error_msg()] : ['output' => $output];
        } catch (JsonException $error) {
            return ['error' => $error->getMessage()];
        }
    };
    return [
        'name' => $name, 'value' => $encodedInput ?? tag($value), 'flags' => $flags, 'depth' => $depth,
        'json' => $result(fn () => json_encode($value, $flags === null ? $blade : $options, $depth ?? 512)),
        'js' => $result(fn () => (string) Js::from($value, $options, $depth ?? 512)),
    ];
}

function writeFixture(string $name, array $cases): void
{
    $lines = array_map(fn ($case) => json_encode($case, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), $cases);
    file_put_contents(__DIR__.'/'.$name.'.jsonl', implode("\n", $lines)."\n");
    printf("%s %d\n", $name, count($cases));
}

$hostile = "</script> <b> & ' \" / \\ \0\x01\x08\x0c\n\t\r";
$unicode = "São 東京 💼 \u{2028}\u{2029}";
$malformed = ["\x80", "\xc0\xaf", "\xed\xa0\x80", "\xe0\x80\x80", "\xf4\x90\x80\x80", "\xf5\x80\x80\x80", "A\xe2\x82Z", "\xc2\xc2\x80", "\xf0\x80\x80Z", "\xe2\x82", "\xef\xbf\xbd\xff", "4\xff2"];
$entities = [];
foreach (get_html_translation_table(HTML_ENTITIES, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8') as $entity) {
    if (! str_starts_with($entity, '&#')) {
        $entities[] = substr($entity, 1, -1);
    }
}
sort($entities, SORT_STRING);
file_put_contents(__DIR__.'/../../crates/oxblade/src/encode/html4-entities.txt', implode("\n", $entities)."\n");
$escapeInputs = [
    '', $hostile, $unicode, ...$malformed,
    '&apos; &AMP; &NewLine; &unknown; &amp &lt &quoT; &; &&amp; &abc&amp;',
    '&#0; &#1; &#x80; &#xD800; &#xFFFF; &#1114111; &#1114112; &#x110000; &#x10FFFF;',
    '&#X41; &#x; &#; &#000000000000000000000065; &#x000000000041; &#+1; &#+x41; &#x+41;',
    '&#4294967296; &#18446744073709551616; &#xFFFFFFFFFFFFFFFF; &#١; &#-1; &# 42;',
    ...array_map(fn ($entity) => "&$entity;", $entities),
];
$escapeCases = [];
foreach ($escapeInputs as $input) {
    foreach ([true, false] as $double) {
        $escapeCases[] = ['hex' => bin2hex($input), 'double' => $double, 'output' => e($input, $double)];
    }
}
writeFixture('escape', $escapeCases);

$values = [
    'null' => null, 'true' => true, 'false' => false, 'integer' => -5,
    'minimum integer' => PHP_INT_MIN, 'maximum integer' => PHP_INT_MAX,
    'hostile' => $hostile, 'unicode' => $unicode, 'empty string' => '',
    'empty array' => [], 'empty object' => (object) [],
    'ordered list' => [0 => 'first', 1 => 'second'],
    'array with gaps' => [0 => 'a', 2 => 'b', -1 => 'negative', '05' => 'string'],
    'reversed integer keys' => [1 => 'b', 0 => 'a'],
    'object with integer keys' => (object) [0 => 'a', 1 => 'b'],
    'object with empty key' => (object) ['' => null],
    'array with nul key' => ["\0foo" => true],
    'object with hidden key' => (object) ["\0foo" => true],
    'nested' => [$hostile => [$hostile, $unicode, [0 => 7.0, 3 => []]], $unicode => (object) ['a' => -0.0, 'b' => '/']],
    'float sum' => 0.1 + 0.2, 'big float' => 1e25, 'negative zero' => -0.0, 'whole float' => 7.0,
    'numeric strings' => [
        '00', '0', '-0', '1e-9999', '+7', ' 42'.chr(11), '7.', '9223372036854775808', '-9223372036854775808',
        '-9223372036854775809', '0xFF', '0123', '0b1', '1_000', '1e309', ' 2. ', ' -.0 ', '2,5',
        "5\0", "7\x0c", '1e2', '3.00', '1e+', '7 2', 'NaN', 'Inf', '∞', '١', '1e1.2',
    ],
];
$flags = [
    'hex_tag', 'hex_amp', 'hex_apos', 'hex_quot', 'force_object', 'numeric_check', 'pretty_print',
    'unescaped_slashes', 'unescaped_unicode', 'partial_output_on_error', 'preserve_zero_fraction',
    'unescaped_line_terminators', 'invalid_utf8_ignore', 'invalid_utf8_substitute', 'throw_on_error',
];
$optionSets = [
    null, [], ...array_map(fn ($flag) => [$flag], $flags),
    ['unescaped_line_terminators', 'unescaped_unicode'],
    ['numeric_check', 'preserve_zero_fraction'],
    ['pretty_print', 'unescaped_unicode', 'unescaped_slashes', 'preserve_zero_fraction'],
    ['invalid_utf8_ignore', 'invalid_utf8_substitute'],
    ['partial_output_on_error', 'throw_on_error'],
];
$encodeCases = [];
foreach ($values as $name => $value) {
    foreach ($optionSets as $options) {
        $encodeCases[] = fixture($name, $value, $options);
    }
}
foreach (['1', '12', '123', '+123.0', '1e25', "  0123\n", '-0', '1e309'] as $value) {
    $encodeCases[] = fixture('numeric top-level string', $value, ['numeric_check']);
}
foreach ($malformed as $value) {
    foreach ([null, ['invalid_utf8_ignore'], ['invalid_utf8_substitute'], ['invalid_utf8_ignore', 'invalid_utf8_substitute'], ['throw_on_error'], ['partial_output_on_error']] as $options) {
        $encodeCases[] = fixture('invalid UTF-8 string', $value, $options);
        $encodeCases[] = fixture('invalid UTF-8 key', [$value => 1], $options);
    }
}
foreach ([INF, -INF, NAN, [INF, NAN]] as $value) {
    foreach ([null, ['throw_on_error'], ['partial_output_on_error'], ['throw_on_error', 'partial_output_on_error']] as $options) {
        $encodeCases[] = fixture('non-finite', $value, $options);
    }
}
$recursiveArray = [];
$recursiveArray[] = &$recursiveArray;
$recursiveObject = new stdClass();
$recursiveObject->self = $recursiveObject;
foreach ([null, ['partial_output_on_error'], ['throw_on_error']] as $options) {
    $encodeCases[] = fixture('recursive array', $recursiveArray, $options, encodedInput: ['recursive' => 'array']);
    $encodeCases[] = fixture('recursive object', $recursiveObject, $options, encodedInput: ['recursive' => 'object']);
}
foreach ([-1, 0, 1, 2, 3] as $depth) {
    foreach ([null, [], [[]], (object) [], (object) ['a' => [[]]]] as $value) {
        $encodeCases[] = fixture('depth', $value, null, $depth);
        $encodeCases[] = fixture('partial depth', $value, ['partial_output_on_error'], $depth);
    }
}
$deep = [];
for ($i = 0; $i < 512; $i++) {
    $deep = [$deep];
}
// The test builds this value by depth, keeping the fixture below serde's parser limit.
$encodeCases[] = fixture('default depth exceeded', $deep, encodedInput: ['nested_depth' => 513]);
$encodeCases[] = fixture('default depth boundary', $deep[0], encodedInput: ['nested_depth' => 512]);
foreach ([1305042802958505.25, -613355929887935.25, 96593292805106.625, 72561959147724176.0, 1e-3, 1e-4, 1e-5, 1e-6, 1e15, 1e16, 1e17, 1e18, PHP_FLOAT_MIN, PHP_FLOAT_MAX, 5e-324, 1e-300, -1e-17] as $value) {
    $encodeCases[] = fixture('float boundary', $value);
    $encodeCases[] = fixture('float boundary with fraction', $value, ['preserve_zero_fraction']);
}
$floatSamples = (int) (getenv('OXBLADE_FLOAT_SAMPLES') ?: 300);
for ($index = 0; $index < $floatSamples; $index++) {
    $bits = substr(hash('sha256', "oxblade float $index", true), 0, 8);
    $value = unpack('E', $bits)[1];
    if (is_finite($value)) {
        $encodeCases[] = fixture('sampled float '.$index, $value);
    }
}
writeFixture('json-js', $encodeCases);

function snapshot(ComponentAttributeBag $bag): array
{
    try {
        $html = ['output' => $bag->toHtml()];
    } catch (TypeError) {
        $html = ['error' => 'array'];
    }
    return ['raw' => entries($bag->all()), 'html' => $html];
}

$bagCases = [];
function bagCase(array $input, string $op, mixed $args, Closure $run): void
{
    global $bagCases;
    try {
        $result = $run(new ComponentAttributeBag($input));
        $expected = $result instanceof ComponentAttributeBag ? snapshot($result) : tag($result);
    } catch (TypeError) {
        $expected = ['error' => 'array'];
    }
    $bagCases[] = ['input' => entries($input), 'op' => $op, 'args' => $args, 'expected' => $expected];
}

$input = [
    'deferred' => null, 'id' => ' button ', 'class' => 'b', 'style' => 'width: 1px;;;', 'wire:click' => true,
    'x-data' => true, ':class' => '"active"', 'disabled' => true, 'checked' => false,
    'data-value' => "&amp; <test> '", 'empty' => '', 'zero' => '0', 'visibleHeading' => true,
    'visible-heading' => 'yes', 'aria-label' => "\0\t A\u{00a0} \t\r\n", 'form-feed' => "\x0cX\x0c",
];
$defaults = [
    'type' => 'button', 'style' => "background: url('image');;", 'class' => 'a b', 'id' => '&new',
    'data-value' => new AppendableAttributeValue("<'&>"), 'data-new' => 'x " y', 'data-number' => 7.0,
    'data-obj' => new FixtureStringable("<b>&"), 'data-html' => new HtmlString("<i>x</i>"),
    'required' => true, 'data-number2' => 9, 'data-number3' => 0.1 + 0.2,
];
bagCase($input, 'bag', null, fn ($bag) => $bag);
bagCase([], 'bag', null, fn ($bag) => $bag);
foreach ([true, false] as $escape) {
    foreach ([$defaults, [], ['class' => 'b', 'style' => 'width: 1px'], ['visibleHeading' => false],
        ['new' => new AppendableAttributeValue('<&>'), 'class' => new AppendableAttributeValue('b')],
        ['class' => [], 'style' => null], ['class' => '0', 'style' => '0'], ['style' => false],
        ['style' => 0], ['class' => new HtmlString('0')], [5 => 'five', 99 => 'ninety-nine'],
    ] as $values) {
        bagCase($input, 'merge', [$escape, entries($values)], fn ($bag) => $bag->merge($values, $escape));
    }
}
foreach (['b', 'd d', '', null, ['on', 'on' => true, 'off' => false], ['a' => false], ['a', 'b' => true, 'c' => true], ['<class>' => true], ['0', '0e1' => 'abc'], [';']] as $css) {
    $testEntries = [];
    foreach ((array) $css as $key => $value) {
        $testEntries[] = is_numeric($key) ? [(string) $value] : [$key, (bool) $value];
    }
    bagCase($input, 'class', $testEntries, fn ($bag) => $bag->class($css));
    bagCase($input, 'style', $testEntries, fn ($bag) => $bag->style($css));
}
foreach ([
    'only' => 'only', 'except' => 'except', 'all_for' => 'all',
    'where_starts_with' => 'whereStartsWith', 'where_doesnt_start_with' => 'whereDoesntStartWith',
    'that_start_with' => 'thatStartWith', 'only_props' => 'onlyProps', 'except_props' => 'exceptProps',
    'has' => 'has', 'has_any' => 'hasAny', 'missing' => 'missing',
] as $op => $method) {
    foreach ([[], [''], ['wire:', '', ':'], ['id', 'class'], ['zero', 'id', 'deferred'], ['missing', 'id'], ['deferred'], ['visibleHeading', 'x-data'], ['style', 'style']] as $keys) {
        bagCase($input, $op, $keys, fn ($bag) => $bag->$method($keys));
    }
}
foreach (['data.nested.key', 'data.nested', 'data.key', 'data.missing', 'data'] as $key) {
    $nested = ['data' => ['nested' => ['key' => null]], 'data.key' => 'exact literal'];
    bagCase($nested, 'has', [$key], fn ($bag) => $bag->has($key));
    bagCase($nested, 'except', [$key], fn ($bag) => $bag->except($key));
    bagCase($nested, 'get', $key, fn ($bag) => $bag->get($key, fn () => 'fallback'));
}
foreach (['id', 'checked', 'deferred', 'missing', 'data-value'] as $key) {
    bagCase($input, 'get', $key, fn ($bag) => $bag->get($key, fn () => 'fallback'));
    bagCase($input, 'offset_exists', $key, fn ($bag) => isset($bag[$key]));
    bagCase($input, 'offset_get', $key, fn ($bag) => $bag[$key]);
    bagCase($input, 'index_mutation', $key, function ($bag) use ($key) {
        $bag[$key] = "&NEW";
        unset($bag['disabled']);
        return $bag;
    });
}
foreach ([[], $input, ['false' => false, 'null' => null], ['id' => ''], ['id' => false], ['id' => 'ok'], ['id' => []]] as $values) {
    bagCase($values, 'first', null, fn ($bag) => $bag->first(fn () => 'fallback'));
    bagCase($values, 'is_empty', null, fn ($bag) => $bag->isEmpty());
    bagCase($values, 'is_not_empty', null, fn ($bag) => $bag->isNotEmpty());
}
bagCase($input, 'all', null, fn ($bag) => $bag->all());
bagCase($input, 'get_attributes', null, fn ($bag) => $bag->getAttributes());
bagCase($input, 'iterator', null, fn ($bag) => iterator_to_array($bag));
bagCase($input, 'json_serialize', null, fn ($bag) => $bag->jsonSerialize());
foreach ([$input, [], [0 => 'first', 1 => 'second'], $defaults] as $values) {
    bagCase($values, 'json_bytes', null, fn ($bag) => json_encode($bag, flags: JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT));
}
bagCase($input, 'to_array', null, fn ($bag) => $bag->toArray());
bagCase($input, 'invoke', entries($defaults), fn ($bag) => (string) $bag($defaults));
bagCase($input, 'filter', null, fn ($bag) => $bag->filter(fn ($v, $k) => is_string($v) && str_contains($k, '-')));
bagCase($input, 'extract_prop_names', ['URL', 'some URL', 'x-ÄB', 'datAThing', 'name_value', ' a'], fn ($bag) => $bag->extractPropNames(['URL', 'some URL', 'x-ÄB', 'datAThing' => null, 'name_value', ' a']));
bagCase($input, 'prepends', "<&", fn ($bag) => $bag->prepends("<&"));
foreach ([true, false] as $condition) {
    foreach (['when', 'unless'] as $method) {
        foreach ([true, false] as $otherwise) {
            bagCase($input, $method, [$condition, $otherwise], fn ($bag) => $bag->$method(
                $condition,
                fn ($bag, $condition) => $bag->only([$condition ? 'id' : 'class']),
                $otherwise ? fn ($bag) => $bag->only('style') : null
            ));
        }
        bagCase($input, $method.'_null', $condition, fn ($bag) => $bag->$method($condition, fn () => null));
        bagCase($input, $method.'_scalar', $condition, fn ($bag) => $bag->$method($condition, fn () => 'selected'));
    }
}
foreach ([
    'quoted' => "Ada & Co \" <x> ' ", 'entity' => '&amp;', 'HTML' => new HtmlString('<strong>good</strong>'),
    'escapable' => new FixtureEscapable('<strong>good</strong>'),
    'stringable' => new FixtureStringable('<strong>good</strong>'), 'integer' => 123, 'float' => 1e25,
    'bool' => true, 'false' => false, 'null' => null, 'array' => ['a' => 1],
] as $name => $value) {
    bagCase([], 'bound', [$name, tag($value)], fn ($bag) => new ComponentAttributeBag([$name => BladeCompiler::sanitizeComponentAttribute($value)]));
}
bagCase([], 'literal', "x &amp; <b> ' \"", fn ($bag) => new ComponentAttributeBag(['literal' => "x &amp; <b> ' \""]));
bagCase([], 'literal_echo', $hostile, fn ($bag) => new ComponentAttributeBag(['title' => 'before '.e($hostile).' after']));
bagCase([], 'bare', null, fn ($bag) => new ComponentAttributeBag(['required' => true, 'wire:model' => true, 'x-data' => true]));
bagCase($input, 'forward', entries($defaults), fn ($bag) => new ComponentAttributeBag([...$defaults, 'attributes' => $bag]));
bagCase($input, 'set_attributes', entries($defaults), function ($bag) use ($defaults) {
    $bag->setAttributes($defaults);
    return $bag;
});
foreach ([
    ['style' => false, 'class' => false], ['style' => null, 'class' => null], ['style' => '', 'class' => '0'],
    ['style' => true, 'class' => true], ['style' => ';', 'class' => new FixtureStringable('')],
    ['style' => 1.0, 'class' => new FixtureStringable('0')],
    ['style' => new HtmlString('color:red'), 'class' => '😀'],
    [2 => 'two', 1 => 'one', 'style' => ';;'],
] as $values) {
    foreach ([[], ['class' => 'first ', 'style' => ' a: b;;'], ['class' => new FixtureStringable('0')], [2 => 'default'], ['class' => '0', 'style' => '0']] as $defaultValues) {
        bagCase($values, 'merge', [false, entries($defaultValues)], fn ($bag) => $bag->merge($defaultValues, false));
    }
}
writeFixture('attributes', $bagCases);
