<?php
$autoload = getenv('OXBLADE_LIVEWIRE_AUTOLOAD');
if (!$autoload || !is_file($autoload)) {
    throw new LogicException('Set OXBLADE_LIVEWIRE_AUTOLOAD to the pinned Composer autoloader');
}
require $autoload;

use Illuminate\Filesystem\Filesystem;
use Illuminate\View\Compilers\BladeCompiler;
use Livewire\Features\SupportMorphAwareBladeCompilation\SupportMorphAwareBladeCompilation;

if (
    Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5'
    || Composer\InstalledVersions::getPrettyVersion('laravel/framework') !== 'v13.39.0'
) {
    throw new LogicException('Expected Livewire 4.4.11 and Laravel 13.39.0');
}

// Use Laravel's own compiler and statement cursor. Replace each recognized
// statement by an index at the actual replacement site, not the regex hit.
// Unknown statements still advance the cursor. An escape of an unknown
// name changes literal output but not a directive token.
final class TracingBlade extends BladeCompiler
{
    private const MARKER_BEGIN = '<?php if(\Livewire\Mechanisms\ExtendBlade\ExtendBlade::isRenderingLivewireComponent()): ?>';
    private const MARKER_END = '<?php endif; ?>';
    private const OPEN_MARKER = self::MARKER_BEGIN.'<!--[if BLOCK]><![endif]-->'.self::MARKER_END;
    private const CLOSE_MARKER = self::MARKER_BEGIN.'<!--[if ENDBLOCK]><![endif]-->'.self::MARKER_END;

    private array $statements = [];

    protected function compileComponentTags($source)
    {
        // The pinned corpus does not install its applications. Use Blade's
        // normal tag lowering with unresolved components treated as anonymous.
        return (new CorpusComponentTags([], [], $this))->compile($source);
    }

    protected function compileStatement($match)
    {
        $escaped = str_starts_with($match[1], '@');
        $name = $escaped ? substr($match[1], 1) : $match[1];
        if (!isset($this->customDirectives[$name]) && !method_exists($this, 'compile'.ucfirst($name))) {
            return parent::compileStatement($match);
        }

        $name = strtolower($name);
        $args = $match[3];
        if (!$escaped && ($name === 'break' || $name === 'continue')
            && $args !== null && preg_match('/\(\s*(-?\d+)\s*\)$/', $args, $depth)) {
            $args = '('.max(1, (int) $depth[1]).')';
        }
        $trace = $this->record([$escaped ? 'escaped' : 'directive', $name, $args]);
        if ($escaped) {
            // Escaped statement arguments can still contain Blade echos.
            return $trace.parent::compileStatement($match);
        }
        return $trace.($match[3] === null ? $match[2] : '');
    }

    private function record(array $statement): string
    {
        $id = count($this->statements);
        $this->statements[] = $statement;
        return "\x1e$id\x1f";
    }

    private function normalizeLoweredExits(string $source): string
    {
        // Livewire lowers exits directly to PHP. Preserve the authored
        // operation in the trace, including its guard or numeric depth.
        // Match only the exact fixed marker wrapper of this lowering.
        $pattern = '~(?:<\?php if(\((?:[^?]|\?(?!>))*?\)):\s*\?>)?'
            .preg_quote(self::CLOSE_MARKER, '~')
            .'<\?php (break|continue)(?: (\d+))?; \?>(?(1)<\?php endif; \?>)~';
        return preg_replace_callback($pattern, function ($match) {
            $args = $match[1] !== '' ? $match[1] : (isset($match[3]) ? '('.$match[3].')' : null);
            return $this->record(['directive', $match[2], $args]);
        }, $source) ?? throw new RuntimeException('Cannot trace native loop exits');
    }

    public function sequence(string $source): array
    {
        $this->statements = [];
        $out = [];
        $php = null;
        $compiled = str_replace(
            [self::OPEN_MARKER, self::CLOSE_MARKER],
            '',
            $this->normalizeLoweredExits($this->compileString($source)),
        );
        foreach (token_get_all($compiled) as $token) {
            if ($php !== null) {
                if (is_array($token) && $token[0] === T_CLOSE_TAG) {
                    self::recordCode($out, $php);
                    $php = null;
                } else {
                    $php .= is_array($token) ? $token[1] : $token;
                }
                continue;
            }
            if (!is_array($token)) {
                continue;
            }
            if ($token[0] === T_INLINE_HTML) {
                preg_match_all('/\x1e(\d+)\x1f/', $token[1], $matches);
                foreach ($matches[1] as $index) {
                    $out[] = $this->statements[(int)$index];
                }
            } elseif ($token[0] === T_OPEN_TAG || $token[0] === T_OPEN_TAG_WITH_ECHO) {
                // Anchors distinguish relocating a statement past code from
                // moving the same directive past only literal text.
                $php = $token[0] === T_OPEN_TAG_WITH_ECHO ? 'echo ' : '';
            }
        }
        if ($php !== null) {
            self::recordCode($out, $php);
        }
        return $out;
    }

    private static function recordCode(array &$out, string $code): void
    {
        $code = trim($code);
        if (str_starts_with($code, 'echo ')) {
            $out[] = ['echo', substr($code, 5)];
        } elseif ($code !== '') {
            $out[] = ['php', $code];
        }
    }
}

final class CorpusComponentTags extends Illuminate\View\Compilers\ComponentTagCompiler
{
    public function componentClass(string $component)
    {
        return 'components.'.$component;
    }
}

final class MarkerPrecompiler extends SupportMorphAwareBladeCompilation
{
    public static function simulate(string $source): string
    {
        static::$shouldInjectConditionalMarkers = true;
        static::$shouldInjectLoopMarkers = false;
        $closers = [
            'if', 'unless', 'error', 'isset', 'empty', 'auth', 'guest', 'switch',
            'foreach', 'forelse', 'while', 'for', 'disk',
        ];
        return static::compileDirectives(
            $source,
            array_combine(
                array_map(static fn ($name) => '@'.$name, $closers),
                array_map(static fn ($name) => '@end'.$name, $closers),
            ),
        );
    }
}

$plain = new TracingBlade(new Filesystem, sys_get_temp_dir());
$marked = new TracingBlade(new Filesystem, sys_get_temp_dir());
$plain->if('disk', static fn ($value) => $value);
$marked->if('disk', static fn ($value) => $value);
$marked->precompiler(MarkerPrecompiler::simulate(...));

if (($argv[1] ?? '') === 'precision') {
    // Compare the explicit simulation entry point against the real registered
    // hook in an otherwise stock Blade compiler. Capture precompiled source
    // at the precompiler boundary, before later passes can hide a difference.
    $files = new Filesystem;
    $app = new Illuminate\Container\Container;
    Illuminate\Container\Container::setInstance($app);
    $native = new BladeCompiler($files, sys_get_temp_dir());
    $native->if('disk', static fn ($value) => $value);
    $app->instance('blade.compiler', $native);
    MarkerPrecompiler::simulate(''); // Set the same two flags as the mount oracle.
    SupportMorphAwareBladeCompilation::registerPrecompilers();
    $native->precompiler(function ($value) use (&$nativeBytes) {
        $nativeBytes = $value;
        return '';
    });
    $marked->precompiler(function ($value) use (&$simulated) {
        $simulated = $value;
        return '';
    });

    while (($line = fgets(STDIN)) !== false) {
        $source = '<main>'.json_decode($line, true, flags: JSON_THROW_ON_ERROR).'</main>';
        $marked->compileString($source);
        $native->compileString($source);
        echo json_encode($simulated === $nativeBytes ? null : [
            'simulation' => $simulated, 'native' => $nativeBytes,
        ], JSON_THROW_ON_ERROR), PHP_EOL;
    }
    exit;
}

while (($line = fgets(STDIN)) !== false) {
    $source = json_decode($line, true, flags: JSON_THROW_ON_ERROR);
    if (($argv[1] ?? '') !== 'corpus') {
        $source = '<main>'.$source.'</main>';
    }
    try {
        $before = $plain->sequence($source);
        $after = $marked->sequence($source);
        echo json_encode($before === $after ? null : [$before, $after], JSON_THROW_ON_ERROR), PHP_EOL;
    } catch (Throwable $e) {
        echo json_encode(['error' => $e->getMessage()], JSON_THROW_ON_ERROR), PHP_EOL;
    }
}
