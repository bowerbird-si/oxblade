# Migration rename tables and presets

The migration CLI extends WP52's `[extensions]` with a separate, optional rename table. Each
directive entry replaces the exact source name once. Argument bytes stay intact unless the
entry requests PHP translation. One-based map positions allow a generated call to require a map
even when the source array is empty or has only positional entries. Other arrays retain the
existing PHP expression rules.

Recognize source tag namespaces with the lossless Blade lexer. Use its source spans and the
existing component attribute translator rather than a global text replacement. Keep tag
suffixes, slots, whitespace and literal client attributes. No migrations use this logic until
a rename is configured.

Resolve presets into the same table used by app entries. App entries win for the same key.
Diff replay resolves each revision's config separately and applies an explicit CLI preset to
both. The Livewire preset is a set of renames, not a component class or application converter.
Oxwire exposes the receiver as `this`, which is already the result of the CLI's member access
translation. There is no Livewire-specific receiver rule.

Check the CLI's output against target-shaped Rust registrations and pinned view excerpts.
The bare Laravel oracle has no Livewire registration and stays unchanged.
