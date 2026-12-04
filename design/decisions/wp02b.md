# WP02b Blade conformance corpus

The corpus uses the Laravel 13.39.0 PHP oracle pinned in `conformance/php/composer.lock`.
Laravel's Blade tests were absent from the installed framework. The directive
matrix follows `BladeCompiler::compileStatements` and the compiler concerns in
`Illuminate/View/Compilers/Concerns`. The nesting and state fixtures also follow
the factory's `ManagesLayouts`, `ManagesLoops`, and `ManagesStacks` concerns.
The component matrix covers the template-facing legacy directives, `@props` and
`@aware`. `@endComponentClass` is an internal class-component compiler step.
The spec defers `@fonts` until the Rust framework supports it.

## Corrected Rust fixture sources

| Case | Correction |
| --- | --- |
| `examples/a02-missing-values-and-defaults` | Read the mixed-key PHP array through `arr::get(meta, 'title')` with the original coalescing default. The fixture supplies an empty list, which requires an integer for direct Rust indexing. |
| `spec-syntax/06-header` | Use `None` in the breadcrumb tuple and Rust `in` loops in the header and schema view. The schema loop uses integer positions into the breadcrumb list. |
| `spec-syntax/11-alpine` | Preserve Alpine's JavaScript `===` exactly inside the literal HTML attribute. |
| `spec-syntax/13-ico` | Coalesce optional icon props to empty strings before strict string comparisons. Both PHP branches reject a missing prop. |

## CSRF and method fields

Laravel's `csrf_field()` and `method_field()` in
`Illuminate/Foundation/helpers.php` construct an `HtmlString` after concatenating
the token or method into the input. The PHP oracle therefore emits the token
fixture's literal `value="token<&""` bytes. The escaping difference belongs to
the Rust renderer under the current byte-parity spec. The token is controlled
by session state. The method case uses a fixed synthetic value to show the
same rule. The fixtures preserve the PHP output.

Laravel compiles the switch opening and its first case into a single PHP tag.
A no-break space at that boundary reaches PHP source as part of an identifier,
so `compiler-whitespace/switch-no-break-space` expects a `ParseError`.

## Verification

The PHP generator completed all 930 cases with zero failures. A later
read-only oracle check also passed all 934 cases, including four extension
fixtures added concurrently by WP14.

The final Rust runner build completed against the shared checkout.
The report includes the concurrently added WP14 fixtures.

| Group | Cases | Rust passed | Rust failed |
| --- | ---: | ---: | ---: |
| `compiler` | 119 | 108 | 11 |
| `compiler-whitespace` | 511 | 495 | 16 |
| `directives` | 86 | 84 | 2 |
| `encoding` | 39 | 39 | 0 |
| `examples` | 61 | 59 | 2 |
| `extensions` (WP14) | 4 | 4 | 0 |
| `spec-by-example` | 19 | 19 | 0 |
| `spec-syntax` | 16 | 15 | 1 |
| `whitespace` | 79 | 79 | 0 |
| **Total** | **934** | **902** | **32** |

### Rust failures

Braced lists in case names expand to the exact failing fixture IDs.

| Cases | Observed difference |
| --- | --- |
| `compiler/directive-mixed-case-custom-directives-remain-literal` | Laravel leaves `@WEEKEND` literal. Rust recognizes it as the registered lower-case condition and requires its closing directive. |
| `compiler/layout-empty-and-zero-sections` | Laravel's trimmed section check treats the string `'0'` as empty. Rust skips that `@sectionMissing` branch. |
| `compiler/literal-at-{alpine,html-attribute,html-comment,if-body,script,style,text}-mixed` | PHP compiles the escaped echo nested inside `@@unknown(@{{ inner }})` in its echo pass. Rust leaves its leading `@` intact. |
| `compiler/literal-at-ascii-word-boundaries` | Rust leaves `a@if (true)` literal. Laravel's regex can restart at the second at sign in `a@@if` and replace the first matching statement text earlier in the template. |
| `compiler/method-field-uses-oracle-bytes`, `directives/csrf-token` | Rust HTML-escapes the values that the Laravel helpers interpolate directly. |
| `compiler-whitespace/{extends,extends-first}-{crlf,double-lf,inline,mixed-case,no-break-space,padded-crlf,tab}` | Rust loses one newline before the layout output. Laravel's footer appends a newline before the layout render. |
| `compiler-whitespace/section-parent-no-break-space` | The byte preceding the inherited section differs. Laravel emits a newline where Rust emits the UTF-8 no-break space. |
| `compiler-whitespace/switch-no-break-space` | The compiled PHP switch fails to parse. Rust accepts and renders it. |
| `directives/paginated-links`, `examples/m02-pagination` | The runner passes paginator maps to Rust. The map method dispatch lacks `on_each_side` and `first_item`. |
| `examples/f02-fluent-strings` | Rust has no `append` method for the string receiver. |
| `spec-syntax/06-header` | The Rust fixture adapter generates `https://example.test/` for `route('home')`, while the PHP oracle emits `https://example.test`. The first difference is the slash in the breadcrumb link. |
