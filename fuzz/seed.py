#!/usr/bin/env python3
"""Seeds the fuzz corpora from conformance/cases.

Usage: fuzz/seed.py   (from the repository root or from fuzz/)

lex_parse, expressions, escape: every case template (and its JSON data for escape).
render:       template, NUL, data.json (the layout the render target reads).
json_js:      every data.json.
migrate_cli:  every PHP Blade template.
"""
import hashlib
import pathlib
import re

root = pathlib.Path(__file__).resolve().parent.parent
cases = root / "conformance" / "cases"
corpus = root / "fuzz" / "corpus"


def put(target: str, key: str, data: bytes) -> None:
    out = corpus / target
    out.mkdir(parents=True, exist_ok=True)
    (out / hashlib.sha1(key.encode() + data).hexdigest()).write_bytes(data)


counts: dict[str, int] = {}


def add(target: str, key: str, data: bytes) -> None:
    put(target, key, data)
    counts[target] = counts.get(target, 0) + 1


expr_patterns = [
    re.compile(r"\{\{\s*(.+?)\s*\}\}", re.S),
    re.compile(r"\{!!\s*(.+?)\s*!!\}", re.S),
    re.compile(r"@(?:if|elseif|unless|foreach|for|while|let|code|json|js|include|each)\s*\((.*?)\)\s*$", re.M),
]

for template in sorted(cases.rglob("template.blade.html")):
    case = template.parent
    rel = str(case.relative_to(cases))
    text = template.read_bytes()
    data = (case / "data.json").read_bytes() if (case / "data.json").exists() else b"{}"
    add("lex_parse", rel, text)
    add("render", rel, text + b"\x00" + data)
    add("escape", rel, data)
    try:
        decoded = text.decode()
    except UnicodeDecodeError:
        continue
    for pattern in expr_patterns:
        for match in pattern.finditer(decoded):
            add("expressions", rel + match.group(1), match.group(1).encode())
    for view in sorted((case / "views").rglob("*.blade.html")) if (case / "views").exists() else []:
        add("lex_parse", str(view), view.read_bytes())

for data in sorted(cases.rglob("*.json")):
    add("json_js", str(data), data.read_bytes())

for template in sorted(cases.rglob("*.blade.php")):
    add("migrate_cli", str(template), template.read_bytes())

for target, count in sorted(counts.items()):
    print(f"{target}: {count} seeds")
