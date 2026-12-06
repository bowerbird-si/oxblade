Laravel 13.39.0 outputs `<stored>@parent</stored><fallback>@parent</fallback>` with no final newline.

Laravel uses `--parent--holder--` as its internal escape placeholder and rewrites it in
both a stored section and a missing-section fallback. Oxblade preserves the literal
text when the producer and consumer share a `RenderState::with_shared_sections()`.
