"""Rehearse Blade view changes against the built oxblade binary."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile

VIEW_ROOT = "resources/views"
VIEW_PATHSPEC = f":(glob){VIEW_ROOT}/**/*.blade.php"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path)
parser.add_argument("repository", type=Path)
parser.add_argument("revisions", nargs="+", help="Commits whose Blade changes to replay, in replay order")
options = parser.parse_args()
binary = options.binary.resolve()
repo = options.repository.resolve()


def git(*args):
    return subprocess.check_output(["git", "-C", repo, *args])


def views_at(revision):
    return git("show", "--format=", "--name-only", "-z", revision, "--", VIEW_PATHSPEC)


def tree_views(revision, folder=VIEW_ROOT):
    entries = git("show", f"{revision}:{folder}").decode().splitlines()[2:]
    for entry in entries:
        path = f"{folder}/{entry}"
        if entry.endswith("/"):
            yield from tree_views(revision, path.rstrip("/"))
        elif entry.endswith(".blade.php"):
            yield Path(path).relative_to(VIEW_ROOT)


def names(raw):
    return [Path(name.decode()).relative_to(VIEW_ROOT) for name in raw.split(b"\0") if name]


def state(out):
    return {
        p.relative_to(out): (hashlib.sha256(p.read_bytes()).digest(), p.stat().st_mtime_ns)
        for p in out.rglob("*") if p.is_file()
    }


def changed_line(patch, relative, lines):
    # Find the first old PHP line removed/replaced by this patch that survived
    # translation byte for byte and occurs only once in the migrated output.
    source = f"{VIEW_ROOT}/{relative}"
    section = patch.split(f"diff --git a/{source} b/{source}\n", 1)
    if len(section) == 1:
        return None
    hunk = section[1].split("\ndiff --git ", 1)[0]
    for line in hunk.splitlines(keepends=True):
        if line.startswith("-") and not line.startswith("--- ") and line[1:].strip():
            if lines.count(line[1:]) == 1:
                return lines.index(line[1:])
    return None


with tempfile.TemporaryDirectory(prefix="oxblade-rehearsal-", dir=binary.parent) as directory:
    scratch = Path(directory)
    total_views = total_edited = total_conflicts = total_hunks = 0
    for revision in options.revisions:
        commit = git("rev-parse", "--verify", "--end-of-options", f"{revision}^{{commit}}").decode().strip()
        old = f"{commit}^"
        case = scratch / commit
        # The CLI resolves file content against Git. Materialize the old inputs
        # outside the source checkout for the initial migration, including renamed/deleted files.
        ancestors = git(
            "show", "--format=", "--name-status", "-z", "--no-renames", commit, "--", VIEW_PATHSPEC
        ).split(b"\0")
        before = names(b"\0".join(path for status, path in zip(ancestors[::2], ancestors[1::2])
                                  if status in (b"M", b"D")))
        changed = names(views_at(commit))
        src, out = case / "old", case / "out"
        src.mkdir(parents=True)
        for relative in tree_views(old):
            path = src / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(git("show", f"{old}:{VIEW_ROOT}/{relative}"))
        subprocess.run([binary, "migrate", src, "--out", out], check=True, capture_output=True)
        patch = git("show", "--format=", "--no-renames", "--unified=0", commit, "--", VIEW_PATHSPEC).decode()
        edited = {}
        # Put one hand edit on a line actually changed by PHP, when such a line is
        # identifiable. Put two others near the start as routine independent edits.
        for relative in before:
            path = out / relative.with_suffix(".html")
            lines = path.read_text().splitlines(keepends=True)
            index = changed_line(patch, relative, lines)
            if index is not None:
                marker = "WP19 manual overlap"
                lines[index] = lines[index].rstrip("\n") + f" {{-- {marker} --}}\n"
                path.write_text("".join(lines))
                edited[relative] = marker
                break
        for index, relative in enumerate([p for p in before if p not in edited][:2], 1):
            path = out / relative.with_suffix(".html")
            marker = f"WP19 manual preface {index}"
            path.write_text(f"{{-- {marker} --}}\n" + path.read_text())
            edited[relative] = marker
        command = [binary, "migrate", "--diff", f"{old}..{commit}", repo / VIEW_ROOT, "--out", out]
        result = subprocess.run(command, cwd=case, capture_output=True, text=True)
        conflicts = {}
        for path in out.rglob("*.blade.html"):
            merged = path.read_text()
            hunks = len(re.findall(r"^<<<<<<< oxblade ", merged, re.M))
            if hunks:
                conflicts[str(path.relative_to(out))] = hunks
        assert result.returncode == bool(conflicts), result.stderr
        for relative, marker in edited.items():
            # A Git rename moves the marker with its template.
            assert any(marker in p.read_text() for p in out.rglob("*.blade.html")), (relative, marker)
        first = state(out)
        second = subprocess.run(command, cwd=case, capture_output=True, text=True)
        assert second.returncode == result.returncode and state(out) == first, (commit, second.stderr)
        print(f"{commit}\t{len(changed)}\t{len(edited)}\t{len(conflicts)}\t{sum(conflicts.values())}\t{conflicts}")
        total_views += len(changed)
        total_edited += len(edited)
        total_conflicts += len(conflicts)
        total_hunks += sum(conflicts.values())
    print(f"TOTAL\t{total_views}\t{total_edited}\t{total_conflicts}\t{total_hunks}")
