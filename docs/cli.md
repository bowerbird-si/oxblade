# CLI reference

The `oxblade` command converts PHP Blade views and language files, replays later view changes
and summarizes migration reports.

```sh
cargo install --locked oxblade-cli --version 0.1.0
```

Run `oxblade --help` or `oxblade <command> --help` for the argument list.

Commands reject symbolic links in destination directory paths and at output files. Updated files
replace regular outputs atomically. An explicit `--report` path selects its own destination and
is subject to the same checks.

## Convert templates

```text
oxblade migrate <src> --out <directory> [--config <file>] [--report <file>] [--diff <old>..<new>]
```

Pass a `.blade.php` file or a directory of views as `<src>`. The command writes `.blade.html` files
and initial `.blade.rs` view-model skeletons beneath the output directory. Review the `TODO` comments
before using the converted views. Existing skeletons are kept.

`--config` specifies the TOML mappings file. If you omit it, the command uses
`oxblade-migrate.toml` in the current directory when present. `--report` writes a JSON report.

```sh
oxblade migrate legacy/views --out resources/views --report migration.json
```

In a Git checkout, pass `--diff OLD..NEW` to replay the upstream PHP Blade changes between two
commits onto views you have already migrated. Use the source and output directories for that
migration. The command exits unsuccessfully if the replay has conflicts.

## Export language files

```text
oxblade lang <src> --out <directory>
```

Pass the Laravel language directory as `<src>`. The command exports the PHP group files at
`<src>/<locale>/<group>.php` to JSON dictionaries and copies the top-level locale JSON files.
Each PHP group file must return a static array.

```sh
oxblade lang legacy/lang --out lang
```

## Read a migration report

```text
oxblade report <json>
```

Pass the JSON file produced by `migrate --report`. The command prints a Markdown summary to
standard output.

```sh
oxblade report migration.json
```
