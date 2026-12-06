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
$recordNewlines = getenv('RECORD_MARKER_NEWLINES') === '1';
if ($recordNewlines) {
    define('OXBLADE_TRACE_LIBRARY', true);
    require __DIR__.'/trace.php';
    $stockDirectiveEnds = [];
    // At the precompiler boundary, encode the newline consumed by exactly
    // this marker's injected PHP closing tag. The original source cannot
    // synthesize these annotation comments in the generator.
    app('blade.compiler')->precompiler(static function (string $source) use (&$stockDirectiveEnds, $marked): string {
        $at = 0;
        $edits = [];
        $suffix = '<?php endif; ?>';
        $guard = '<?php if(\Livewire\Mechanisms\ExtendBlade\ExtendBlade::isRenderingLivewireComponent()): ?>';
        foreach (token_get_all($source) as $token) {
            $bytes = is_array($token) ? $token[1] : $token;
            $at += strlen($bytes);
            if (!is_array($token) || $token[0] !== T_CLOSE_TAG || strlen($bytes) <= 2) {
                continue;
            }
            $end = $at - strlen($bytes) + 2;
            foreach (['BLOCK', 'ENDBLOCK'] as $side) {
                $marker = '<!--[if '.$side.']><![endif]-->';
                $exact = $guard.$marker.$suffix;
                if ($end >= strlen($exact) && substr($source, $end - strlen($exact), strlen($exact)) === $exact
                    && !isset($stockDirectiveEnds[$marked->origin($end)])) {
                    $edits[] = [
                        $end - strlen($suffix) - strlen($marker),
                        $marker,
                        '<!--oxblade-marker-'.$side.'-'.bin2hex(substr($bytes, 2)).'-->',
                    ];
                }
            }
        }
        foreach (array_reverse($edits) as [$at, $old, $replacement]) {
            $source = substr_replace($source, $replacement, $at, strlen($old));
        }
        return $source;
    });
}
// Only used by the included-view boundary probe.
file_put_contents($dir.'/wp66-trim-partial.blade.php', '@if(true) A @endif');
foreach (json_decode(stream_get_contents(STDIN), true) as $key => $source) {
    Livewire\trigger('flush-state');
    MarkerProbe::$calls = 0;
    MarkerProbe::$file = 'case'.md5($key);
    $template = '<main>'.$source.'</main>';
    if ($recordNewlines) {
        $stockDirectiveEnds = [];
        foreach ($plain->sequence($template) as $token) {
            if ($token[0] === 'directive') {
                $stockDirectiveEnds[$token[3][1]] = true;
            }
        }
        $marked->sequence($template);
    }
    file_put_contents($dir.'/'.MarkerProbe::$file.'.blade.php', $template);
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
