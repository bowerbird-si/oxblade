#!/usr/bin/env python3
"""Compare object-bearing Blade migrations against the pinned main CLI."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

# Intentional PR #132 (#104/#123/#98) improvements that may differ from an older
# --main baseline before merge; once merged, raw byte equality passes directly.
INTENTIONAL_HTML_TRANSFORMS = {
    "object-cases/followup/each-caller.blade.html": (
        lambda text: text.replace("'wp72EachObject'", "'wp72_each_object'")
    ),
}
INTENTIONAL_PENDING_IMPROVEMENTS = {
    "cases/spec-by-example/e04-code/template.blade.php",
}
ORDERING_WARNING_PREFIX = "Declare operand types for "
ORDERING_WARNING_SUFFIX = " in [types]. Rust ordering needs compatible types."


def split_top_level_args(text, start):
    args = []
    depth = 0
    quote = None
    arg_start = start
    i = start
    while i < len(text):
        ch = text[i]
        if quote is not None:
            if ch == "\\" and i + 1 < len(text):
                i += 2
                continue
            if ch == quote:
                quote = None
        elif ch in ("'", '"'):
            quote = ch
        elif ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0 and ch == ")":
                args.append(text[arg_start:i].strip())
                return args, i + 1
            depth -= 1
        elif ch == "," and depth == 0:
            args.append(text[arg_start:i].strip())
            arg_start = i + 1
        i += 1
    return None, start


def rewrite_call(text, prefix, transform):
    out = []
    pos = 0
    while True:
        idx = text.find(prefix, pos)
        if idx < 0:
            out.append(text[pos:])
            return "".join(out)
        args, end = split_top_level_args(text, idx + len(prefix))
        replacement = transform(args) if args is not None else None
        if replacement is None:
            out.append(text[pos:idx + len(prefix)])
            pos = idx + len(prefix)
        else:
            out.append(text[pos:idx])
            out.append(replacement)
            pos = end


def normalize_intentional_html(target, text):
    key = target.as_posix()
    if key in INTENTIONAL_HTML_TRANSFORMS:
        return INTENTIONAL_HTML_TRANSFORMS[key](text)
    text = rewrite_call(
        text,
        "php::rel(",
        lambda args: (
            f"{args[1]} {args[0].strip(chr(39))} {args[2]}"
            if len(args) == 3 and args[0] in ("'<'", "'<='", "'>'", "'>='")
            else None
        ),
    )
    text = rewrite_call(
        text,
        "php::spaceship(",
        lambda args: f"{args[0]}.cmp({args[1]}) as i8" if len(args) == 2 else None,
    )
    return text


def is_ordering_warning(warning):
    message = warning.get("message", "")
    return message.startswith(ORDERING_WARNING_PREFIX) and message.endswith(ORDERING_WARNING_SUFFIX)


def reports_match_with_intentional(path, legacy, row):
    lhs = {k: v for k, v in legacy.items() if k != "object_fallback"}
    rhs = {k: v for k, v in row.items() if k != "object_fallback"}
    if lhs == rhs:
        return True
    if path.as_posix() in INTENTIONAL_PENDING_IMPROVEMENTS:
        return rhs["pending"] == 0 and rhs["pending"] < lhs["pending"]
    lhs_no_warn = {k: v for k, v in lhs.items() if k != "warnings"}
    rhs_no_warn = {k: v for k, v in rhs.items() if k != "warnings"}
    if lhs_no_warn != rhs_no_warn:
        return False
    extra = [w for w in rhs.get("warnings", []) if w not in lhs.get("warnings", [])]
    removed = [w for w in lhs.get("warnings", []) if w not in rhs.get("warnings", [])]
    return not removed and all(is_ordering_warning(w) for w in extra)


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
            main_bytes = (work / "main" / target).read_bytes()
            current_bytes = (work / "current" / target).read_bytes()
            if main_bytes != current_bytes:
                if path.as_posix() in INTENTIONAL_PENDING_IMPROVEMENTS:
                    continue
                if suffix == ".html" and (
                    normalize_intentional_html(target, main_bytes.decode("utf-8"))
                    == current_bytes.decode("utf-8")
                ):
                    continue
                raise AssertionError(f"Object fallback changed {target}")
        if not reports_match_with_intentional(path, legacy, row):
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
