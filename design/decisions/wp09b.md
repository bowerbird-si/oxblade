# WP09b Laravel 13 compiler parity

The Laravel 13 oracle in `conformance/php` sets the byte expectations. No
expected output files changed.

- **Layout footers.** Laravel's `BladeCompiler::addFooters` appends an LF before
  the first layout render. Preserve it when the compiled view body ends in
  literal output. A final PHP closing tag consumes it when adjacent, including
  when a trailing CR combines with the appended LF. This also accounts for the
  newline before inherited section content in the no-break-space fixture.
- **Section presence.** Laravel tests `empty(trim(yieldContent(...)))` for
  `@sectionMissing` and its inverse for `@hasSection`. Both an empty string
  and exactly `"0"` after PHP's byte-wise trim count as missing. Template
  expressions keep their strict Rust semantics.
- **Switch prefix.** The gap between `@switch` and the first case is inside
  the PHP tag. Bare non-ASCII whitespace there produces an identifier instead
  of PHP whitespace and causes a parse error. Unicode whitespace inside a PHP
  comment or string has no such effect.
- **Literal at-signs.** The echo pass processes the remaining arguments of an
  escaped statement, so an escaped echo inside those arguments still loses
  its leading at-sign. Blade also discovers statements with an ASCII word
  boundary check and replaces each match by spelling from its previous
  replacement offset. That can select an earlier spelling after a word when
  discovery starts at the second at-sign of a doubled pair.
- **Registered names.** Blade's custom directives and condition forms match
  exact registered spellings. Built-in compiler methods still match without
  regard to ASCII case.
- **Form helpers.** Laravel's `csrf_field()` and `method_field()` construct
  an `HtmlString` after interpolating their arguments directly into the
  hidden input. `@csrf`, `csrf_field()`, and `@method` emit those same
  bytes. The token comes from the session and the method comes from the
  template expression. The ordinary echo escaping rules still apply to plain
  template values.

The conformance adapter maps lexical, template parse, and expression syntax
diagnostics to Laravel's `ParseError` category so expected failures use the
same comparison as expected HTML. The WP01 control-flow fixture spells its
custom condition forms exactly as registered. Its AST snapshot is unchanged.

## Verification

The shared conformance corpus went from 911 passes and 33 failures to 943 passes
and one failure across 944 cases. All 28 WP09b cases pass. The final count also
includes component and adapter fixes from the parallel work packages. The sole
remaining failure is `examples/f02-fluent-strings`, which needs the upstream
string `append` method. Six read-only PHP fixture checks passed.
The foundation, renderer, and WP09b integration suites passed all 37 focused
tests. Clippy passed with warnings denied for those targets and the
conformance runner.
