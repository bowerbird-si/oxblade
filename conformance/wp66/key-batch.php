<?php

declare(strict_types=1);

// Boot through record-keys.php. Read trusted, generated pairs from stdin.
use Livewire\Features\SupportCompiledWireKeys\SupportCompiledWireKeys as Keys;
use Livewire\Mechanisms\ExtendBlade\ExtendBlade;

$precompilers = new ReflectionProperty($blade, 'precompilers');
$hooks = $precompilers->getValue($blade);
$replaced = 0;
foreach ($hooks as &$hook) {
    if ($hook instanceof Closure && (new ReflectionFunction($hook))->getClosureScopeClass()?->getName() === Keys::class) {
        $original = $hook;
        $hook = static function ($source) use ($original, &$keyInput) {
            $keyInput = $source;
            return $original($source);
        };
        ++$replaced;
    }
}
unset($hook);
if ($replaced !== 1) {
    throw new RuntimeException('Expected one registered native key precompiler.');
}
$precompilers->setValue($blade, $hooks);
$blade->directive('probe', static fn () =>
    "<?php \$GLOBALS['keys'][] = \\Livewire\\Features\\SupportCompiledWireKeys\\SupportCompiledWireKeys::generateKey('probe'); ?>"
);
config(["livewire.inject_morph_markers" => false, "livewire.smart_wire_keys" => true]);
Livewire\trigger("flush-state");
$extend = app(ExtendBlade::class);
$extend->startLivewireRendering(new RoundTwoPage());
$evaluate = static function ($compiled, $__env) {
    ob_start();
    try {
        eval('?>'.$compiled);
        return ob_get_contents();
    } finally {
        ob_end_clean();
    }
};
while (($line = fgets(STDIN)) !== false) {
    $row = json_decode($line, true, flags: JSON_THROW_ON_ERROR);
    $keyInput = null;
    $GLOBALS['keys'] = [];
    Keys::$loopStack = [];
    Keys::$currentLoop = ['count' => null, 'index' => null, 'key' => null];
    $html = $evaluate($blade->compileString($row['php']), app('view'));
    if ($keyInput === null) {
        throw new RuntimeException('The key precompiler did not receive any input.');
    }
    echo json_encode(
        $row + ['input' => $keyInput, 'html' => $html, 'keys' => $GLOBALS['keys']],
        JSON_THROW_ON_ERROR,
    ), "\n";
}
$extend->endLivewireRendering();
