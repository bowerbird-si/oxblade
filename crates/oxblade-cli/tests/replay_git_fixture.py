"""Exercise the CLI against two synthetic commits without a Git write command."""

import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib

binary = Path(sys.argv[1]).resolve()

with tempfile.TemporaryDirectory(dir=binary.parent) as temp:
    root = Path(temp)
    git_dir = root / ".git"
    (git_dir / "objects").mkdir(parents=True)
    (git_dir / "refs" / "heads").mkdir(parents=True)
    (git_dir / "HEAD").write_text("ref: refs/heads/main\n")

    def object_id(kind, contents):
        wire = f"{kind} {len(contents)}\0".encode() + contents
        sha = hashlib.sha1(wire).hexdigest()
        path = git_dir / "objects" / sha[:2] / sha[2:]
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(zlib.compress(wire))
        return sha

    def tree(children):
        return object_id("tree", b"".join(
            f"{mode} {name}\0".encode() + bytes.fromhex(sha)
            for name, (mode, sha) in sorted(children.items())
        ))

    def blob(contents):
        return "100644", object_id("blob", contents)

    def revision(mapping, renamed, deleted, parent=None):
        directory = {
            renamed: blob(b"Header\nBody A\nBody B\nBody C\nFooter\n"),
            "index.blade.php": blob(b"<h1>Title</h1>\n\n{{ \\App\\Icons::name($icon) }}\n"),
        }
        if deleted:
            directory["delete.blade.php"] = blob(b"Delete me\n")
        config = f"[helpers]\n'App\\Icons::name' = '{mapping}'\n".encode()
        snapshot = tree({
            "resources": ("40000", tree({"views": ("40000", tree(directory))})),
            "oxblade-migrate.toml": blob(config),
        })
        author = "WP19 <wp19@example.invalid> 1796256000 +0000"
        parent_line = f"parent {parent}\n" if parent else ""
        return object_id(
            "commit",
            f"tree {snapshot}\n{parent_line}author {author}\ncommitter {author}\n\nFixture\n".encode(),
        )

    old = revision("old_icon", "before.blade.php", True)
    new = revision("new_icon", "after.blade.php", False, old)
    (git_dir / "refs" / "heads" / "main").write_text(new + "\n")
    (root / "resources/views").mkdir(parents=True)
    out = root / "out"
    out.mkdir()
    (out / "index.blade.html").write_text("<h1>Hand edit</h1>\n\n{{ old_icon(icon) }}\n")
    local_rename = "Handmade header\nBody A\nBody B\nBody C\nFooter\n"
    (out / "before.blade.html").write_text(local_rename)
    (out / "delete.blade.html").write_text("Delete me\n")
    command = [
        binary, "migrate", "--diff", f"{old}..{new}", "resources/views",
        "--out", out, "--report", out / "report.json",
    ]
    subprocess.run(command, cwd=root, check=True)
    assert (out / "index.blade.html").read_text() == "<h1>Hand edit</h1>\n\n{{ new_icon(icon) }}\n"
    assert (out / "after.blade.html").read_text() == local_rename
    assert not (out / "before.blade.html").exists()
    assert not (out / "delete.blade.html").exists()

    def state():
        return {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in out.rglob("*") if p.is_file()}

    first = state()
    subprocess.run(command, cwd=root, check=True)
    assert first == state()

    single = root / "single"
    single.mkdir()
    (single / "before.blade.html").write_text(local_rename)
    subprocess.run(
        [binary, "migrate", "--diff", f"{old}..{new}", "resources/views/before.blade.php",
         "--out", single],
        cwd=root, check=True,
    )
    assert (single / "after.blade.html").read_text() == local_rename
    assert not (single / "before.blade.html").exists()
    print("Git CLI fixture passed: tracked mapping change, directory and single-file rename, delete, and unchanged second replay")
