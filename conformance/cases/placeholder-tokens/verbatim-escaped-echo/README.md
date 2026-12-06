Laravel 13.39.0 outputs `@__raw_block_0__{{ 'b' }}` with no final newline.

With no separator before the echo, Laravel leaks its internal raw-block placeholder
and leaves the echo uncompiled. Oxblade renders the verbatim body and the echo.
