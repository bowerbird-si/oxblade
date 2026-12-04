<?php

return [
    'body' => <<<'MARKDOWN'
# Your résumé — 東京

Welcome to **Oxblade**. Here's a [link](https://example.test/?a=1&b=2 "Open") and an ![image & café](https://example.test/caf%C3%A9.png "Preview").

## Items

- one
- two
  - nested

3. three
4. four

> A quotation
> on two lines.

```rust
let sample = "<b>🦀</b>";
```

Inline `<tag>` and "quotes", then a hard break\
and a second line.

<div class="break-all">
  <strong>Raw HTML &amp; Unicode: naïve 日本語</strong>
</div>

---

### Footer note
MARKDOWN,
    'table' => <<<'MARKDOWN'
| Left | Center | Right | Default |
| :--- | :----: | ----: | ------- |
| é    | **2**  | 3     | a \| b  |
| 短い |        |       |         |
MARKDOWN,
    'header-only-table' => "A | B\n---|---",
    'loose-list' => "- alpha\n\n  paragraph\n\n- beta\n\n> 2. ordered\n> 3. next",
    'links' => <<<'MARKDOWN'
[blocked](javascript:alert%281%29) ![blocked](vbscript:foo) [file](file:///tmp/x)

![data](data:image/png;base64,AAAA) [other data](data:text/html;base64,AAAA)

[Unicode](https://example.test/東京?q=café) <team@example.test>

'double "quotes"' &copy; &#39; &apos; &quot; <https://example.test/>
MARKDOWN,
    'raw' => <<<'MARKDOWN'
<article>
  <input disabled>
</article>

Raw inline <span title="&quot;">HTML</span>, then <br />.

<!-- untouched -->
MARKDOWN,
    'link-titles-and-alt' => <<<'MARKDOWN'
[relative](<folder name/file> 'A "quote"') [empty](<> "") ![**bold** and `code`][image]

[image]: <https://example.test/東京.png> "A & B"

![lines
second <em>third</em>](https://example.test/x)

[blocked](JAVASCRIPT:alert%281%29 "Blocked title") [allowed](data:image/webp;base64,AAAA)
MARKDOWN,
    'raw-only' => '<section>Raw HTML</section>',
    'whitespace' => "lead\r\nnext  \r\nlast\r\n\r\n    indented\r\n",
    'empty' => '',
];
