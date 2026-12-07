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
];

foreach ($inputs as $index => $input) {
    // The final input exercises the inline helper's private-use marker.
    if ($index !== array_key_last($inputs)) {
        $outputs['mail'][] = (string) Markdown::parse($input);
    }
    $outputs['markdown'][] = Str::markdown($input);
    $outputs['inline_markdown'][] = Str::inlineMarkdown($input);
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

printf("%d mail, %d block, %d inline Markdown outputs\n", count($outputs['mail']), count($outputs['markdown']), count($outputs['inline_markdown']));
