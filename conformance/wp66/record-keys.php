<?php

declare(strict_types=1);

// php8.4 conformance/wp66/record-keys.php OXWIRE_PHP_APP [COMPOSER_VENDOR_DIR]
// Mounts fixtures in the Composer-pinned conformance app with throwaway views
// and caches. A separate Composer vendor folder keeps the app checkout clean.
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Foundation\Application;
use Illuminate\Http\Request;
use Illuminate\View\Component;

$appPath = $argv[1];
require ($argv[2] ?? $appPath.'/vendor').'/autoload.php';

if (PHP_MAJOR_VERSION !== 8 || PHP_MINOR_VERSION !== 4
    || Application::VERSION !== '13.39.0'
    || ltrim(Composer\InstalledVersions::getPrettyVersion('livewire/livewire'), 'v') !== '4.4.11'
) {
    throw new RuntimeException('Use PHP 8.4 with the pinned Laravel and Livewire versions.');
}

$dir = sys_get_temp_dir().'/wp66-keys-'.bin2hex(random_bytes(6));
mkdir($dir);
mkdir($dir.'/cache');
mkdir($dir.'/components');
register_shutdown_function(static function () use ($dir): void {
    $files = new RecursiveIteratorIterator(
        new RecursiveDirectoryIterator($dir, FilesystemIterator::SKIP_DOTS),
        RecursiveIteratorIterator::CHILD_FIRST,
    );
    foreach ($files as $file) {
        $file->isDir() ? rmdir($file->getPathname()) : unlink($file->getPathname());
    }
    rmdir($dir);
});
$app = Application::configure(basePath: $appPath)->withExceptions()->create();
$app->useBootstrapPath($dir);
$app->useStoragePath($dir);
putenv('VIEW_COMPILED_PATH='.$dir.'/cache');
$app->make(Kernel::class)->bootstrap();
ini_set('precision', '14');
config([
    'view.compiled' => $dir.'/cache',
    'view.paths' => [$dir],
    'app.key' => 'base64:'.base64_encode(str_repeat('x', 32)),
    'livewire.smart_wire_keys' => true,
    'livewire.inject_morph_markers' => false,
]);
$app->instance('request', Request::create('https://example.test/'));
$app->register(Livewire\LivewireServiceProvider::class);

class RoundTwoPage extends Livewire\Component
{
    public function render() { return view('page'); }
}

class RoundTwoChild extends Livewire\Component
{
    public function render()
    {
        $GLOBALS['callbacks'][] = 'prefix';
        return '<i></i>';
    }
}

class RoundTwoClass extends Component
{
    public function data()
    {
        $GLOBALS['callbacks'][] = 'view data';
        return parent::data();
    }

    public function render()
    {
        $GLOBALS['callbacks'][] = 'render';
        return '<i></i>';
    }
}

app('livewire')->component('round-two-page', RoundTwoPage::class);
app('livewire')->component('round-two-child', RoundTwoChild::class);
$blade = app('blade.compiler');
class_alias(RoundTwoClass::class, 'Fixture\RoundTwoClass');
$blade->component('Fixture\RoundTwoClass', 'snapshot');
$blade->directive('probe', static fn () =>
    "<?php \$GLOBALS['frames'][] = [...\\Livewire\\Features\\SupportCompiledWireKeys\\SupportCompiledWireKeys::\$loopStack, \\Livewire\\Features\\SupportCompiledWireKeys\\SupportCompiledWireKeys::\$currentLoop]; ?>"
);
$blade->directive('bodyProbe', static fn () => "<?php \$GLOBALS['callbacks'][] = 'body'; ?>");
$blade->directive('callbackProbe', static fn () => "<?php \$GLOBALS['callbacks'][] = 'block'; ?>");

if (($argv[3] ?? '') === '--batch') {
    require __DIR__.'/key-batch.php';
    return;
}

file_put_contents($dir.'/components/shell.blade.php', '@probe');
$cases = [
    'loop-zero' => '@foreach([] as $i)X@endforeach| @endforeach|@probe',
    'loop-one' => '@foreach([1] as $i)X@endforeach| @endforeach|@probe',
    'loop-two' => '@foreach([1,2] as $i)X@endforeach| @endforeach|@probe',
    'loop-echo' => '@foreach([1,2] as $i)X@endforeach| {{ "Y" }} @endforeach|@probe',
    'loop-opener' => 'X@while(true)| @while(true)Y @break @endwhile|@probe',
    'legacy' => '<i wire:key="prior"></i>@component("components.shell", ["attributes" => ["wire:key" => "legacy"]]) @endcomponent|@probe',
    'legacy-first' => '<i wire:key="prior"></i>@componentFirst(["components.shell"], ["attributes" => ["wire:key" => "legacy"]]) @endcomponent|@probe',
    'legacy-miss' => '@component("components.shell") @endcomponent|@probe',
    'verbatim' => '<i wire:key="@verbatim{{ foo }}@endverbatim"></i>@probe',
    'true' => '<i wire:key="{{ true }}"></i>@probe',
    'false' => '<i wire:key="{{ false }}"></i>@probe',
    'null' => '<i wire:key="{{ null }}"></i>@probe',
    'int' => '<i wire:key="{{ -42 }}"></i>@probe',
    'float' => '<i wire:key="{{ 1.234567890123456 }}"></i>@probe',
    'float-exp-large' => '<i wire:key="{{ 1e14 }}"></i>@probe',
    'float-exp-small' => '<i wire:key="{{ 1e-5 }}"></i>@probe',
    'float-negative-zero' => '<i wire:key="{{ -0.0 }}"></i>@probe',
    'backslashes' => '<i wire:key="a'.str_repeat(chr(92), 2).'b"></i>@probe',
    'comment-echo' => '<i wire:key="{{{--c--}}{ \'v\' }}"></i>@probe',
    'snapshot-class' => '<x-snapshot/>',
    'snapshot-prefix' => '<livewire:round-two-child/>',
    // Blade has no host eager/lazy block callback ABI. These probes record
    // the corresponding authored execution order, not a native work budget.
    'snapshot-eager' => '@bodyProbe @callbackProbe',
    'snapshot-lazy' => '@callbackProbe @bodyProbe',
];

$record = static function (string $name, string $source, bool $markers) use ($blade, $dir): array {
    config(['livewire.inject_morph_markers' => $markers]);
    Livewire\trigger('flush-state');
    $GLOBALS['frames'] = $GLOBALS['callbacks'] = [];
    file_put_contents($dir.'/page.blade.php', '<main>'.$source.'</main>');
    $compiled = $blade->getCompiledPath($dir.'/page.blade.php');
    if (is_file($compiled)) {
        unlink($compiled);
    }
    try {
        $html = app('livewire')->mount('round-two-page');
    } catch (Throwable $error) {
        if (is_file($compiled)) {
            fwrite(STDERR, file_get_contents($compiled));
        }
        throw new RuntimeException("Native case $name failed", 0, $error);
    }
    return str_starts_with($name, 'snapshot-')
        ? ['callbacks' => $GLOBALS['callbacks']]
        : ['html' => substr($html, strpos($html, '>') + 1, -7), 'frames' => $GLOBALS['frames']];
};
$result = [];
foreach ($cases as $name => $source) {
    $result[$name] = $record($name, $source, false);
    if (str_starts_with($name, 'loop-') && $name !== 'loop-opener') {
        $marked = $record($name, $source, true);
        if ($marked['frames'] !== $result[$name]['frames']) {
            throw new RuntimeException("Morph markers changed final frame facts in $name");
        }
        $result[$name]['marked_html'] = $marked['html'];
    }
}
$encode = static fn ($value) => json_encode($value, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR);
$entries = [];
foreach ($result as $name => $record) {
    $entries[] = '    '.$encode($name).': '.$encode($record);
}
echo "{\n".implode(",\n", $entries)."\n}\n";
