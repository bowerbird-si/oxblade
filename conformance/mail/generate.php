<?php

declare(strict_types=1);

use Composer\InstalledVersions;
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Foundation\Application;
use Illuminate\Mail\Markdown;
use TijsVerkoyen\CssToInlineStyles\CssToInlineStyles;

require __DIR__.'/../php/vendor/autoload.php';

date_default_timezone_set('UTC');
$compiled = sys_get_temp_dir().'/oxblade-mail-'.bin2hex(random_bytes(12));
if (!mkdir($compiled.'/cache', 0700, true)) {
    throw new RuntimeException('Could not create an isolated Blade cache.');
}
register_shutdown_function(static function () use ($compiled): void {
    foreach (array_merge(glob($compiled.'/cache/*'), glob($compiled.'/*.php')) as $file) {
        unlink($file);
    }
    rmdir($compiled.'/cache');
    rmdir($compiled);
});

$app = Application::configure(basePath: __DIR__.'/../php')->create();
$app->useBootstrapPath($compiled);
$app->make(Kernel::class)->bootstrap();
config([
    'app.name' => 'Oxblade & Co.',
    'app.url' => 'http://localhost',
    'view.compiled' => $compiled,
]);
$app->setLocale('en_US');

$views = $app->make('view');
$views->addLocation(__DIR__.'/views');

$markdown = require __DIR__.'/markdown.php';
$inliner = new class extends CssToInlineStyles {
    public string $input;

    public function convert($html, $css = null)
    {
        $this->input = $html;

        return parent::convert($html, $css);
    }
};

$fixtures = [
    'versions' => [
        'laravel/framework' => InstalledVersions::getPrettyVersion('laravel/framework'),
        'league/commonmark' => InstalledVersions::getPrettyVersion('league/commonmark'),
        'tijsverkoyen/css-to-inline-styles' => InstalledVersions::getPrettyVersion('tijsverkoyen/css-to-inline-styles'),
        'libxml' => LIBXML_DOTTED_VERSION,
    ],
    'markdown' => [],
    'messages' => [],
    'texts' => [],
];

foreach ($markdown as $name => $input) {
    $fixtures['markdown'][$name] = ['input' => $input, 'expected' => (string) Markdown::parse($input)];
}

$data = [
    'body' => $markdown['body'],
    'title' => 'Review "Café" & <details>',
    'url' => 'https://example.test/?q=café&view=details#section',
];

foreach (glob(__DIR__.'/views/*.blade.php') as $path) {
    $name = basename($path, '.blade.php');
    $options = match ($name) {
        // Laravel's message uses date('Y') in the default footer. Override that
        // single view here so regeneration is independent of the current year.
        'message' => ['paths' => [__DIR__.'/overrides']],
        'custom-theme' => ['theme' => 'custom'],
        'published-theme' => ['theme' => 'mail::themes.brand', 'paths' => [__DIR__.'/overrides']],
        default => [],
    };
    $mail = new Markdown($views, $options);
    $html = (string) $mail->render($name, $data, $inliner);
    $theme = match ($name) {
        'custom-theme' => $views->make('mail.custom', $data)->render(),
        'published-theme' => $views->make('mail::themes.brand', $data)->render(),
        default => null,
    };
    $views->flushFinderCache();
    $textInput = $views->replaceNamespace('mail', $mail->textComponentPaths())
        ->make($name, $data)->render();
    $fixtures['messages'][$name] = [
        'html_input' => $inliner->input,
        'html_expected' => $html,
        'theme' => $theme,
        'text_input' => $textInput,
        'text_expected' => (string) $mail->renderText($name, $data),
    ];
}

foreach ([
    "a\r\n\r\nb\rc\n\n\nd\n",
    '&quot; &#39; &apos; &copy; &nbsp; &NotEqualTilde; &#x1F680; &#0; &amp;lt; &#10;&#10;&#10;',
    '<strong>bold</strong> <b title="a > b">text</b> <!-- ignored --> <?php code(); ?> < 7 < broken>',
    "a\0b <hr/> A< B\n<https://example.test> <unclosed",
] as $input) {
    $fixtures['texts'][] = [
        'input' => $input,
        'stripped' => strip_tags($input),
        'expected' => html_entity_decode(preg_replace('/[\r\n]{2,}/', "\n\n", $input), ENT_QUOTES, 'UTF-8'),
    ];
}

$path = __DIR__.'/fixtures.json';
$bytes = json_encode($fixtures, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n";
if (in_array('--check', array_slice($argv, 1), true)) {
    if (file_get_contents($path) !== $bytes) {
        throw new RuntimeException("Fixture drift in $path");
    }
} elseif (file_put_contents($path, $bytes) !== strlen($bytes)) {
    throw new RuntimeException("Failed to write $path");
}

printf("%d Markdown cases, %d messages, %d text helpers\n", count($fixtures['markdown']), count($fixtures['messages']), count($fixtures['texts']));
