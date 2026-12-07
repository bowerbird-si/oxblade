<?php

use Livewire\Features\SupportMorphAwareBladeCompilation\SupportMorphAwareBladeCompilation;

function nativePrecompilerError(Throwable $error): ?string
{
    do {
        if (str_starts_with($error->getMessage(), 'preg_match(): Compilation failed:')) {
            foreach ($error->getTrace() as $frame) {
                if (($frame['class'] ?? null) === SupportMorphAwareBladeCompilation::class
                    && $frame['function'] === 'replaceMatchIfNotInsideAHtmlTag') {
                    return $error->getMessage();
                }
            }
        }
    } while (($error = $error->getPrevious()) !== null);

    return null;
}

// Replace only the registered morph hook, preserving its position relative to
// every other precompiler (including Livewire's tag precompiler).
function observeMorphInput($compiler, Closure $observe): void
{
    $hooks = Livewire\invade($compiler)->precompilers;
    foreach ($hooks as $index => $hook) {
        if ($hook instanceof Closure && (new ReflectionFunction($hook))->getClosureScopeClass()?->getName()
            === Livewire\Features\SupportMorphAwareBladeCompilation\SupportMorphAwareBladeCompilation::class) {
            $hooks[$index] = static fn (string $source): string => $observe($source, $hook);
            Livewire\invade($compiler)->precompilers = $hooks;
            return;
        }
    }
    throw new LogicException('The native morph precompiler hook was not registered');
}
