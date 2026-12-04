# WP19 diff rehearsal

Six of 69 changed-view instances conflicted (8.7%), with one conflict hunk in each.
Six of the 20 edited view instances conflicted (30%). The script deliberately put a
hand edit on a line replaced or removed by PHP whenever it could identify one.
These figures describe that mix of edits.

The sample is the ten most recent non-merge commits dated October 4 through December 4,
2026, that touched `resources/views/**/*.blade.php` in a production Laravel codebase. For
each commit the script migrated every view from its parent, then edited up to three
views. It appended a Blade comment to a uniquely identifiable line changed by PHP
and prefixed up to two other changed views with independent Blade comments. Two
commits only added views, so their runs had no old files to hand-edit. All 20 edit
markers survived. All ten second runs returned the same exit status and left bytes
and modification times unchanged, including the conflict markers.

| Sample commit | Changed views | Hand-edited views | Conflicted views | Overlapping change |
| --- | ---: | ---: | ---: | --- |
| 1 | 6 | 3 | 1 | Passkey support changed the sign-in layout and title. |
| 2 | 2 | 2 | 1 | A markup lint fix added table captions. |
| 3 | 33 | 3 | 1 | A two-column wrapper gained a class. |
| 4 | 3 | 3 | 1 | Explanatory copy changed after a scoring adjustment. |
| 5 | 3 | 2 | 0 |  |
| 6 | 8 | 3 | 1 | A consent screen updated its app identification and privacy link. |
| 7 | 3 | 0 | 0 |  |
| 8 | 6 | 0 | 0 |  |
| 9 | 4 | 3 | 1 | A release updated the privacy policy date and text. |
| 10 | 1 | 1 | 0 |  |
| **Total** | **69** | **20** | **6** | |

From the oxblade checkout, build once and run the rehearsal against a local Laravel
checkout. Pass the revisions you want to replay in order.

```sh
CARGO_TARGET_DIR=target/wp19 nice -n 10 cargo build -p oxblade-cli -j 6
python3 crates/oxblade-cli/tests/replay_view_changes.py target/wp19/debug/oxblade /path/to/laravel-app REVISION [REVISION ...]
python3 crates/oxblade-cli/tests/replay_git_fixture.py target/wp19/debug/oxblade
```

The Git fixture separately checks a tracked mapping change with identical PHP,
an exact rename carrying hand edits, a deletion, and an unchanged second run.
The public corpus check migrated all 879 templates from the [pinned corpus manifest](https://raw.githubusercontent.com/roderio/blade-rs/ad48e71/corpus/sources.toml)
twice. The 1,758 template and skeleton files and the JSON reports matched byte for byte.
All 879 generated Rust skeletons also passed `cargo check` with oxblade's derive
feature enabled.

A separate migration of the complete production codebase found 493 views.
It converted 13,699 constructs and left 1,221 TODOs. The report listed 253
application work items, with 68 located PHP definitions.
