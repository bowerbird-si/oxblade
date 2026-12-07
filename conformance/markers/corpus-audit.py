from collections import Counter
import difflib
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from generate import HERE, OUT, ROOT as root

oxwire = Path(sys.argv[1]).resolve()
loader = importlib.machinery.SourceFileLoader("corpus_tool", str(root / "scripts/corpus"))
spec = importlib.util.spec_from_loader(loader.name, loader)
corpus = importlib.util.module_from_spec(spec)
sys.modules[loader.name] = corpus
loader.exec_module(corpus)

def views():
    for project in corpus.projects():
        name = project["name"]
        checkout = corpus.CHECKOUTS / name
        for path in corpus.inventory(project, checkout):
            yield "pinned", name, str(path), (checkout / path).read_bytes().decode("utf-8")
    for path in sorted((root / "conformance/cases").rglob("*.blade.php")):
        yield "conformance", "oxblade", str(path.relative_to(root)), path.read_bytes().decode("utf-8")
    fixtures = root / "crates/oxblade/tests/structural/fixtures.rs"
    for match in re.finditer(r'\(\s*"([^"]+)",\s*(?:r(#+)?"(.*?)"\2|("(?:(?:\\.)|[^"\\])*"))\s*,',
                             fixtures.read_text(), re.DOTALL):
        name, _, raw, quoted = match.groups()
        source = raw if raw is not None else json.loads(quoted.replace("\n", "\\n").replace("\r", "\\r"))
        yield "wp66", "oxblade", f"{fixtures.relative_to(root)}::{name}", source
    for name, source in [
        ("skipped-opener-callback", "X@if(false){{ $probe() }}|@if(false)Z @endif"),
        ("taken-opener-callback", "X@if($test()){{ $probe() }}|@if($test())Z @endif"),
        ("skipped-closer-callback", "@if(false)X@endif|{{ $probe() }} @endif Z"),
        ("escaped-closer-callback", "@if(true){{ $probe() }}@endif@@endif {{--c--}} (x)"),
    ]:
        yield "wp66", "oxblade", f"crates/oxblade/tests/wp66_markers.rs::{name}", source
    files = subprocess.check_output(["git", "-C", str(oxwire), "ls-files", "-z", "--", "conformance"])
    for path in sorted(files.decode().split("\0")):
        if path.endswith((".blade.php", ".blade.html")):
            yield "oxwire", "oxwire", path, (oxwire / path).read_bytes().decode("utf-8")


def livewire_evidence(project, sources):
    """Identify pinned projects from their package metadata or authored views."""
    checkout = corpus.CHECKOUTS / project
    result = subprocess.run(
        ["git", "-C", str(checkout), "cat-file", "blob", "HEAD:composer.json"],
        env={**os.environ, "GIT_NO_LAZY_FETCH": "1"}, capture_output=True,
        encoding="utf-8", timeout=15,
    )
    if result.returncode == 0:
        composer = json.loads(result.stdout)
        dependencies = composer.get("require", {}) | composer.get("require-dev", {})
        if ("livewire/livewire" in dependencies
                or composer.get("name", "").startswith("livewire/")):
            return "composer.json"
    if any(re.search(r"<livewire:|@livewire(?:Scripts|Styles|\s*\()|\bwire:[a-z]", text)
           for text in sources):
        return "pinned authored views"
    return None

def main():
    OUT.mkdir(parents=True, exist_ok=True)
    rows = list(views())
    counts, excluded_by_group = Counter(), Counter()
    failures, excluded, captured, native_errors = [], [], [], []
    project_counts, capture_counts = Counter(), Counter()
    for i in range(0, len(rows), 256):
        batch = rows[i:i + 256]
        result = subprocess.run(
            ["php8.4", str(HERE / "trace.php"), "corpus"],
            input="".join(json.dumps(source) + "\n" for _, _, _, source in batch),
            encoding="utf-8", capture_output=True, check=True,
        )
        for (group, project, path, source), output in zip(batch, result.stdout.splitlines(), strict=True):
            counts[group] += 1
            project_counts[group, project] += 1
            result = json.loads(output)
            if "native_precompiler_error" in result:
                native_errors.append(dict(group=group, project=project, path=path, **result))
                project_counts[group, project] -= 1
                continue
            if "error" in result:
                failures.append((group, project, path, result))
                continue
            if result["capture"]:
                capture_counts[group, project] += 1
                captured.append(dict(group=group, project=project, path=path))
            if result["tokens"] is None:
                continue
            before, after = result["tokens"]
            spans = difflib.SequenceMatcher(a=list(map(json.dumps, before)), b=list(map(json.dumps, after)), autojunk=False)
            changes = [
                {"before": before[a:b], "after": after[c:d]}
                for op, a, b, c, d in spans.get_opcodes() if op != "equal"
            ]
            excluded.append(dict(group=group, project=project, path=path, changes=changes, before=before, after=after))
            excluded_by_group[group] += 1
    # Record the same corpus at the registered precompiler boundary, without
    # compiling or evaluating the resulting PHP.
    pinned = [source for group, _, _, source in rows if group == "pinned"]
    with (OUT / "trace-corpus-7003-sites.jsonl").open("w") as sites:
        for i in range(0, len(pinned), 256):
            subprocess.run(
                ["php8.4", str(HERE / "trace.php"), "input-corpus"],
                input="".join(json.dumps(source) + "\n" for source in pinned[i:i + 256]),
                stdout=sites, check=True, encoding="utf-8",
            )
    assert counts["pinned"] == 7003
    for group, n in counts.items():
        print(f"{group} total={n} excluded={excluded_by_group[group]}")
    for (group, project), n in sorted(project_counts.items()):
        count = capture_counts[group, project]
        print(f"capture {group}/{project} {count}/{n} ({count/max(n, 1):.4%})")
    for group, project in sorted(project_counts):
        if group != "pinned":
            continue
        evidence = livewire_evidence(project, (text for g, p, _, text in rows if g == group and p == project))
        if evidence:
            n, count = project_counts[group, project], capture_counts[group, project]
            print(f"capture livewire/{project} {count}/{n} ({count/max(n, 1):.4%}) [{evidence}]")
    for fname, evidence in [("corpus-exclusions.jsonl", excluded), ("corpus-failures.jsonl", failures),
                            ("corpus-capture-exclusions.jsonl", captured),
                            ("corpus-native-errors.jsonl", native_errors)]:
        with (OUT / fname).open("w") as out:
            for row in evidence:
                print(json.dumps(row, ensure_ascii=False), file=out)
    rate = len(excluded) / (len(rows) - len(native_errors))
    print(f"total={len(rows)} excluded={len(excluded)} rate={rate:.4%} errors={len(failures)}"
          f" native_precompiler_errors={len(native_errors)}")
    if rate > 0.005:
        print("STOP: corpus exclusion rate exceeds 0.5%")
        return 5
    return bool(failures)

if __name__ == "__main__":
    raise SystemExit(main())
