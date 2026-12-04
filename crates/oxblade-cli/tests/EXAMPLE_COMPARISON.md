# Comparison with the hand-written examples

The WP36 snapshot matches **32 of 63 complete examples** and **42 of 75 Blade fragments** byte for
byte. The previous snapshot matched 34 and 46. Examples 39, 41, 42, 43 and 45 now keep their props and
aware bindings untyped when configuration omits a type. The converter uses PHP string conversion or
truthiness where these bindings need it. The comparison still uses the hand-written typed examples
as its reference.

[WP24's comparison](../../../design/decisions/wp24.md#documentation-example-measurement) and the
earlier WP19 measurement provide the baseline for this comparison.

The default configuration is empty. The snapshot test extracts 63 examples and their component
templates from `design/EXAMPLES.md`, for 75 Blade fragments in total. The
[comparison snapshot](../src/snapshots/oxblade__tests__example_comparison.snap) shows every differing
fragment and its TODO count. WP19 matches **35 of 63 complete examples** and **47 of 75 Blade fragments** byte for byte.
WP06 matched 32 and 44 respectively. The numbers below refer to the examples in source order.

| Examples | Reason for the difference |
| --- | --- |
| 04 | The examples know which inputs are bools and floats. Default migration keeps unknown echo values intact and warns. Supply `[types]` for PHP formatting where needed. |
| 05, 06, 09, 38, 48, 51 | The hand-written templates know the types or domains of the conditions. Migration uses PHP truthiness where the input is unknown, including PHP's treatment of `'0'` and missing values in `empty`. |
| 07 | A numbered switch discriminant preserves PHP's loose equality and keeps Blade's fall-through. |
| 38 | The converter formats guarded match arms on one line and preserves PHP truthiness for unknown values. |
| 18, 19, 21, 23, 24, 27, 37, 43, 50, 55, 61 | The examples assume numeric and string types for their inputs. Migration uses PHP coercion, PHP formatting, and an explicit `format` call for concatenation across unknown types. Unknown arithmetic includes a warning to verify numeric types and integer precision. |
| 25 | Collection `where` with two arguments keeps PHP equality through a predicate. |
| 29 | The converter emits explicit reindexing after a filter. |
| 39, 40, 44, 45 | A required prop or a null default supplies no concrete Rust type. The hand-written components supply those types. |
| 46, 52 | Class-component callables and auth values require app mappings. The default migration leaves a TODO. |
| 63 | Both versions identify I/O, object construction and the class-string lookup. Migration keeps the original PHP and reports the original statement lines. |

This compares generated source. Render equivalence requires the oxblade evaluator, helper registry,
and application data. Review raw HTML provenance, unknown operand types, and PHP bindings used outside
their translated control-flow scope before relying on migrated output.
