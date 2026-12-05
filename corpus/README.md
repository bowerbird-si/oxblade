# Upstream Blade corpus

This opt-in suite tests the migration CLI and renderer on pinned Blade templates from real Laravel
apps, packages and starter kits. Only the manifest and counts are committed. The source views stay in
ignored shallow, sparse checkouts under `target/corpus/`. The suite never installs or boots the
upstream applications.

Use Linux with Git, Python 3.11+, prlimit, bubblewrap with unprivileged user namespaces, Rust and PHP 8.4 with
the Laravel oracle's extensions. Install the oracle from its existing Composer lockfile.

```sh
composer install --working-dir=conformance/php --no-interaction --no-progress --prefer-dist
export CARGO_TARGET_DIR="$PWD/target" PCRE2_SYS_STATIC=1
cargo build --locked -j 4 -p oxblade-cli --bin oxblade
cargo build --locked -j 4 -p oxblade-conformance --features render --example corpus
scripts/corpus fetch
scripts/corpus test
```

By default four projects run concurrently. Each migration, compile or render worker has a 10-second
wall-clock limit and an 8 MiB output limit. The PHP oracle runs without project data, packages or
application registrations. It uses a sandbox with no network or access to the user's files. Its
only writable filesystem is a 32 MiB `/tmp`. The read-only `/dev` still exposes the usual device
nodes but does not permit file creation, including in `/dev/shm`. Views
that require missing data, classes, routes or registrations are counted as oracle skips. Where
possible, anonymous components are invoked as empty tags so they receive their default props,
attribute bag and slot. The reported byte comparison count includes only pairs that actually
rendered on both sides, including mismatches.

Per-project counts ratchet against `baseline.json`. A rise in failures, a loss of clean migrations or
byte evidence, and an unreviewed pin or file-count change all fail the check. Diagnostics and the
observed counts go to `target/corpus-results/`. Run `scripts/corpus test --update-baseline` and review
the diff when tighter counts or changed pins are intentional. The baseline does not claim that every
view can be migrated or rendered today.

Run the harness's small unit tests with `python3 -B -m unittest discover -s corpus`.
`CORPUS_PHP` and `CORPUS_BWRAP` can select nondefault executable paths for local runs.

The package workflow runs on relevant pull requests and can be dispatched manually. The package
kit owns the central daily run, so this repository does not schedule another one.
