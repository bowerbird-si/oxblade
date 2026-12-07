<?php

declare(strict_types=1);

use Composer\InstalledVersions;
use Illuminate\Mail\Markdown;
use Illuminate\Support\Str;

require __DIR__.'/../php/vendor/autoload.php';

$inputs = json_decode(file_get_contents(__DIR__.'/inputs.json'), true, flags: JSON_THROW_ON_ERROR);
$outputs = [
    'laravel_version' => InstalledVersions::getPrettyVersion('laravel/framework'),
    'mail' => [],
    'markdown' => [],
    'inline_markdown' => [],
    'mail_table_cells' => [],
];

foreach ($inputs as $index => $input) {
    // The final input exercises the inline helper's private-use marker.
    if ($index !== array_key_last($inputs)) {
        $outputs['mail'][] = (string) Markdown::parse($input);
    }
    $outputs['markdown'][] = Str::markdown($input);
    $outputs['inline_markdown'][] = Str::inlineMarkdown($input);
}

$tableCases = [];
for ($count = 1; $count <= 6; $count++) {
    $span = 'a'.str_repeat('\\', $count).'|b';
    $cells = [
        'code' => '`'.$span.'`',
        'html-attribute' => '<i title="'.$span.'">x</i>',
        'link-destination' => '[x](https://example.test/'.$span.')',
        'image-destination' => '![x](https://example.test/'.$span.')',
        'autolink' => '<https://example.test/'.$span.'>',
        'emphasis' => '**'.$span.'**',
    ];
    foreach ($cells as $context => $cell) {
        $tableCases["$context-$count-header"] = "| $cell | tail |\n|---|---|";
        $tableCases["$context-$count-body"] = "| H | Extra |\n|---|---|\n| $cell | tail |";
    }
}

$tableCases['mixed-cell'] = <<<'MARKDOWN'
| H | Extra |
|---|---|
| `` ` a\\|b `` <i title='x\\|y'>**z\\|w**</i> [label](https://example.test/a\\|b "x\\|y") | tail |
MARKDOWN;
$tableCases['literal-marker'] = <<<'MARKDOWN'
| H | Extra |
|---|---|
| +oxbladepipe0+ &#43;oxbladepipe1&#43; `a\\|b` | tail |
MARKDOWN;
$tableCases['non-table'] = <<<'MARKDOWN'
`a\\|b` <i title="a\\|b">x</i> <https://example.test/a\\|b>

| H | Extra |
|---|---|
| `a\\|b` | tail |
MARKDOWN;

foreach ($tableCases as $name => $input) {
    $outputs['mail_table_cells'][$name] = ['input' => $input, 'expected' => (string) Markdown::parse($input)];
}

$path = __DIR__.'/laravel.json';
$bytes = json_encode($outputs, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n";
if (in_array('--check', array_slice($argv, 1), true)) {
    if (file_get_contents($path) !== $bytes) {
        throw new RuntimeException("Fixture drift in $path");
    }
} elseif (file_put_contents($path, $bytes) !== strlen($bytes)) {
    throw new RuntimeException("Failed to write $path");
}

printf(
    "%d mail, %d mail table-cell, %d block, %d inline Markdown outputs\n",
    count($outputs['mail']),
    count($outputs['mail_table_cells']),
    count($outputs['markdown']),
    count($outputs['inline_markdown']),
);
