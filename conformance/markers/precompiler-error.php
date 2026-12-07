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
