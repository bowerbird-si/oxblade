# WP43 phase 2: Directive argument labels

2026-12-05. Implements the labels section of [WP43](wp43.md).

Registered inline and block callbacks can read argument labels and spans in source
order. A label does not bind a name, select a parameter, or change evaluation order.
The callback decides how to interpret it. A duplicate label is another argument.

The registered custom-directive parser uses the call parser's label grammar and
existing `NamedArgument` AST. The evaluator keeps the top-level expressions beside
their evaluated values in `directive_arguments`. The callback borrows the backing
storage without cloning labels or allocating metadata. The private representation
changes, but the callback view retains the size and alignment of a slice reference.
The positional accessors and renderer use the same value evaluation as before.
Spans refer to compiled source, including the label and colon when present.

Regions are not on this phase's base. Once #52 lands, both region opener evaluation
sites can use `directive_arguments` and expose its `DirectiveArgs` view. The region
opener parser can reuse `labeled_arguments`.

The checker remains positional and checks the value expression of a labeled argument.
Label-specific validation would need a separate signature contract for accepted names
and a duplicate policy. This phase intentionally does not define either.
