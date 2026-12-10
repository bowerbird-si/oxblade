Laravel 13.39.0 outputs `x z &lt;?php endif; ?&gt;\nz &lt;?php endif; ?&gt; A\n`.

Laravel's `BladeCompiler::compileStatements()` scans raw template text before
`compileEchos()` parses echoes, so a directive spelling inside a quoted `{{ … }}`
string literal is rewritten to compiled PHP source (`<?php endif; ?>`) and then
HTML-escaped by `e()`. Oxblade parses echoes before statements and does not emit
PHP source for built-in or custom Rust directives, so the quoted string stays
literal (issue #174).
