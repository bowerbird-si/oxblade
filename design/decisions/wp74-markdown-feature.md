# WP74: Make the Markdown string helpers optional

The formatting bridge opts into format-core's `random` feature explicitly to keep the existing
random and identifier helpers. Oxblade exposes and enables `markdown` by default so existing default
builds keep their Markdown output and public Rust API.

With `markdown` disabled, the static functions and string methods are absent from both formatting
dispatch and checker signatures. This follows the engine's existing handling of unknown calls and
leaves room for an application to register its own helper. Laravel, the CLI and the conformance
runner still use oxblade's defaults. Mail uses its own CommonMark parser in production and explicitly
requests oxblade's Markdown helpers for its test dependency.

CI checks the standalone core graph in isolation because workspace feature unification can pull in
Markdown through another crate.
