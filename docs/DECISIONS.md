# Decisions

Choices the spec left open, and why they were made. Newest last. Each entry: date, work package, decision,
reason.

- **2026-12-04, setup.** The repository starts private under `bowerbird-si`; CI runs on GitHub-hosted
  runners (the owner). Crates are `oxblade`, `oxblade-macros`, `oxblade-laravel`, `oxblade-cli` and
  `oxblade-mail`; nothing is published before the owner's go.
- **2026-12-04, setup.** The engine starts as an AST interpreter over a resolved tree. The spec's M0
  comparison with a compiled instruction list happens once the renderer exists (WP09); the simpler design
  stays unless the other is clearly faster.
