Laravel 13.39.0 outputs `@__raw_block_0__{!! 'b' !!}` with no final newline.

Laravel leaks its raw-block placeholder before it can compile the echo. Oxblade reaches
the echo and rejects the plain string because a raw echo requires trusted HTML.
The sibling `verbatim-trusted-raw-echo` case shows the successful render with trusted data.
