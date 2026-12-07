<?php
$autoload = getenv('OXBLADE_LIVEWIRE_AUTOLOAD');
if (!$autoload || !is_file($autoload)) {
    throw new LogicException('Set OXBLADE_LIVEWIRE_AUTOLOAD to the pinned Composer autoloader');
}
require $autoload;
require_once __DIR__.'/precompiler-error.php';
require_once __DIR__.'/component-fixtures.php';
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
$dumpInput = getenv('DUMP_PRECOMPILER_INPUT') === '1';
$precompilerInputs = [];
if ($dumpInput) {
    $compiler = app('blade.compiler');
    observeMorphInput($compiler, static function (string $source, Closure $hook) use ($compiler, &$precompilerInputs): string {
        $precompilerInputs[$compiler->getPath()] = $source;
        return $hook($source);
    });
}
class MarkerProbe extends Livewire\Component {
    public static string $file;
    public static int $calls = 0;
    public function render() { return view(static::$file, ['a'=>1, 'b'=>2, 'rows'=>[1], 'probe'=>static function () { ++self::$calls; return 'outside'; }]); }
}
app('livewire')->component('marker-probe', MarkerProbe::class);
$app->instance('env', 'production');
config(['session.driver' => 'array']);
$app['request']->setLaravelSession(app('session')->driver());
app('view')->share('errors', new Illuminate\Support\ViewErrorBag);
app('blade.compiler')->if('disk', static fn ($value) => $value);
wp66RegisterComponentViews(app('blade.compiler'), app('view'));
// Keep the bytes of real marker writes distinguishable until view evaluation
// completes. Strip at the same boundary where the stock engine applies ltrim,
// so an included view can trim independently of the view that includes it.
final class StrippingMarkerEngine extends Livewire\Mechanisms\ExtendBlade\ExtendedCompilerEngine
{
    public static array $restores = [];

    protected function evaluatePath($__path, $__data)
    {
        // A stock trim already removed only whitespace before the first
        // emitted byte. Trim again after restoring sites so whitespace
        // formerly shielded by a leading marker is removed at this boundary.
        return ltrim(strtr(parent::evaluatePath($__path, $__data), self::$restores));
    }
}

if (getenv('STRIP_MARKER_SITES') === '1') {
    define('OXBLADE_TRACE_LIBRARY', true);
    require __DIR__.'/trace.php';
    $compiler = app('blade.compiler');
    app('view.engine.resolver')->register('blade', fn () => new StrippingMarkerEngine($compiler));
    // A per-process namespace cannot collide with authored bytes in the
    // generated inputs. Only the recorded compiler edits can emit these IDs.
    $nonce = bin2hex(random_bytes(12));
    $compiler->precompiler(static function (string $source) use ($compiler, $plain, $marked, $nonce): string {
        $template = file_get_contents($compiler->getPath());
        $marked->compileString($template);
        if ($source !== $marked->prepared) {
            throw new LogicException('Recorded marker site coordinates differ from the native precompiler');
        }
        if ($marked->markerSites === []) {
            return $source;
        }
        $plain->traceCloseTags = true;
        $plain->sequence($template);
        $closeTags = [];
        $at = 0;
        foreach (token_get_all($source) as $token) {
            $bytes = is_array($token) ? $token[1] : $token;
            if (is_array($token) && $token[0] === T_CLOSE_TAG) {
                $closeTags[$at + 2] = substr($bytes, 2);
            }
            $at += strlen($bytes);
        }
        $edits = [];
        foreach ($marked->markerSites as $guardEnd => $site) {
            // A guard inside a PHP string is not a PHP close tag. A real
            // close tag may consume a newline after an insertion or a
            // replacement, but restore it only if stock would keep it.
            $end = $site['close_tag_after'];
            $newline = $end !== null && array_key_exists($end, $closeTags)
                && !isset($plain->closeTags[$marked->origin($end)])
                ? $closeTags[$end]
                : '';
            $id = count(StrippingMarkerEngine::$restores);
            $identity = "<!--oxblade-marker-$nonce-$id-->";
            StrippingMarkerEngine::$restores[$identity] = $newline;
            $edits[] = [$site['offset'], $site['length'], $identity];
        }
        usort($edits, static fn ($a, $b) => $a[0] <=> $b[0]);
        foreach (array_reverse($edits) as [$offset, $length, $identity]) {
            $source = substr_replace($source, $identity, $offset, $length);
        }
        return $source;
    });
}
// Only used by the included-view boundary probe.
file_put_contents($dir.'/wp66-trim-partial.blade.php', '@if(true) A @endif');
file_put_contents($dir.'/matrix-view.blade.php', 'P');
file_put_contents($dir.'/matrix-layout.blade.php', '');
mkdir($dir.'/components');
mkdir($dir.'/app');
file_put_contents($dir.'/composer.json', json_encode(['autoload' => ['psr-4' => ['App\\' => 'app/']]]));
foreach (['ab', 'card', 'wp66-class-view'] as $name) {
    file_put_contents($dir.'/components/'.$name.'.blade.php', '');
}
file_put_contents($dir.'/components/wp66-panel.blade.php', '{{ $title }}|{{ $slot }}');
app('blade.compiler')->component('App\View\Components\Wp66Class', 'wp66-class');
foreach (json_decode(stream_get_contents(STDIN), true) as $key => $source) {
    Livewire\trigger('flush-state');
    // Keep compile-time loop IDs independent even if a generated row fails
    // compilation or contains a token-sequence change.
    (function () { $this->forElseCounter = 0; })->call(app('blade.compiler'));
    MarkerProbe::$calls = 0;
    $precompilerInputs = [];
    MarkerProbe::$file = 'case'.md5($key);
    $template = '<main>'.$source.'</main>';
    $path = $dir.'/'.MarkerProbe::$file.'.blade.php';
    file_put_contents($path, $template);
    try {
        $html = app('livewire')->mount('marker-probe');
        $afterRootAttributes = strpos($html, '>') + 1;
        $output = getenv('FULL_RENDER') === '1'
            ? '<main>'.substr($html, $afterRootAttributes)
            : substr($html, $afterRootAttributes, -7);
        echo $key, ' ', json_encode($output), ' calls=', MarkerProbe::$calls;
    } catch (Throwable $e) {
        $nativeError = nativePrecompilerError($e);
        echo $key, $nativeError !== null ? ' PRECOMPILER_ERROR ' : ' ERROR ',
            $nativeError ?? $e->getMessage(), ' calls=', MarkerProbe::$calls;
    }
    if ($dumpInput) {
        echo ' input=', json_encode($precompilerInputs[$path] ?? null, JSON_THROW_ON_ERROR);
    }
    echo PHP_EOL;
}
foreach (glob($dir.'/*') as $file) if (is_file($file)) unlink($file);
foreach (glob($dir."/cache/*") as $file) unlink($file);
foreach (glob($dir.'/components/*') as $file) unlink($file);
rmdir($dir.'/components');
rmdir($dir.'/app');
rmdir($dir."/cache"); rmdir($dir);
