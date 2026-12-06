Laravel 13.39.0 outputs `@__raw_block_0__{!! $payload !!}` with no final newline.

With no separator before the raw echo, Laravel leaks its internal raw-block placeholder
and leaves the echo uncompiled. Oxblade renders the verbatim body and the trusted HTML.
The value comes from fixture data because an oxblade string literal is not trusted HTML.
