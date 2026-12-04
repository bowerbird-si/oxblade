# WP19 diff rehearsal

Six of 69 changed-view instances conflicted (8.7%), with one conflict hunk in each.
Six of the 20 edited view instances conflicted (30%). The script deliberately put a
hand edit on a line replaced or removed by PHP whenever it could identify one.
These figures describe that mix of edits.

The sample is the ten most recent non-merge commits dated October 4 through December 4,
2026, that touched `resources/views/**/*.blade.php` in the supplied Nomad history. For
each commit the script migrated every view from its parent, then edited up to three
views. It appended a Blade comment to a uniquely identifiable line changed by PHP
and prefixed up to two other changed views with independent Blade comments. Two
commits only added views, so their runs had no old files to hand-edit. All 20 edit
markers survived. All ten second runs returned the same exit status and left bytes
and modification times unchanged, including the conflict markers.

| Nomad commit | Changed views | Hand-edited views | Conflicted views | Overlapping change |
| --- | ---: | ---: | ---: | --- |
| `0148cf46b` | 6 | 3 | 1 | `auth/confirm-password`: passkey support changed the opening auth layout and title. |
| `776244136` | 2 | 2 | 1 | `dashboard/admin/brand-kit`: Meridian lint fixes added table captions. |
| `99840c2a2` | 33 | 3 | 1 | `best-time/index`: the two-column wrapper gained the `is-cols` class. |
| `85de78afe` | 3 | 3 | 1 | `components/cities/score-categories`: the factor-score explanation changed with the new weighting. |
| `dc73d6091` | 3 | 2 | 0 | |
| `686704a25` | 8 | 3 | 1 | `mcp/oauth/approve`: the consent screen updated its app identification and privacy link. |
| `e3e20ebfd` | 3 | 0 | 0 | |
| `a37b442d1` | 6 | 0 | 0 | |
| `da0f163b3` | 4 | 3 | 1 | `pages/privacy`: the policy date and text changed for the connector launch. |
| `35d49f8dc` | 1 | 1 | 0 | |
| **Total** | **69** | **20** | **6** | |

From the oxblade checkout, build once and run the rehearsal against a local Nomad
checkout that contains these revisions.

```sh
CARGO_TARGET_DIR=target/wp19 nice -n 10 cargo build -p oxblade-cli -j 6
python3 crates/oxblade-cli/tests/replay_nomad.py target/wp19/debug/oxblade /path/to/nomad
python3 crates/oxblade-cli/tests/replay_git_fixture.py target/wp19/debug/oxblade
```

The Git fixture separately checks a tracked mapping change with identical PHP,
an exact rename carrying hand edits, a deletion, and an unchanged second run.
The public corpus check migrated all 879 templates from the [pinned corpus manifest](https://raw.githubusercontent.com/roderio/blade-rs/ad48e71/corpus/sources.toml)
twice. The 1,758 template and skeleton files and the JSON reports matched byte for byte.
All 879 generated Rust skeletons also passed `cargo check` with oxblade's derive
feature enabled.

The separate migration of the complete Nomad tree at `0148cf46b` found 493 views.
It converted 13,699 constructs and left 1,221 TODOs. The report listed 253
application work items, with 68 located PHP definitions.
