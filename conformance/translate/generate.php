<?php

declare(strict_types=1);

// php8.4 conformance/translate/generate.php [--check]
// Uses the Laravel version pinned in conformance/php/composer.lock.
//
// Proves oxblade's translator against Laravel's own Translator and MessageSelector:
//
// 1. Writes the translation files under lang/, one directory per set, as oxblade reads them:
//    `<locale>.json` and `<locale>/<group>.json`.
// 2. Gives Laravel the same lines as PHP files in a temporary directory: the same `<locale>.json`
//    and `<locale>/<group>.php` files returning the decoded JSON.
// 3. Records what Laravel returns in translator.jsonl (Translator::get, choice, has and
//    hasForLocale on each set; sets.json names the locale and fallback of a set) and in
//    selector.jsonl (MessageSelector::choose, for every locale its plural table lists).
//
// Edit the input sets in this script, then regenerate with PHP 8.4.

use Illuminate\Filesystem\Filesystem;
use Illuminate\Foundation\Application;
use Illuminate\Support\Str;
use Illuminate\Translation\FileLoader;
use Illuminate\Translation\MessageSelector;
use Illuminate\Translation\Translator;

if ($argc > 2 || ($argc === 2 && $argv[1] !== '--check')) {
    fwrite(STDERR, "Usage: php8.4 conformance/translate/generate.php [--check]\n");
    exit(2);
}
if (PHP_VERSION_ID < 80400) {
    fwrite(STDERR, "PHP 8.4 or newer is required. Regenerate with PHP 8.4.\n");
    exit(2);
}

$check = $argc === 2;
$autoload = __DIR__.'/../php/vendor/autoload.php';
if (! is_file($autoload)) {
    fwrite(STDERR, "Install the oracle dependencies with composer install --working-dir=conformance/php.\n");
    exit(2);
}
require $autoload;

mb_internal_encoding('UTF-8');
ini_set('precision', '14');
ini_set('serialize_precision', '-1');
// Laravel turns every diagnostic into an exception while rendering: one ends the oracle.
set_error_handler(static function (int $number, string $message, string $file, int $line): bool {
    throw new ErrorException($message, 0, $number, $file, $line);
});

const JSON_FLAGS = JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION | JSON_THROW_ON_ERROR;

function fixture_json(mixed $value): string
{
    return json_encode($value, JSON_FLAGS | JSON_PRETTY_PRINT)."\n";
}

function write_fixture(string $path, string $contents): void
{
    if (! is_dir($directory = dirname($path))) {
        mkdir($directory, 0777, true);
    }
    file_put_contents($path, $contents);
}

/** Laravel's group file for one of oxblade's JSON group files: the same lines as a PHP array. */
function php_group(string $json): string
{
    return "<?php\n\nreturn ".var_export(json_decode($json, true, 512, JSON_THROW_ON_ERROR), true).";\n";
}

/** Keep replacement keys and insertion order, including when all keys are sequential integers. */
function replace_values(array $replace): object
{
    return (object) array_map(fn ($value) => (string) $value, $replace);
}

$forms = 'a|b|c|d|e|f|g';
$sets = [
    // An application in English and Dutch, with a French and a Russian group.
    'app' => [
        'locale' => 'en',
        'fallback' => 'en',
        'files' => [
            'en.json' => [
                'Welcome back, :name' => 'Welcome back, :name',
                'messages.welcome' => 'JSON messages.welcome :name',
                'messages.array' => 'JSON messages.array',
                'empty' => '', 'zero' => '0', 'number' => 5, 'real' => 1.5, 'whole' => 5.0, 'yes' => true, 'no' => false,
                'nothing' => null, 'list' => [], 'object' => (object) [], 'table' => ['a' => 1], 'same' => 'same',
                'big' => 9223372036854775808, 'small' => 1e-7,
                'Hello :name|Hi :name' => 'Hello :count :name|Hi :count :name',
                'apples' => '{0} no apples|{1} one apple|[2,*] :count apples',
                'Ünïcödé :Name' => 'Ünïcödé :Name',
                ':name' => ':Name/:NAME/:name',
            ],
            'en/messages.json' => [
                'welcome' => 'Hello :name',
                'farewell' => 'Goodbye :name, :Name, :NAME',
                'only_en' => 'English',
                'count' => 7, 'flag' => true, 'none' => [], 'table' => ['a' => 'x'],
                'nested' => ['deep' => ['key' => 'Deep :name']],
                'a.b' => 'literal a.b',
                'a' => ['b' => 'nested a.b'],
                'list' => ['zero', 'one'],
                'apples' => '{0} none|{1} one|[2,*] :count many',
                'plain' => 'apple|apples',
                'spaced' => "{0}  none \t| {1}\n one |[2,*]  many ",
                'counts' => ':count :Count :COUNT',
                'pipe' => $forms,
                '' => 'empty key',
            ],
            'en/list.json' => ['zero', 'one', ['nested' => 'x']],
            'nl/messages.json' => [
                'welcome' => 'Hallo :name',
                'apples' => '{0} geen appel|{1} één appel|[2,*] :count appels',
                'plain' => 'appel|appels',
                'pipe' => $forms,
            ],
            'nl/auth/passwords.json' => ['reset' => 'Reset :name'],
            'fr/messages.json' => ['welcome' => 'Bonjour :name', 'item' => '{0} aucun|{1} élément|[2,*] éléments', 'pipe' => $forms],
            'ru/messages.json' => [
                'apples' => '{0} нет|{1} яблоко|[2,*] :count яблок',
                'pears' => 'нет|груша|груш',
                'pipe' => $forms,
            ],
            'de.json' => ['messages.welcome' => 'DE JSON :name'],
            // Package translations are loaded by namespace only, never as a locale.
            'vendor/pkg/en/messages.json' => ['welcome' => 'Package'],
            'vendor/pkg/en.json' => ['Welcome back, :name' => 'Package'],
        ],
    ],
    // A Dutch application with an English fallback: JSON files never fall back, groups do.
    'fallback' => [
        'locale' => 'nl',
        'fallback' => 'en',
        'files' => [
            'en.json' => ['Only English' => 'English JSON', 'messages.welcome' => 'EN JSON :name'],
            'nl/messages.json' => ['welcome' => 'Hallo :name', 'only_nl' => 'Nederlands :name', 'plain' => 'appel|appels'],
            'en/messages.json' => ['welcome' => 'Hello :name', 'english' => 'English', 'plums' => 'one|many'],
            'fr.json' => ['messages.welcome' => 'FR JSON'],
            'fr/messages.json' => ['item' => '{0} aucun|{1} élément|[2,*] éléments'],
            'ru/messages.json' => ['pears' => 'нет|груша|груш'],
        ],
    ],
    'nofallback' => [
        'locale' => 'en',
        'files' => [
            'en.json' => ['Welcome' => 'Welcome JSON'],
            'en/messages.json' => ['welcome' => 'Hello :name', 'plain' => 'one|many', 'many' => $forms],
        ],
    ],
    // A locale file that is an array: PHP reaches its elements by their numeric keys.
    'list' => [
        'locale' => 'list',
        'files' => ['list.json' => ['zero', 'one']],
    ],
    // Lines for the placeholders.
    'replace' => [
        'locale' => 'en',
        'fallback' => 'en',
        'files' => [
            'en/lines.json' => [
                'name' => 'x :name', 'ucfirst' => 'x :Name', 'upper' => 'x :NAME', 'all' => 'x :name :Name :NAME',
                'collide' => 'x :Name :name', 'suffix' => 'x :namey', 'na' => 'x :na', 'chain' => ':name', 'n' => 'x :n',
                'count' => 'x :count', 'twice' => ':name :name', 'one' => ':1', 'eacute' => 'é :name', 'colon' => 'a: :name',
                'ab' => 'x :ab', 'a' => 'x :a', 'abc' => 'x :abc', 'namename' => 'x :name:name', 'blocks' => '<name>inner</name> :name',
                'newline' => "x :name\n", 'emoji' => 'x :name', 'dots' => '::', 'empty' => ':x', 'zero' => ':x',
                'unicode' => 'x :Name :NAME', 'sweep' => ':Name :NAME', 'sharp-s' => 'x :Ssname :SSNAME :ßname',
                'count-count' => 'x :Count :count :COUNT', 'upper-only' => 'x :NAME', 'colons' => 'a:b:c', 'nul' => "x\0:name",
            ],
        ],
    ],
];

$filesystem = new Filesystem;
$fixtures = [];
$temp = sys_get_temp_dir().'/oxblade-translate-'.bin2hex(random_bytes(6));
$records = ['translator' => [], 'selector' => []];
$selector = new MessageSelector;
$translators = [];

try {
    mkdir($temp, 0777, true);
    foreach ($sets as $name => $set) {
        $directory = "$temp/$name";
        mkdir($directory, 0777, true);
        foreach ($set['files'] as $file => $lines) {
            $json = fixture_json($lines);
            $fixtures["lang/$name/$file"] = $json;
            if (str_contains($file, '/')) {
                write_fixture("$directory/".substr($file, 0, -5).'.php', php_group($json));
            } else {
                write_fixture("$directory/$file", $json);
            }
        }
        $translator = new Translator(new FileLoader(new Filesystem, $directory), $set['locale']);
        if (isset($set['fallback'])) {
            $translator->setFallback($set['fallback']);
        }
        $translators[$name] = $translator;
    }

    $get = function (string $set, string $key, array $replace = [], ?string $locale = null) use (&$records, $translators): void {
        $line = $translators[$set]->get($key, $replace, $locale);
        // A JSON file may hold a number or `true`: Laravel returns it, and a template prints it as PHP does.
        if (is_int($line) || is_float($line) || $line === true) {
            $line = (string) $line;
        }
        if (! is_string($line)) {
            throw new LogicException("get($key) in $set returns an array, which a template cannot print.");
        }
        $records['translator'][] = ['set' => $set, 'op' => 'get', 'key' => $key]
            + ($replace === [] ? [] : ['replace' => replace_values($replace)])
            + ['locale' => $locale, 'expected' => $line];
    };
    $choice = function (string $set, string $key, int|float $number, array $replace = [], ?string $locale = null) use (&$records, $translators): void {
        $records['translator'][] = ['set' => $set, 'op' => 'choice', 'key' => $key]
            + ($replace === [] ? [] : ['replace' => replace_values($replace)])
            + ['number' => $number, 'locale' => $locale, 'expected' => $translators[$set]->choice($key, $number, $replace, $locale)];
    };
    $has = function (string $set, string $key, ?string $locale = null, bool $fallback = true) use (&$records, $translators): void {
        $records['translator'][] = ['set' => $set, 'op' => $fallback ? 'has' : 'has_for_locale', 'key' => $key, 'locale' => $locale, 'expected' => $translators[$set]->has($key, $locale, $fallback)];
    };
    $select = function (string $line, int|float $number, string $locale) use (&$records, $selector): void {
        $records['selector'][] = [
            'line' => $line,
            'number' => is_float($number) && ! is_finite($number) ? (string) $number : $number,
            'locale' => $locale,
            'expected' => $selector->choose($line, $number, $locale),
        ];
    };

    // ── Translator::get: groups, the JSON file, the fallback, and keys that find nothing ────────
    $ana = ['name' => 'Ana'];
    foreach ([
        ['messages.welcome', $ana], ['messages.welcome', $ana, 'nl'], ['messages.welcome', $ana, 'fr'], ['messages.welcome', $ana, 'de'],
        ['messages.welcome', [], 'nl'], ['messages.welcome', [], 'NL'], ['messages.welcome', [], 'nl '], ['messages.welcome', [], 'ru'],
        ['messages.welcome', ['name' => 'X'], ''], ['messages.welcome', ['name' => 'X'], '0'], ['messages.welcome', ['name' => 'X'], ' nl'],
        ['messages.farewell', ['name' => 'ana']], ['messages.farewell', ['Name' => 'bob']], ['messages.farewell', ['NAME' => 'x']],
        ['messages.farewell', ['name' => 'bob', 'NAME' => 'x']], ['messages.farewell', ['name' => 'ana', 'Name' => 'Bob']],
        ['messages.farewell', ['name' => 'ßabc']], ['messages.farewell', ['name' => 'Straße ﬁ ŉđ ǆe']],
        ['messages.only_en', [], 'nl'], ['messages.only_en', [], 'fr'], ['messages.only_en', [], 'de'],
        ['messages.nested.deep.key', ['name' => 'Bo']], ['messages.nested.deep.key', [], 'nl'],
        ['messages.a.b'], ['messages.a.b', [], 'nl'], ['messages.list.0'], ['messages.list.1'], ['messages.list.01'], ['messages.list.-1'], ['messages.list.2'], ['messages.list.0.x'],
        ['list.0'], ['list.1'], ['list.01'], ['list.2.nested'], ['list.3'], ['list.0', [], 'nl'],
        ['messages.count'], ['messages.flag'], ['messages.none'], ['messages.count', ['x' => 'y']],
        ['messages.pipe'], ['messages.spaced'], ['messages.counts'], ['messages.plain'], ['messages.plain', [], 'nl'],
        ['messages.'], ['messages..welcome'], ['messages.welcome.'], ['.welcome'], ['MESSAGES.welcome'], ['Messages.WELCOME'], ['messages .welcome'],
        ['messages.welcome '], [' messages.welcome'], ['en/messages.welcome'], ['../messages.welcome'], ["mes\\sages.welcome"], ["messages\0welcome"],
        [''], ['.'], ['..'], ['...'], ['*.*'], ['*::messages.welcome', $ana], ['*::*.welcome'], ['*.messages.welcome'], ['*.welcome'], ['*.empty'], ['*.nothing'],
        ['ns::messages.welcome'], ['*::ns::messages.welcome'], ['messages.welcome::x'], ['a::b::c.d'], ["\0"], [':name', ['name' => 'x']], ['welcome'], ['vendor'],
        ['auth/passwords.reset', ['name' => 'Bo']], ['auth/passwords.reset', [], 'nl'], ['auth/passwords.reset', [], 'fr'], ['auth/passwords.missing'],
        ['pkg/en/messages.welcome'], ['pkg/en.messages.welcome'],
        // The JSON file of the requested locale.
        ['Welcome back, :name', $ana], ['Welcome back, :name', ['name' => 'ßabc', 'Name' => 'Bob']], ['Welcome back, :name', [], 'nl'], ['Welcome back, :name', [], 'fr'],
        ['missing :name', ['name' => 'ana']], ['Missing, :Name', ['name' => 'ana']], ['missing', ['name' => 'x', 'Name' => 'y']], [' :name', ['name' => 'x']],
        ['empty'], ['empty', ['x' => 'y']], ['empty', [], 'nl'], ['zero'], ['number'], ['number', ['x' => 'y']], ['real'], ['real', ['x' => 'y']], ['whole'],
        ['yes'], ['yes', ['x' => 'y']], ['no'], ['nothing'], ['nothing', [], 'nl'], ['list'], ['object'], ['table', [], 'nl'], ['same'],
        ['big'], ['big', ['x' => 'y']], ['small'],
        ['Hello :name|Hi :name', ['name' => 'x']], ['apples', ['x' => 'y']], ['Ünïcödé :Name', ['name' => 'jörg']], [':name', ['name' => 'ana']], [':name', ['name' => 'ana'], 'nl'],
        ['messages.array'], ['messages.array', [], 'nl'],
    ] as $case) {
        $get('app', ...$case);
    }

    // ── Translator::has and hasForLocale ───────────────────────────────────────────────────────
    foreach ([
        ['messages.welcome'], ['messages.welcome', 'nl'], ['messages.welcome', 'fr'], ['messages.welcome', 'de'], ['messages.welcome', 'ru'],
        ['messages.only_en', 'nl'], ['messages.only_en', 'fr'], ['messages.farewell'], ['messages.nested.deep.key'], ['messages.a.b'], ['messages.list.0'], ['messages.list.01'],
        ['messages.count'], ['messages.flag'], ['messages.none'], ['messages.table'], ['messages.pipe'], ['messages.spaced'],
        ['messages.'], ['messages..welcome'], ['MESSAGES.welcome'], ['en/messages.welcome'], ['../messages.welcome'], ["messages\0welcome"],
        [''], ['.'], ['..'], ['*.*'], ['*::messages.welcome'], ['*.messages.welcome'], ['*.welcome'], ['*.empty'], ['*.nothing'],
        ['ns::messages.welcome'], ["\0"], ['welcome'], ['messages'], ['list.0'], ['list.2'], ['list.3'], ['list'],
        ['auth/passwords.reset'], ['auth/passwords', 'nl'], ['auth/passwords', 'fr'], ['auth/passwords.missing'], ['auth/passwords.missing', 'nl'],
        ['Welcome back, :name'], ['Welcome back, :name', 'nl'], ['Welcome back, :name', 'fr'], ['missing :name'],
        ['empty'], ['zero'], ['number'], ['real'], ['whole'], ['yes'], ['no'], ['nothing'], ['list'], ['object'], ['table'], ['same'], ['big'], ['small'], ['apples'],
        ['messages.array'],
    ] as $case) {
        $has('app', $case[0], $case[1] ?? null);
    }
    foreach ([['messages.welcome', 'nl'], ['messages.welcome', 'fr'], ['messages.only_en', 'nl'], ['messages.table', 'nl'], ['messages', 'nl'], ['empty'], ['empty', 'nl'], ['nothing'], ['same'], ['list'], ['apples', 'nl'], ['apples', 'fr'], ['Welcome back, :name', 'nl'], ['messages.welcome', 'de']] as $case) {
        $has('app', $case[0], $case[1] ?? null, false);
    }

    // ── Translator::choice: the conditions first, then the rule of the locale that holds the key ─
    foreach ([0, 1, 2, 3, 5, 14, 1.0, 2.5, -1, -3, 21] as $number) {
        foreach ([null, 'nl', 'fr', 'ru', 'de'] as $locale) {
            $choice('app', 'messages.apples', $number, [], $locale);
            $choice('app', 'messages.plain', $number, [], $locale);
        }
        $choice('app', 'apples', $number);
    }
    foreach ([0, 1, 2, 3, 5] as $number) {
        $choice('app', 'messages.spaced', $number);
        $choice('app', 'messages.pipe', $number, [], 'ar');
    }
    foreach ([3, 1, 0, 2.5, -2, 1e15, 1e-7, 0.1 + 0.2, 123456789.123456789, 100.0, 7.0, 9007199254740993] as $number) {
        $choice('app', 'messages.counts', $number);
    }
    foreach ([['count', 'X'], ['Count', 'X'], ['COUNT', 'X'], ['count', 'X', 'Count', 'Y'], ['other', 'X', 'count', 'Y']] as $replace) {
        $choice('app', 'messages.counts', 3, $replace);
    }
    $choice('app', 'messages.farewell', 1, ['name' => 'ana']);
    $choice('app', 'messages.farewell', 2, ['name' => 'ana', 'count' => 'two']);
    $choice('app', 'messages.welcome', 2, ['name' => 'ana']);
    $choice('app', 'Welcome back, :name|Hi :name', 2, ['name' => 'ana']);
    $choice('app', 'Welcome back, :name|Hi :name', 1, ['name' => 'ana']);
    $choice('app', 'messages.a.b', 1);
    $choice('app', 'auth/passwords.reset', 5, ['name' => 'Bo']);
    foreach ([1, 2, 3] as $number) {
        $choice('app', 'missing key|{1} second|[2,*] third', $number);
    }
    $choice('app', 'missing key|{1} second|[2,*] third', 3, ['count' => 5]);
    $choice('app', 'missing key|{1} second|[2,*] third', 2, [], 'ru');
    $choice('app', 'no key :count|{1} other|[2,*] many :count', 21, [], 'ru');
    $choice('app', 'messages.missing|other', 21, [], 'ru');
    $choice('app', 'messages.missing|other', 21, [], 'nl');
    foreach (['empty', 'number', 'nothing', 'same', 'vendor', 'ns::messages.welcome'] as $key) {
        $choice('app', $key, 1);
    }
    $choice('app', '', 1);
    $choice('app', '', 21, [], 'ru');
    $choice('app', 'messages.pipe', 100, [], 'ar');
    $choice('app', 'messages.pipe', 2, ['count' => 'X'], 'ru');
    $choice('app', 'messages.pipe', 21.5, [], 'ru');

    // ── The fallback set: JSON files do not fall back, and `choice` pluralizes by the locale that holds the key ──
    foreach ([
        ['Only English', [], null], ['Only English', [], 'en'], ['Only English', [], 'fr'],
        ['messages.welcome', [], null], ['messages.welcome', $ana, null], ['messages.welcome', $ana, 'en'], ['messages.welcome', [], 'fr'],
        ['messages.english', [], null], ['messages.english', [], 'fr'], ['messages.only_nl', [], null], ['messages.only_nl', [], 'en'],
        ['missing :name', ['name' => 'x'], null], ['missing :name', ['name' => 'x'], 'en'],
    ] as [$key, $replace, $locale]) {
        $get('fallback', $key, $replace, $locale);
        $has('fallback', $key, $locale);
    }
    foreach ([['messages.welcome', 'fr'], ['messages.welcome', 'en'], ['messages.english', 'fr'], ['messages.only_nl', 'en'], ['Only English', null], ['messages.welcome', null]] as [$key, $locale]) {
        $has('fallback', $key, $locale, false);
    }
    foreach ([[1, null], [2, null], [21, null], [1, 'en'], [21, 'en'], [21, 'fr'], [21, 'ru'], [21, 'de'], [1, 'ru'], [2, 'ru']] as [$number, $locale]) {
        $choice('fallback', 'messages.plums', $number, [], $locale);
    }
    foreach ([[1, null], [21, null], [21, 'fr'], [21, 'ru'], [21, 'en'], [2, 'fr'], [0, 'fr']] as [$number, $locale]) {
        $choice('fallback', 'fr.item', $number, [], $locale);
    }
    foreach ([[21, 'ru'], [2, 'ru'], [5, 'ru'], [21, null], [21, 'en'], [21, 'fr']] as [$number, $locale]) {
        $choice('fallback', 'messages.pears', $number, [], $locale);
    }
    foreach ([[0, null], [1, null], [2, null], [1, 'en'], [2, 'en']] as [$number, $locale]) {
        $choice('fallback', 'messages.plain', $number, [], $locale);
    }

    // ── No fallback locale ────────────────────────────────────────────────────────────────────
    foreach ([['Welcome', [], null], ['Welcome', [], 'fr'], ['messages.welcome', [], null], ['messages.welcome', [], 'fr'], ['missing', [], null], ['Welcome', [], '0']] as [$key, $replace, $locale]) {
        $get('nofallback', $key, $replace, $locale);
        $has('nofallback', $key, $locale);
    }
    foreach ([[1, null], [21, null], [21, 'ru'], [5, 'ru'], [1, 'fr'], [100, 'ar'], [21, 'ar']] as [$number, $locale]) {
        $choice('nofallback', 'messages.many', $number, [], $locale);
    }
    foreach ([[1, null], [21, null], [21, 'ru']] as [$number, $locale]) {
        $choice('nofallback', 'messages.plain', $number, [], $locale);
        $choice('nofallback', 'missing|plural', $number, [], $locale);
    }

    // ── A locale file that is an array ────────────────────────────────────────────────────────
    foreach (['0', '1', '00', '01', '-1', '2', '0.0', 'x'] as $key) {
        $get('list', $key);
        $has('list', $key);
    }
    $get('list', '0', [], 'en');

    // ── Placeholders ─────────────────────────────────────────────────────────────────────────
    foreach ([
        ['lines.name', ['name' => 'ana']], ['lines.ucfirst', ['name' => 'ana']], ['lines.upper', ['name' => 'ana']], ['lines.all', ['name' => 'ana']],
        ['lines.all', ['Name' => 'Bob']], ['lines.upper', ['Name' => 'Bob']], ['lines.collide', ['name' => 'ana', 'Name' => 'Bob']], ['lines.collide', ['Name' => 'Bob', 'name' => 'ana']],
        ['lines.collide', ['name' => 'bob', 'NAME' => 'x']], ['lines.suffix', ['name' => 'ana']], ['lines.na', ['name' => 'ana', 'na' => 'NA']], ['lines.na', ['na' => 'ana', 'name' => 'N']],
        ['lines.chain', ['name' => ':na', 'na' => 'X']], ['lines.chain', ['name' => ':name']], ['lines.name', ['name' => 'ana', 'nam' => 'NAM']],
        ['lines.n', ['n' => '']], ['lines.n', ['n' => '0']], ['lines.n', ['n' => '5']], ['lines.n', ['n' => '2.5']], ['lines.n', ['n' => '1']],
        ['lines.count', ['count' => '14']], ['lines.twice', ['name' => 'a']], ['lines.one', ['1' => 'one']], ['lines.one', ['1' => 'one', 'name' => 'x']],
        ['lines.eacute', ['name' => 'élan']], ['lines.name', ['name' => 'ana', 'me' => '<b>x</b>']], ['lines.name', []], ['lines.name', ['' => 'x']], ['lines.blocks', ['name' => 'N']],
        ['lines.name', ['name' => 'ana', 'Name' => 'BO', 'NAME' => 'X']], ['lines.upper', ['name' => 'ana', 'nam' => 'e']], ['lines.upper-only', ['name' => 'ana']],
        ['lines.colon', ['name' => 'n', 'e' => 'E']], ['lines.ab', ['a' => 'A', 'ab' => 'AB']], ['lines.a', ['a' => 'A', 'ab' => 'AB']], ['lines.abc', ['abc' => 'C', 'ab' => 'AB', 'a' => 'A']],
        ['lines.namename', ['name' => 'n', 'e' => 'E']], ['lines.name', ['name' => '']],
        ['lines.name', ['name' => "a\0b"]], ['lines.nul', ['name' => "c\0d"]], ['lines.name', ["\0" => 'x', 'name' => 'n']],
        ['lines.name', ['name' => 'ünïcödé ß']], ['lines.upper', ['name' => 'ünïcödé ıi ᾈ']], ['lines.ucfirst', ['name' => 'ŉđ ﬀ ǅe']], ['lines.ucfirst', ['name' => 'đ']],
        ['lines.ucfirst', ['name' => 'ǆe']], ['lines.upper', ['name' => 'ǆe']], ['lines.upper', ['name' => 'ǅe']], ['lines.upper', ['name' => 'ǌa ŉ ǰ']],
        ['lines.upper', ['name' => 'ß']], ['lines.ucfirst', ['name' => 'ß x']], ['lines.upper', ['name' => 'i']], ['lines.upper', ['name' => 'ı']], ['lines.upper', ['name' => 'İ']],
        ['lines.upper', ['name' => 'ς']], ['lines.upper', ['name' => 'ΐ']], ['lines.upper', ['name' => 'ǰ']], ['lines.upper', ['name' => 'ᾈ']], ['lines.upper', ['name' => 'ﬓ']],
        ['lines.name', ['name' => "ana\n"]], ['lines.newline', ['name' => 'ana']], ['lines.emoji', ['name' => '😀 🇳🇱']], ['lines.upper', ['name' => '😀 é']], ['lines.upper', ['name' => 'ǆ aß']],
        ['lines.count-count', ['count' => 'a']], ['lines.count-count', ['Count' => 'b']], ['lines.count-count', ['COUNT' => 'c']], ['lines.count-count', ['name' => 'x']],
        ['lines.name', ['name' => 'bob', 'name' => 'amy']], ['lines.collide', ['count' => 'a', 'Count' => 'b', 'count' => 'c']],
        ['lines.upper', ['name' => 'a', 'NAME' => 'b', 'Name' => 'c', 'name' => 'd']],
        ['lines.sharp-s', ['ßname' => 'x']], ['lines.sharp-s', ['ssname' => 'x']], ['lines.sharp-s', ['SSNAME' => 'x']], ['lines.name', ['ß' => 'x']],
        ['lines.dots', ['' => 'x']], ['lines.dots', [':' => 'x']], ['lines.empty', ['x' => '']], ['lines.zero', ['x' => '0']],
        ['lines.colons', ['a' => 'A']], ['lines.colons', ['a:' => 'X']], ['lines.name', ['name' => 'x', 'Name' => 'y', 'NAME' => 'z']],
        ['lines.ucfirst', ['name' => 'ǆx']], ['lines.ucfirst', ['name' => 'ŉ']], ['lines.ucfirst', ['name' => 'ﬁ']], ['lines.ucfirst', ['name' => 'İ']], ['lines.ucfirst', ['name' => 'I']],
        ['lines.na', ['na' => 'x', 'name' => 'y']], ['lines.all', ['name' => 'x', 'nam' => 'y']], ['lines.all', ['name' => 'x', 'am' => 'y']], ['lines.all', ['name' => 'x', 'me' => 'y']],
        ['lines.upper', ['name' => 'x', 'nam' => 'y']], ['lines.upper', ['name' => 'x', 'AME' => 'y']],
        ['missing :name|:Name|:NAME', ['name' => 'x']], ['missing :count :Count', ['count' => 'x']], [':name', ['name' => 'x']], [':Name :NAME', ['Name' => 'x']], [':', ['' => 'x']],
        [' :name', ['name' => 'x']], [':name:', ['name' => 'x']], ['::', ['' => 'x']], [':a::b', ['a' => 'x', 'b' => 'y']],
    ] as [$key, $replace]) {
        $get('replace', $key, $replace);
    }

    // Every character whose capitals take more room, or whose `Str::ucfirst` is not its `Str::upper`.
    $sweep = [];
    for ($point = 0x80; $point <= 0x10FFFF; $point++) {
        if ($point >= 0xD800 && $point <= 0xDFFF) {
            continue;
        }
        $character = mb_chr($point, 'UTF-8');
        $capitals = Str::upper($character);
        if (mb_strlen($capitals, 'UTF-8') !== 1 || Str::ucfirst($character.'z') !== $capitals.'z') {
            $sweep[] = $character;
        }
    }
    $plain = [...mb_str_split('abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'), 'é', 'ñ', 'å', 'α', 'д', 'י', 'あ'];
    foreach ([...$plain, ...$sweep] as $character) {
        $get('replace', 'lines.sweep', ['name' => $character.'z']);
        $get('replace', 'lines.sweep', ['name' => $character]);
    }
    printf("PHP %s, Laravel %s; placeholder sweep: %d characters\n", PHP_VERSION, Application::VERSION, count($sweep));

    // ── MessageSelector::choose: the shapes of a line ────────────────────────────────────────
    $shapes = [
        ['{0} zero|{1} one|[2,*] many', [0, 1, 2, 3, 14, 1.0, 1.5, 0.5, 2.5, 19, 100, -1, -3, -0.0]],
        ['[1,19] in|out', [0, 1, 18, 19, 19.01, 0.99, 1.5, -1, -19, 100]],
        ['[*,5] low|high', [0, 5, 5.5, -3, -6]], ['[5,*] high|low', [4.99, 5, 5000, 1, -5]],
        ['[0,*]b|{0}a', [0, 1]], ['{0}a|[0,*]b', [0, 1]], ['{0} first|{0} second|[0,*] third', [0, 7]], ['{1}|{2}', [1, 2, 3]],
        ['{ 0 } literal|{1} x', [0, 1]], [' {0} leading|{1} x', [0, 1]], ["{0}\t spaced \n|{1} other ", [0, 1, 2]],
        ['{1}x{2}|y', [1, 2]], ['{1}x{2}', [1, 2]], ['[1,2][|x', [1, 2]], ['[1,2]}|x', [1, 2]],
        ['{1..2}|x', [1, 2]], ['{1-2}|x', [1, 2]], ['{1,2,3}|x', [1, 2, 3]], ['{,5}|x', [1, 6]], ['{5,}|x', [5, 0]], ['{,}|x', [0, 1]], ['{}|x', [0, 1]],
        ['{*}|x', [1, 2]], ['{*,*}|x', [2, -2]], ['{*,-}|x', [2]], ['[*,*]|x', [2]], ['{-}|x', [1]], ['{.}|x', [1]], ['{-.}|x', [1]],
        ['{1.}|x', [1, 1.0, 1.5, 2]], ['{1.0}|x', [1, 1.0, 1.5]], ['{01}|x', [1, 1.0]], ['{00}|x', [0, 0.5]], ['{0.0}|x', [0, 0.5, -0.0]],
        ['{.5}|x', [0.5, 0.4]], ['{-.5}|x', [-0.5, 0.5]], ['{5.}|x', [5, 5.5]], ['[0.5,1.5]|x', [0.5, 1.5, 1.51]], ['[-1,-0.5]|x', [-1, -0.5, -0.75]],
        ['[1,1]|x', [1, 1.0]], ['{+1}|x', [1, 2]], ['{1e0}|x', [1, 2]], ['{1E0}|x', [1, 2]], ['{ 1}|x', [1, 2]], ['{1 }|x', [1, 2]],
        ['{{0}} first|second', [0, 1]], ['[[0,1]] first|second', [0, 1]],
        ['{-9223372036854775808}|x', [PHP_INT_MIN]], ['{9223372036854775807}|x', [PHP_INT_MAX, PHP_INT_MAX - 1]],
        ['[1,9223372036854775808]|x', [PHP_INT_MAX]], ['{9999999999999999999999}|x', [1, PHP_INT_MAX]], ['[-0]|x', [0, -0.0]],
        ['{0}|{1}', [-0.0, 0.0, 1.0]], ['{1}x|', [1, 2]], ['', [0, 1]], ['|', [0, 1]], ['a|', [0, 1]], ['|b', [0, 1, 2]], ['||', [0, 1, 2]], ['a||b', [0, 1, 2, 3]],
        ['plain|[-,*] ranged|rest', [NAN, INF, -INF]], ['{1} one|[2,*] many|other', [NAN, INF, -INF]],
        ['single', [0, 1, 1.5]], ['{1} one|{2} two|[3,*] many', [1, 2, 3, 2.5, 1.0]], ['{1} one|many', [0, 1, 2, 1.0, 1.5, 2.5]],
        ['{0} zero|one', [0, 1, 2, 0.5, -0.0, -2]], ["x{0}|\t{1}", [0, 1]], ['[0,*] zero|one', [0, 1, -0.0]], ['{1}|{0}|{2}', [0, 1, 2]],
    ];
    foreach ($shapes as [$line, $numbers]) {
        foreach ($numbers as $number) {
            foreach (['en', 'ru', 'ar'] as $locale) {
                $select($line, $number, $locale);
            }
        }
    }
    // Lines without conditions take the locale's form by index; an unlisted locale always the first.
    foreach (['en', 'fr', 'ru', 'ja', 'pl', 'cs', 'cy', 'ar', 'ro', 'mt', 'sl', 'lv', 'ga', 'lt', 'mk', 'is', 'fil', 'hi', 'pt_BR', 'es_MX', 'zh_TW', 'xx', '', 'NL'] as $locale) {
        foreach ([0, 1, 2, 3, 5, 21, 22, 101, 1.5, 2.0, -1, -2, 11, 111] as $number) {
            $select($forms, $number, $locale);
        }
    }
    foreach (['plain|plural', 'one|two|many'] as $line) {
        foreach ([0, 1, 2, 21, 101, 1.5, 2.0, -1, 11, 111] as $number) {
            foreach (['en', 'fr', 'ru', 'cs', 'cy', 'ar', 'xx'] as $locale) {
                $select($line, $number, $locale);
            }
        }
    }

    // ── MessageSelector::getPluralIndex: every locale Laravel lists ──────────────────────────
    $source = (new ReflectionClass(MessageSelector::class))->getFileName();
    preg_match('/switch \(\$locale\) \{(.*?)\n\s*default:/s', file_get_contents($source), $switch);
    $groups = [];
    $codes = [];
    foreach (explode("\n", $switch[1]) as $text) {
        if (preg_match("/^\s*case '([^']+)':\s*$/", $text, $found)) {
            $codes[] = $found[1];
        } elseif (preg_match('/^\s*return (.+);\s*$/', $text)) {
            $groups[] = $codes;
            $codes = [];
        }
    }
    if ($codes !== [] || $groups === []) {
        throw new LogicException('The plural table of MessageSelector changed.');
    }

    // Locales with the same index for every probe number share a rule. The separating numbers tell
    // every pair of rules apart, so each locale is checked on them, and one locale of each rule on
    // every number.
    $probe = [...range(0, 130), 1.5, 2.5, 0.5, 1.0];
    $signatures = [];
    foreach ($groups as $codes) {
        $signatures[implode(',', array_map(fn ($number) => $selector->getPluralIndex($codes[0], $number), $probe))][] = $codes;
    }
    $classes = array_values($signatures);
    $rules = array_map(fn ($class) => array_map(fn ($number) => $selector->getPluralIndex($class[0][0], $number), $probe), $classes);
    $pending = [];
    foreach ($classes as $left => $_) {
        for ($right = $left + 1; $right < count($classes); $right++) {
            $pending[] = [$left, $right];
        }
    }
    $separating = [];
    while ($pending !== []) {
        $best = 0;
        $bestCount = -1;
        foreach ($probe as $position => $number) {
            $count = count(array_filter($pending, fn ($pair) => $rules[$pair[0]][$position] !== $rules[$pair[1]][$position]));
            if ($count > $bestCount) {
                $best = $position;
                $bestCount = $count;
            }
        }
        if ($bestCount === 0) {
            throw new LogicException('Two plural rules of MessageSelector are the same.');
        }
        $separating[] = $probe[$best];
        $pending = array_values(array_filter($pending, fn ($pair) => $rules[$pair[0]][$best] === $rules[$pair[1]][$best]));
    }
    foreach ($classes as $class) {
        foreach ([...range(0, 25), ...range(100, 125), 200, 201, 211, 212, 1000, 1001, 1011, 1100, 0.5, 1.0, 1.5, 2.5, 10.5, 11.5, 101.5, 21.0, 21.5, 1e15] as $number) {
            $select($forms, $number, $class[0][0]);
        }
        foreach ($class as $codes) {
            foreach ($codes as $code) {
                foreach ($separating as $number) {
                    $select($forms, $number, $code);
                }
            }
        }
    }
    printf("plural rules: %d over %d locales; separating numbers: %s\n", count($classes), array_sum(array_map('count', $groups)), implode(' ', array_map(strval(...), $separating)));

    // ── The fixtures ──────────────────────────────────────────────────────────────────────────
    $fixtures['sets.json'] = fixture_json(array_map(
        fn ($set) => ['locale' => $set['locale']] + (isset($set['fallback']) ? ['fallback' => $set['fallback']] : []),
        $sets
    ));
    foreach ($records as $name => $list) {
        $fixtures["$name.jsonl"] = implode("\n", array_map(fn ($record) => json_encode($record, JSON_FLAGS), $list))."\n";
        printf("%s %d\n", $name, count($list));
    }
} finally {
    $filesystem->deleteDirectory($temp);
}

$failed = false;
foreach ($fixtures as $relative => $contents) {
    $path = __DIR__."/$relative";
    if (is_file($path) && file_get_contents($path) === $contents) {
        continue;
    }
    if ($check) {
        fwrite(STDERR, "$relative differs from the Laravel fixture generator.\n");
        $failed = true;
    } else {
        write_fixture($path, $contents);
    }
}

if (is_dir(__DIR__.'/lang')) {
    $files = new RecursiveIteratorIterator(new RecursiveDirectoryIterator(__DIR__.'/lang', FilesystemIterator::SKIP_DOTS));
    foreach ($files as $file) {
        $relative = substr($file->getPathname(), strlen(__DIR__) + 1);
        if (! isset($fixtures[$relative])) {
            fwrite(STDERR, "$relative is no longer generated. Remove it from the fixture directory.\n");
            $failed = true;
        }
    }
}

exit($failed ? 1 : 0);
