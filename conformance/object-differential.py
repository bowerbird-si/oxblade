#!/usr/bin/env python3
"""Compare object-bearing Blade migrations against the pinned main CLI."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def migrate(binary, source, out, report):
    subprocess.run([binary, "migrate", source, "--out", out, "--report", report],
                   check=True, capture_output=True, timeout=180)
    return json.loads(report.read_bytes())["files"]


def verify(args, work):
    inputs = work / "inputs"
    count = 0
    for root in args.sources:
        for path in sorted(root.rglob("*.blade.php")):
            target = inputs / root.name / path.relative_to(root)
            target.parent.mkdir(parents=True, exist_ok=True)
            os.link(path, target)
            count += 1
    before, after = [
        migrate(binary, inputs, work / role, work / f"{role}.json")
        for binary, role in ((args.main, "main"), (args.current, "current"))
    ]
    assert len(before) == len(after) == count
    originals = {row["file"]: row for row in before}
    selected = 0
    for row in after:
        path = Path(row["file"])
        if not row.get("object_fallback", False):
            if (path.parts[0] == "object-cases" and path.name.startswith("probe-")
                    or path.parent.parent.name == "issue-93" and path.parent.name.startswith("switch-")):
                raise AssertionError(f"Object-switch regression fixture was not classified: {path}")
            continue
        selected += 1
        legacy = originals[row["file"]]
        for suffix in (".html", ".rs"):
            target = path.with_suffix(suffix)
            if (work / "main" / target).read_bytes() != (work / "current" / target).read_bytes():
                raise AssertionError(f"Object fallback changed {target}")
        if legacy != {k: v for k, v in row.items() if k != "object_fallback"}:
            raise AssertionError(f"Object fallback changed the report for {path}")
    if not 0 < selected < count:
        raise AssertionError(f"Unexpected classification: {selected} of {count}")
    print(f"{count} templates, {selected} object-bearing, {count - selected} plain-path "
          "templates, zero changes to main fallback bytes, skeletons or file diagnostics")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--main", type=Path, required=True)
    parser.add_argument("--current", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    parser.add_argument("sources", type=Path, nargs="*",
                        default=[])
    args = parser.parse_args()
    args.work_dir.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parent
    groups = [args.sources] if args.sources else [[root / "cases"], [root / "object-cases"]]
    for args.sources in groups:
        with tempfile.TemporaryDirectory(dir=args.work_dir) as work:
            verify(args, Path(work))


if __name__ == "__main__":
    main()
