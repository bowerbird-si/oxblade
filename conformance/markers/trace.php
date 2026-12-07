<?php
$autoload = getenv('OXBLADE_LIVEWIRE_AUTOLOAD');
if (!$autoload || !is_file($autoload)) {
    throw new LogicException('Set OXBLADE_LIVEWIRE_AUTOLOAD to the pinned Composer autoloader');
}
require $autoload;
require_once __DIR__.'/precompiler-error.php';
require_once __DIR__.'/component-fixtures.php';

use Illuminate\Filesystem\Filesystem;
use Illuminate\View\Compilers\BladeCompiler;
use Livewire\Features\SupportMorphAwareBladeCompilation\SupportMorphAwareBladeCompilation;

if (
    Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5'
    || Composer\InstalledVersions::getPrettyVersion('laravel/framework') !== 'v13.39.0'
) {
    throw new LogicException('Expected Livewire 4.4.11 and Laravel 13.39.0');
}

class ProjectionBlade extends BladeCompiler
{
    private ?Illuminate\View\Factory $fixtureViews = null;

    protected function compileComponentTags($source)
    {
        if ($this->fixtureViews === null) {
            $container = Illuminate\Container\Container::getInstance();
            if ($container->bound(Illuminate\View\Factory::class)) {
                $this->fixtureViews = $container->make(Illuminate\View\Factory::class);
                wp66RegisterComponentViews($this, $this->fixtureViews);
            } else {
                $this->fixtureViews = new Illuminate\View\Factory(
                    new Illuminate\View\Engines\EngineResolver,
                    new Illuminate\View\FileViewFinder(new Filesystem, []),
                    new Illuminate\Events\Dispatcher,
                );
                $container->instance(Illuminate\Contracts\View\Factory::class, $this->fixtureViews);
                try {
                    wp66RegisterComponentViews($this, $this->fixtureViews);
                } finally {
                    $container->forgetInstance(Illuminate\Contracts\View\Factory::class);
                }
            }
        }
        // The pinned corpus does not install its applications. Use Blade's
        // normal tag lowering with unresolved components treated as anonymous.
        return (new CorpusComponentTags($this, $this->fixtureViews))->compile($source);
    }
}

// Use Laravel's own compiler and statement cursor. Replace each recognized
// statement by an index at the actual replacement site, not the regex hit.
// Unknown statements still advance the cursor. An escape of an unknown
// name changes literal output but not a directive token.
final class TracingBlade extends ProjectionBlade
{
    private const MARKER_BEGIN = '<?php if(\Livewire\Mechanisms\ExtendBlade\ExtendBlade::isRenderingLivewireComponent()): ?>';
    private const MARKER_END = '<?php endif; ?>';
    private const OPEN_MARKER = self::MARKER_BEGIN.'<!--[if BLOCK]><![endif]-->'.self::MARKER_END;
    private const CLOSE_MARKER = self::MARKER_BEGIN.'<!--[if ENDBLOCK]><![endif]-->'.self::MARKER_END;

    private array $statements = [];

    public string $prepared = '';
    public array $markerSites = [];

    public bool $traceCloseTags = false;
    public array $closeTags = [];
    private array $edits = [];
    private array $inlineOffsets = [];
    private array $loweredExits = [];
    private int $inlineIndex = 0;
    private int $inlineStart = 0;
    private array $replacements = [];
    private array $statementCloseTags = [];

    public function positions(string $prepared, array $edits, ?string $original = null): string
    {
        $this->prepared = $prepared;
        $this->markerSites = $this->closeTags = [];
        $this->edits = $edits;
        $this->inlineOffsets = $this->loweredExits = [];
        $this->inlineIndex = 0;
        $exits = [];
        // Each range is in the subject at the time of the operation. In
        // particular, a suffix can be placed *after* an earlier injection,
        // even though the start of its match lies before that injection.
        foreach (array_reverse($edits) as $edit) {
            [$from, $to] = self::projectRange($edit['output'], $exits);
            $exits[] = [$edit['input'], $edit['output']];
            if ($edit['kind'] === 'exit' && $from < $to) {
                [$start, $end] = $edit['match_source'];
                $spelling = rtrim(substr($original ?? $prepared, $start, $end - $start), " \t");
                $this->loweredExits[] = [$from, [$start, $start + strlen($spelling)]];
            }
            if ($from < $to) {
                $this->recordMarkerSites($edit, $from, $to);
            }
        }
        usort($this->loweredExits, static fn ($a, $b) => $a[0] <=> $b[0]);
        $this->loweredExits = array_column($this->loweredExits, 1);
        $at = 0;
        foreach (token_get_all($prepared) as $token) {
            if (is_array($token) && $token[0] === T_INLINE_HTML) {
                $this->inlineOffsets[] = $at;
            }
            $at += strlen(is_array($token) ? $token[1] : $token);
        }
        return $prepared;
    }

    private static function projectRange(array $range, array $edits): array
    {
        // Later edits may move or overwrite a write. Neither the authored
        // match range nor the sum of changes before its head identifies it.
        foreach (array_reverse($edits) as [[$start, $end], [, $outEnd]]) {
            if ($range[0] >= $end) {
                $delta = $outEnd - $end;
                $range = [$range[0] + $delta, $range[1] + $delta];
            } elseif ($range[1] > $start) {
                return [0, 0];
            }
        }
        return $range;
    }

    private function recordMarkerSites(array $edit, int $at, int $end): void
    {
        $injected = $edit['bytes'];
        // Only identify the guard owned by this edit. A lowered exit may
        // also contain authored bytes resembling a marker in its argument.
        if (str_starts_with($injected, self::OPEN_MARKER)) {
            $position = 0;
            $guarded = self::OPEN_MARKER;
        } else {
            $guarded = self::CLOSE_MARKER;
            $position = strrpos($injected, $guarded);
        }
        if ($position !== false) {
            $offset = $at + $position;
            $after = $offset + strlen($guarded);
            $this->markerSites[$after] = [
                'offset' => $offset + strlen(self::MARKER_BEGIN),
                'length' => strlen($guarded) - strlen(self::MARKER_BEGIN.self::MARKER_END),
                'close_tag_after' => $edit['close_tag_after'] ? $end : null,
            ];
        }
    }

    protected function parseToken($token)
    {
        if ($token[0] === T_INLINE_HTML) {
            $this->inlineStart = $this->inlineOffsets[$this->inlineIndex++];
            $this->replacements = [];
        }
        return parent::parseToken($token);
    }

    // Follow Blade's actual replacement cursor, not the regexp match offset.
    // Map the replacement offsets back through earlier edits in this chunk
    // and through the precompiler to the stock precompiler input.
    protected function replaceFirstStatement($search, $replace, $subject, $offset)
    {
        $at = strpos($subject, $search, $offset);
        if ($at !== false) {
            if (preg_match('/^\x1e(\d+)\x1f/', $replace, $sentinel)) {
                $original = $at;
                foreach (array_reverse($this->replacements) as [$position, $size, $delta]) {
                    if ($original >= $position + $size) {
                        $original -= $delta;
                    }
                }
                $start = $this->inlineStart + $original;
                $end = $start + strlen(rtrim($search, " \t"));
                $id = (int) $sentinel[1];
                $sourceEnd = $this->origin($end - 1) + 1;
                $this->statements[$id][] = [$this->origin($start), $sourceEnd];
                if (!empty($this->statementCloseTags[$id])) {
                    $this->closeTags[$sourceEnd] = true;
                }
            }
            $this->replacements[] = [$at, strlen($replace), strlen($replace) - strlen($search)];
        }
        return parent::replaceFirstStatement($search, $replace, $subject, $offset);
    }

    public function origin(int $position): int
    {
        return MarkerPrecompiler::origin($position, $this->edits);
    }

    protected function compileStatement($match)
    {
        $escaped = str_starts_with($match[1], '@');
        $name = $escaped ? substr($match[1], 1) : $match[1];
        if (!$escaped && !isset($this->customDirectives[$name]) && !method_exists($this, 'compile'.ucfirst($name))) {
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
        if ($this->traceCloseTags) {
            // Trace the real stock replacement, not the sentinel. Some
            // directives finish with literal bytes (e.g. @class's quote)
            // or defer all code to the footer (e.g. @extends).
            $compiled = parent::compileStatement($match);
            $tokens = token_get_all($compiled);
            $last = end($tokens);
            $this->statementCloseTags[array_key_last($this->statements)] =
                is_array($last) && $last[0] === T_CLOSE_TAG;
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
        // Find PHP block boundaries with Zend's tokenizer, not by looking for
        // a closing-tag spelling in the bytes of a guard.
        $guards = [];
        $at = 0;
        $start = null;
        foreach (token_get_all($source) as $token) {
            $bytes = is_array($token) ? $token[1] : $token;
            if (is_array($token) && $token[0] === T_OPEN_TAG) {
                $start = $at;
            }
            $at += strlen($bytes);
            if (is_array($token) && $token[0] === T_CLOSE_TAG && $start !== null) {
                $block = substr($source, $start, $at - $start);
                if (preg_match('~\A<\?php if(\(.*\)):\s*\?>\z~s', $block, $guard)) {
                    $guards[$at] = [$start, $guard[1]];
                }
                $start = null;
            }
        }
        $pattern = '~'.preg_quote(self::CLOSE_MARKER, '~')
            .'<\?php (break|continue)(?: (\d+))?; \?>~';
        preg_match_all($pattern, $source, $matches, PREG_SET_ORDER | PREG_OFFSET_CAPTURE);
        for ($i = count($matches) - 1; $i >= 0; --$i) {
            $match = $matches[$i];
            [$bytes, $at] = $match[0];
            $start = $at;
            $end = $at + strlen($bytes);
            $args = isset($match[2]) ? '('.$match[2][0].')' : null;
            if (isset($guards[$at]) && substr($source, $end, strlen(self::MARKER_END)) === self::MARKER_END) {
                [$start, $args] = $guards[$at];
                $end += strlen(self::MARKER_END);
            }
            $source = substr_replace($source, $this->record(['directive', $match[1][0], $args, $this->loweredExits[$i] ?? null]), $start, $end - $start);
        }
        return $source;
    }

    public function sequence(string $source): array
    {
        $this->statements = $this->statementCloseTags = [];
        $this->forElseCounter = 0;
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

// Use compiled capture directives, including component tags lowered by
// Blade, and native marker insertions in the same prepared coordinates.
function captureSites(array $sequence, array $edits): bool
{
    $open = array_fill_keys(['section', 'push', 'pushif', 'pushonce', 'prepend',
        'prependonce', 'component', 'componentfirst', 'componentslot', 'slot', 'fragment', 'capture', 'lang'], true);
    $close = array_fill_keys(['endsection', 'stop', 'show', 'append', 'overwrite',
        'endpush', 'endpushif', 'endpushonce', 'endprepend', 'endprependonce',
        'endcomponent', 'endcomponentfirst', 'endcomponentclass', 'endcomponentslot', 'endslot', 'endfragment', 'endcapture', 'endlang'], true);
    $active = 0;
    $sites = array_column($edits, 'match_source');
    $sites = array_column($sites, 0);
    sort($sites);
    $site = 0;
    foreach ($sequence as $token) {
        if ($token[0] !== 'directive' || !isset($token[3][0])) {
            continue;
        }
        [, $name, $args, [$at, $end]] = $token;
        while (isset($sites[$site]) && $sites[$site] < $at) {
            if ($active > 0) {
                return true;
            }
            ++$site;
        }
        if (isset($close[$name])) {
            $active = max(0, $active - 1);
        } elseif (isset($open[$name]) && !inlineCapture($name, $args)) {
            ++$active;
        }
        while (isset($sites[$site]) && $sites[$site] < $end) {
            if ($active > 0 && !isset($open[$name]) && !isset($close[$name])) {
                return true;
            }
            ++$site;
        }
    }
    return $active > 0 && isset($sites[$site]);
}

function inlineCapture(string $name, ?string $args): bool
{
    if ($name === 'lang') {
        // Blade starts a translation buffer only for bare @lang or when
        // the expression starts with a replacement array.
        return $args !== null && !str_starts_with($args, '([');
    }
    if ($args === null || !in_array($name, ['section', 'slot', 'push', 'prepend'], true)) {
        return false;
    }
    $depth = 0;
    $inContent = false;
    $content = [];
    $thirdArg = false;
    foreach (token_get_all('<?php '.$args) as $token) {
        if ($depth === 1 && ($token === ',' || $token === ')')) {
            if ($inContent || $token === ')') {
                $thirdArg = $token === ',';
                break;
            }
            $inContent = true;
            continue;
        }
        if ($inContent && (!is_array($token) || !in_array($token[0], [T_WHITESPACE, T_COMMENT, T_DOC_COMMENT], true))) {
            $content[] = $token;
        }
        if ($token === '(' || $token === '[' || $token === '{') {
            ++$depth;
        } elseif ($token === ')' || $token === ']' || $token === '}') {
            --$depth;
        }
    }
    // Dynamic content can evaluate to the value that starts a buffer.
    // Count those cases conservatively when the trace cannot know the value.
    if (!$inContent) {
        return false;
    }
    if ($name === 'slot' && !$thirdArg) {
        return true;
    }
    if (count($content) !== 1 || !is_array($content[0])) {
        return false;
    }
    [$kind, $value] = $content[0];
    $stack = $name === 'push' || $name === 'prepend';
    return match ($kind) {
        T_CONSTANT_ENCAPSED_STRING => !$stack || strlen(ltrim($value, 'bB')) > 2,
        T_LNUMBER, T_DNUMBER => true,
        T_STRING => in_array(strtolower($value), $stack ? ['null', 'true', 'false'] : ['true', 'false'], true),
        default => false,
    };
}

final class CorpusComponentTags extends Illuminate\View\Compilers\ComponentTagCompiler
{
    public function __construct(BladeCompiler $blade, private Illuminate\View\Factory $views)
    {
        parent::__construct([], [], $blade);
    }

    public function componentClass(string $component)
    {
        return match ($component) {
            'wp66-class' => 'App\View\Components\Wp66Class',
            'dynamic-component' => Illuminate\View\DynamicComponent::class,
            default => $this->guessAnonymousComponentUsingNamespaces($this->views, $component)
                ?? $this->guessAnonymousComponentUsingPaths($this->views, $component)
                ?? 'components.'.$component,
        };
    }
}

final class MarkerPrecompiler extends SupportMorphAwareBladeCompilation
{
    public static array $edits = [];

    protected static function replaceMatchIfNotInsideAHtmlTag(string $template, int $position, string $pattern, string $found, string $prefix, string $suffix): string
    {
        $output = parent::replaceMatchIfNotInsideAHtmlTag($template, $position, $pattern, $found, $prefix, $suffix);
        if ($output !== $template) {
            preg_match($pattern, substr($template, $position), $match);
            $end = $position + strlen($match[0]);
            [$at, $removed, $bytes, $kind] = match (true) {
                $prefix !== '' => [$position, 0, $prefix, 'open'],
                $suffix !== '' => [$end, 0, $suffix, 'close'],
                default => [$position, strlen($match[0]), $found, 'exit'],
            };
            $matchSource = [self::origin($position, self::$edits), self::origin($end - 1, self::$edits, true)];
            $source = $kind === 'exit' ? $matchSource : array_fill(0, 2,
                $kind === 'open' ? $matchSource[0] : $matchSource[1]);
            self::$edits[] = [
                'match_source' => $matchSource,
                'source' => $source,
                'input' => [$at, $at + $removed],
                'output' => [$at, $at + strlen($bytes)],
                'kind' => $kind,
                'bytes' => $bytes,
                'close_tag_after' => str_ends_with($bytes, '?>'),
            ];
        }
        return $output;
    }

    public static function origin(int $position, array $edits, bool $after = false): int
    {
        for ($i = count($edits) - 1; $i >= 0; --$i) {
            [[$start, $end], [, $outEnd]] = [$edits[$i]['input'], $edits[$i]['output']];
            if ($position >= $outEnd) {
                $position -= $outEnd - $end;
            } elseif ($position >= $start) {
                // A rewritten byte has an authored anchor but no authored
                // identity. Only surviving directive bytes are traced.
                return $edits[$i]['source'][(int) ($after && $position + 1 === $outEnd)];
            }
        }
        return $position + (int) $after;
    }

    public static function simulate(string $source): string
    {
        self::$edits = [];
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
$plain->precompiler(fn ($source) => $plain->positions($source, []));
$marked->precompiler(function ($source) use ($marked) {
    $prepared = MarkerPrecompiler::simulate($source);
    return $marked->positions($prepared, MarkerPrecompiler::$edits, $source);
});

if (defined('OXBLADE_TRACE_LIBRARY')) {
    return;
}

// Promote PCRE compilation warnings so the standalone oracle can identify
// the same failures as the mounted app's exception handler.
set_error_handler(static function (int $severity, string $message, string $file, int $line): bool {
    if (str_starts_with($message, 'preg_match(): Compilation failed:')) {
        throw new ErrorException($message, 0, $severity, $file, $line);
    }
    return false;
});

function nativePrecompilerResult(Closure $run): ?string
{
    try {
        $run();
        return null;
    } catch (Throwable $e) {
        return nativePrecompilerError($e) ?? throw $e;
    }
}

if (($argv[1] ?? '') === 'precision') {
    // Compare the explicit simulation entry point against the real registered
    // hook in an otherwise stock Blade compiler. Capture precompiled source
    // at the precompiler boundary, before later passes can hide a difference.
    $files = new Filesystem;
    $app = new Illuminate\Container\Container;
    Illuminate\Container\Container::setInstance($app);
    $native = new ProjectionBlade($files, sys_get_temp_dir());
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
        $simulatedError = nativePrecompilerResult(fn () => $marked->compileString($source));
        $nativeError = nativePrecompilerResult(fn () => $native->compileString($source));
        if ($simulatedError !== null || $nativeError !== null) {
            echo json_encode($simulatedError === $nativeError
                ? ['native_precompiler_error' => $nativeError]
                : ['simulation_error' => $simulatedError, 'native_error' => $nativeError],
                JSON_THROW_ON_ERROR), PHP_EOL;
            continue;
        }
        echo json_encode($simulated === $nativeBytes ? null : [
            'simulation' => $simulated, 'native' => $nativeBytes,
        ], JSON_THROW_ON_ERROR), PHP_EOL;
    }
    exit;
}

if (in_array($argv[1] ?? '', ['sites', 'input-corpus'], true)) {
    // Capture at the entry of the registered morph precompiler. The
    // standalone corpus has no app boot hooks or installed component classes.
    $app = new Illuminate\Container\Container;
    Illuminate\Container\Container::setInstance($app);
    $inputCompiler = new TracingBlade(new Filesystem, sys_get_temp_dir());
    $app->instance('blade.compiler', $inputCompiler);
    $inputCompiler->if('disk', static fn ($value) => $value);
    $prepared = '';
    SupportMorphAwareBladeCompilation::registerPrecompilers();
    observeMorphInput($inputCompiler, static function (string $value) use (&$prepared): string {
        $prepared = $value;
        return ''; // Don't execute generated PHP or require view dependencies.
    });

    while (($line = fgets(STDIN)) !== false) {
        $row = json_decode($line, true, flags: JSON_THROW_ON_ERROR);
        $source = is_array($row) ? $row['authored'] : $row;
        $inputCompiler->compileString($source);
        $error = ($argv[1] === 'sites')
            ? nativePrecompilerResult(fn () => MarkerPrecompiler::simulate($prepared))
            : null;
        echo json_encode([
            'authored' => $source,
            'rust_equivalent' => $row['rust_equivalent'] ?? null,
            'input_deviation' => $row['input_deviation'] ?? null,
            'prepared' => $prepared,
            'edits' => $argv[1] === 'sites' && $error === null ? MarkerPrecompiler::$edits : null,
            'native_precompiler_error' => $error,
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
        $difference = $before === $after ? null : [$before, $after];
        $result = ($argv[1] ?? '') === 'corpus'
            ? ['tokens' => $difference, 'capture' => captureSites($before, MarkerPrecompiler::$edits)]
            : $difference;
        echo json_encode($result, JSON_THROW_ON_ERROR), PHP_EOL;
    } catch (Throwable $e) {
        $nativeError = nativePrecompilerError($e);
        echo json_encode($nativeError === null ? ['error' => $e->getMessage()]
            : ['native_precompiler_error' => $nativeError], JSON_THROW_ON_ERROR), PHP_EOL;
    }
}
