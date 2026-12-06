"""Generate and capture mounted Livewire output in true PHP batches."""
import collections
import json
from pathlib import Path
import random
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = ROOT / "target/wp66-native"
ORACLE = HERE / "native.php"

def generate(seed, n):
    rng = random.Random(seed)
    choose = rng.choice
    for i in range(n):
        salt = f"{rng.getrandbits(44):011x}"
        payload = f"X{salt}"
        alt = f"Z{rng.randrange(100_000)}"
        yes = choose([True, False])
        bit = str(yes).lower()
        nterm = rng.randrange(100)
        test = choose([bit, f"({bit})", f"{bit} && true", f"({bit} || false)",
                       f"{nterm} == {nterm + (not yes)}"])
        cond = choose(["if", "unless"])
        op = f"@{cond}{choose(['', ' ', '\t'])}({test})"
        end = f"@end{cond}"
        newline = choose(["\n", "\r\n"])
        comment = "{{-- note " + salt + " --}}"
        weight = rng.randrange(1000)
        c = choose([
            "balanced", "nested", "repeated-close", "relocated-close-newline",
            "literal-open", "literal-open", "comment-exposed-escape",
            "escape-after-close", "word-adjacent-escaped-close", "comment-adjacency",
            "raw-closer-comments", "echo-tag-literal", "condition-tag-literal",
            "tag-quoted", "protected", "loop", "skipped-with-relocation",
            "repeated-negated-comparison", "escaped-echo-between",
            "unknown-in-echo-string", "comment-after-escaped-closer",
        ]) if weight >= 45 else (
            "executable-between-openers" if weight < 30 else "executable-between-closers"
        )
        rs = php = None
        if c == "balanced":
            rs = f"{op}{choose(['', newline])}{payload} {end}{choose(['|', newline])}{alt}"
        elif c == "nested":
            rs = f"{op}@if({str(not yes).lower()}){payload} @else {alt} @endif {end}"
        elif c == "repeated-close":
            suffix = choose([f"|{alt}", f"@@{alt}|", f"{comment}@@{alt}|", f" {alt}", f"\t{alt}"])
            rs = f"{op}{payload}{end}| {end}{suffix}"
        elif c == "relocated-close-newline":
            rs = f"{op}{payload}{end}| {end}{choose(['', comment])}{newline}{alt}"
        elif c == "literal-open":
            middle = choose(["", " ", "\t", newline, newline * 2, comment,
                             f"{payload}|", f"{payload}{comment}|", f"{newline}{payload}|",
                             f"<i>{payload}</i>"])
            rs = f"{alt}{op}{middle}{op}{choose(['', newline])}{payload} {end}"
        elif c == "executable-between-openers":
            rs = f"{alt}{op}{{{{ '{payload}' }}}}|{op}Q {end}"
        elif c == "executable-between-closers":
            rs = f"{op}{payload}{end}|{{{{ '{payload}' }}}} {end}{choose([' ', '\t', comment+' '])}{alt}"
        elif c == "comment-exposed-escape":
            args = choose(["", "", "(foo)", " (foo)"])
            rs = f"{op}{end}{comment}@{end}{args}{choose(['|', newline])}{alt}"
        elif c == "escape-after-close":
            name = alt + choose(["", "::fn"])
            rs = f"{op}{end}{choose(['', comment])}@@{name}{choose(['', '(foo)', ' (foo)', '\t(foo)'])}|{payload}"
        elif c == "word-adjacent-escaped-close":
            rs = choose([
                f"{op}{payload}{end}@{end}|{alt}",
                f"{op}{payload}{end} @{end}| {end}|{alt}",
            ])
        elif c == "comment-adjacency":
            rs = f"{op}{end}{comment}{op}{payload} {end}|{alt}"
        elif c == "raw-closer-comments":
            tag = choose(["script", "style", "textarea", "iframe"])
            cut = rng.randint(1, len(tag))
            rs = f"<{tag}>{op}{payload} {end}</{tag[:cut]}{comment}{tag[cut:]}>|{alt}"
        elif c == "echo-tag-literal":
            rs = f'{{{{ "<{choose(["b", "b-div", "!span"])}" }}}}|{op}{payload} {end}|{alt}'
        elif c == "condition-tag-literal":
            rs = f'@if("<{choose(["b", "b-div", "!span"])}" == ""){payload} @endif {op}{alt} {end}'
        elif c == "tag-quoted":
            rs = f'<b title=">{op}{payload} {end}">{alt}</b>'
        elif c == "protected":
            rs = f"@verbatim<script>{op}{payload} {end}@endverbatim|{op}{alt} {end}"
        elif c == "loop":
            rs = f"@foreach(n in rows){{{{ n }}}}{payload} @if({test})@continue @endif @endforeach|{alt}"
            php = rs.replace("n in rows", "$rows as $n").replace("{{ n }}", "{{ $n }}")
        elif c == "skipped-with-relocation":
            # Use an independently parsed inner closer, then repeat its spelling.
            # The false outer branch must never emit its inner edits or prefix.
            inner = choose([
                f"{alt}@unless(false){payload}|@unless(false)Y @endunless",
                f"@unless(false){payload}@endunless| @endunless{newline}{alt}",
                f"@unless(false)@endunless{comment}@@endunless",
                f"@unless(false)@endunless@@{alt}",
            ])
            rs = f"@if(false){inner} @endif|{alt}"
        elif c == "repeated-negated-comparison":
            test = choose(["false && a<!b", "false && (a<!b)", "true || (a<!b)",
                           "(false && a<!b) || true"])
            op = f"@{cond}{choose(['', ' ', '\t'])}({test})"
            middle = choose(["", comment, newline, f"{payload}|"])
            rs = f"{alt}{op}{middle}{op}{payload} {end}"
            php = rs.replace("a<!b", "$a<!$b")
        elif c == "escaped-echo-between":
            expr = choose([f"'{payload}'", f'"{payload}"', "'a' + 'b'"])
            echo = choose(["@{{ %s }}", "@{!! %s !!}"])
            template = choose([f"{alt}{op}%s|{op}{payload} {end}",
                               f"{op}{payload}{end}|%s {end} {alt}"])
            rs = template % (echo % expr)
        elif c == "unknown-in-echo-string":
            name = choose(["unknown", f"unknown_{salt}", f"unknown_{salt}::helper"])
            literal = choose([f"'@{name}'", f'"@{name}"', f"'@{name} (foo)'",
                              f"'text @{name} text'"])
            echo = choose(["{{ %s }}", "@{{ %s }}", "@{!! %s !!}"])
            rs = f"{op}{payload}{end}|{echo % literal} {end} {alt}"
        elif c == "comment-after-escaped-closer":
            name = choose([end[1:], alt, alt + "::fn"])
            gap = choose([" ", "\t", " \t"])
            args = choose(["(x)", "(nested(x))"])
            between = choose([comment + gap, gap + comment, comment + gap + comment])
            rs = f"{op}{end}@@{name}{between}{args}|{payload}"
        assert rs is not None, c
        yield c, rs, rs if php is None else php

def oracle(rows):
    cases = {f"i{i}": php for i, (_, _, php) in enumerate(rows)}
    proc = subprocess.run(
        ["php8.4", str(ORACLE)], input=json.dumps(cases), check=True,
        encoding="utf-8", stdout=subprocess.PIPE,
    )
    lines = proc.stdout.splitlines()
    if len(lines) != len(rows):
        raise SystemExit(f"expected {len(rows)} native rows, got {len(lines)}")
    for i, ((cls, rs, php), line) in enumerate(zip(rows, lines, strict=True)):
        id_, result = line.split(" ", 1)
        if id_ != f"i{i}":
            raise SystemExit(f"invalid or out-of-order oracle line {line!r}")
        if result.startswith("ERROR "):
            raise SystemExit(f"invalid native render: {cls} {php!r} {result}")
        output, count = result.rsplit(" calls=", 1)
        assert count == "0", f"unexpected callback {line}"
        html = json.loads(output)
        if cls == "repeated-negated-comparison":
            # The first opener is literal, so substitute its corresponding
            # Rust source spelling. Compare everything else byte-for-byte.
            if html.count("$a<!$b") != 1:
                raise SystemExit(f"expected exactly one literal PHP comparison in {html!r}")
            html = html.replace("$a<!$b", "a<!b", 1)
        yield dict(rust=rs, native=html, **{"class": cls})

if __name__ == "__main__":
    seed, n = map(int, sys.argv[1:])
    rows = list(generate(seed, n))
    OUT.mkdir(parents=True, exist_ok=True)
    output = OUT / f"native-{seed}-{n}.jsonl"
    with output.open("w") as file:
        for i in range(0, n, 2048):
            for row in oracle(rows[i : i + 2048]):
                file.write(json.dumps(row) + "\n")
    print(output, collections.Counter(cls for cls, _, _ in rows))
