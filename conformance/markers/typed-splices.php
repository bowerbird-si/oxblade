<?php

// Run on PHP 8.4 with the same pinned autoloader as native.php.
$autoload = getenv('OXBLADE_LIVEWIRE_AUTOLOAD');
if (!$autoload || !is_file($autoload)) {
    throw new LogicException('Set OXBLADE_LIVEWIRE_AUTOLOAD to the pinned Composer autoloader');
}
require $autoload;
if (
    Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5'
    || Composer\InstalledVersions::getPrettyVersion('laravel/framework') !== 'v13.39.0'
) {
    throw new LogicException('Expected Livewire 4.4.11 and Laravel 13.39.0');
}

final class TypedSpliceParent extends Livewire\Component
{
    public int $generation = 0;

    public function render() { return view('parent'); }

    public function refreshPanel()
    {
        $this->generation++;
        $this->renderIsland('panel');
        $this->skipRender();
    }
}

final class TypedSpliceChild extends Livewire\Component
{
    public function render() { return view('child'); }
}

final class TypedSpliceSingleFile extends Livewire\Component
{
    public bool $crlf = false;

    public function render() { return view($this->crlf ? 'single-file-crlf' : 'single-file'); }
}

// Ignore transport-only identities, not morph comments or whitespace.
function withoutTransport(string $html): string
{
    return preg_replace([
        '/ wire:(?:id|name|snapshot|effects|key)="[^"]*"/',
        '/<!--\[if (?:END)?FRAGMENT:[^\]]+\]><!\[endif\]-->/',
    ], '', $html);
}

$dir = sys_get_temp_dir().'/wp66-typed-'.bin2hex(random_bytes(6));
mkdir($dir);
mkdir($dir."/cache");
try {
    $app = Illuminate\Foundation\Application::configure(basePath: $dir)->withExceptions()->create();
    $app->useBootstrapPath($dir);
    $app->useStoragePath($dir);
    $app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
    config([
        'view.compiled' => $dir,
        'view.paths' => [$dir],
        'app.key' => 'base64:'.base64_encode(str_repeat('x', 32)),
        'session.driver' => 'array',
        'cache.default' => 'array',
        'livewire.smart_wire_keys' => false,
        'livewire.inject_morph_markers' => true,
    ]);
    $app->instance('request', Illuminate\Http\Request::create('https://example.test/'));
    $app['request']->setLaravelSession(app('session')->driver());
    $app->register(Livewire\LivewireServiceProvider::class);
    $app->instance('env', 'production');
    $livewire = app('livewire');
    $livewire->component('typed-splice-parent', TypedSpliceParent::class);
    $livewire->component('typed-splice-child', TypedSpliceChild::class);
    $livewire->component('typed-splice-single-file', TypedSpliceSingleFile::class);

    file_put_contents($dir.'/child.blade.php', '<span class="nested">@if(true)β @endif</span>');
    file_put_contents($dir.'/parent.blade.php', '<main>é@if(true)P @endif|<livewire:typed-splice-child />|'
        ."@island(name: 'panel')<b>@if(true)I @endif</b>"
        .'<livewire:typed-splice-child :key="$this->generation" />@endisland'
        .'</main>');
    file_put_contents($dir.'/single-file.blade.php', "<main>é|@if(true)tail @endif\n|after</main>");

    file_put_contents($dir.'/single-file-crlf.blade.php', "<main>é|@if(true)tail @endif\r\n|after</main>");

    $mount = $livewire->mount('typed-splice-parent');
    if (!preg_match('/ wire:snapshot="([^"]+)"/', $mount, $snapshot)) {
        throw new RuntimeException('Mount did not contain a Livewire snapshot');
    }
    $snapshot = json_decode(html_entity_decode($snapshot[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
    Livewire\trigger('flush-state');
    [, $effects] = $livewire->update($snapshot, [], [['method' => 'refreshPanel', 'params' => []]]);
    Livewire\trigger('flush-state');
    $splice = $livewire->mount('typed-splice-single-file');
    Livewire\trigger('flush-state');
    $spliceCrlf = $livewire->mount('typed-splice-single-file', ['crlf' => true]);

    echo json_encode([
        'mount' => withoutTransport($mount),
        'island' => withoutTransport($effects['islandFragments'][0]),
        'splice' => withoutTransport($splice),
        'splice_crlf' => withoutTransport($spliceCrlf),
    ], JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), PHP_EOL;
} finally {
    (new Illuminate\Filesystem\Filesystem)->deleteDirectory($dir);
}
