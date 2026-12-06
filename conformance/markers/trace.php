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

    public string $prepared = '';
    public array $markerSites = [];

    private array $origins = [];
    private array $inlineOffsets = [];
    private array $loweredExits = [];
    private int $inlineIndex = 0;
    private int $inlineStart = 0;
    private array $replacements = [];

    public function positions(string $prepared, array $edits): string
    {
        $this->prepared = $prepared;
        $this->markerSites = [];
        $this->origins = $this->inlineOffsets = $this->loweredExits = [];
        $this->inlineIndex = 0;
        $cursor = $shift = 0;
        foreach (array_reverse($edits) as [$at, $old, $head, $kept, $tail]) {
            if ($cursor < $at) {
                $this->origins[] = [$cursor + $shift, $at + $shift, $shift];
            }
            if ($kept === $old) {
                $start = $at + $shift + strlen($head);
                $this->origins[] = [$start, $start + strlen($old), $shift + strlen($head)];
            } else {
                $this->loweredExits[] = [$at, $at + strlen(rtrim($old, " \t"))];
            }
            // The kept slice is authored unless Livewire lowered an exit.
            // Never infer site identity from the bytes of that authored slice.
            $this->recordMarkerSites($head, $at + $shift);
            if ($kept !== $old) {
                $this->recordMarkerSites($kept, $at + $shift + strlen($head));
            }
            $this->recordMarkerSites($tail, $at + $shift + strlen($head.$kept));
            $cursor = $at + strlen($old);
            $shift += strlen($head.$kept.$tail) - strlen($old);
        }
        $this->origins[] = [$cursor + $shift, strlen($prepared), $shift];
        $at = 0;
        foreach (token_get_all($prepared) as $token) {
            if (is_array($token) && $token[0] === T_INLINE_HTML) {
                $this->inlineOffsets[] = $at;
            }
            $at += strlen(is_array($token) ? $token[1] : $token);
        }
        return $prepared;
    }

    private function recordMarkerSites(string $injected, int $at): void
    {
        foreach ([self::OPEN_MARKER, self::CLOSE_MARKER] as $guarded) {
            if (($position = strpos($injected, $guarded)) !== false) {
                $offset = $at + $position;
                $this->markerSites[$offset + strlen($guarded)] = [
                    $offset + strlen(self::MARKER_BEGIN),
                    substr($guarded, strlen(self::MARKER_BEGIN), -strlen(self::MARKER_END)),
                ];
            }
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
                $this->statements[(int)$sentinel[1]][] = [
                    $this->origin($start),
                    $this->origin($end - 1) + 1,
                ];
            }
            $this->replacements[] = [$at, strlen($replace), strlen($replace) - strlen($search)];
        }
        return parent::replaceFirstStatement($search, $replace, $subject, $offset);
    }

    public function origin(int $position): int
    {
        foreach ($this->origins as [$start, $end, $shift]) {
            if ($position >= $start && $position < $end) {
                return $position - $shift;
            }
        }
        throw new RuntimeException("Unmapped directive byte at $position");
    }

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
    $sites = array_column(array_reverse($edits), 0);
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
    public function componentClass(string $component)
    {
        return 'components.'.$component;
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
            self::$edits[] = [$position, $match[0], $prefix, $found, $suffix];
        }
        return $output;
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
    return $marked->positions($prepared, MarkerPrecompiler::$edits);
});

if (defined('OXBLADE_TRACE_LIBRARY')) {
    return;
}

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

if (($argv[1] ?? '') === 'names') {
    while (($line = fgets(STDIN)) !== false) {
        $source = '<main>'.json_decode($line, true, flags: JSON_THROW_ON_ERROR).'</main>';
        $plain->compileString($source);
        $prepared = $plain->prepared;
        MarkerPrecompiler::simulate($prepared);
        $placements = [];
        foreach (array_reverse(MarkerPrecompiler::$edits) as [$at, $old, $head, $kept, $tail]) {
            $kind = $head !== '' ? 'open' : ($tail !== '' ? 'close' : 'exit');
            $placements[] = [$at, $at + strlen($old), $kind];
        }
        echo json_encode([$prepared, $placements], JSON_THROW_ON_ERROR), PHP_EOL;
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
        echo json_encode(['error' => $e->getMessage()], JSON_THROW_ON_ERROR), PHP_EOL;
    }
}
