<?php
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
$dir = sys_get_temp_dir().'/wp66-'.bin2hex(random_bytes(6));
mkdir($dir);
mkdir($dir."/cache");
$app = Illuminate\Foundation\Application::configure(basePath: $dir)->withExceptions()->create();
$app->useBootstrapPath($dir);
$app->useStoragePath($dir);
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
config(['view.compiled' => $dir, 'view.paths' => [$dir], 'app.key' => 'base64:'.base64_encode(str_repeat('x', 32)), 'livewire.smart_wire_keys' => false, 'livewire.inject_morph_markers' => getenv('MARKERS') !== 'off']);
$app->instance('request', Illuminate\Http\Request::create('https://example.test/'));
$app->register(Livewire\LivewireServiceProvider::class);
class MarkerProbe extends Livewire\Component {
    public static string $file;
    public static int $calls = 0;
    public function render() { return view(static::$file, ['a'=>1, 'b'=>2, 'rows'=>[1], 'probe'=>static function () { ++self::$calls; return 'outside'; }]); }
}
app('livewire')->component('marker-probe', MarkerProbe::class);
app('blade.compiler')->if('disk', static fn ($value) => $value);
foreach (json_decode(stream_get_contents(STDIN), true) as $key => $source) {
    Livewire\trigger('flush-state');
    MarkerProbe::$calls = 0;
    MarkerProbe::$file = 'case'.md5($key);
    file_put_contents($dir.'/'.MarkerProbe::$file.'.blade.php', '<main>'.$source.'</main>');
    try {
        $html = app('livewire')->mount('marker-probe');
        echo $key, ' ', json_encode(substr($html, strpos($html, '>') + 1, -7)), ' calls=', MarkerProbe::$calls, PHP_EOL;
    } catch (Throwable $e) {
        echo $key, ' ERROR ', $e->getMessage(), ' calls=', MarkerProbe::$calls, PHP_EOL;
    }
}
foreach (glob($dir.'/*') as $file) if (is_file($file)) unlink($file);
foreach (glob($dir."/cache/*") as $file) unlink($file);
rmdir($dir."/cache"); rmdir($dir);
