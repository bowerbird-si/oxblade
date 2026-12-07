"""Generate and capture mounted Livewire output in true PHP batches."""
import collections
import json
import os
from pathlib import Path
import random
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = ROOT / "target/wp66-native"
ORACLE = HERE / "native.php"

# Every conditional opener and closer in the pinned precompiler, plus the
# registered condition. Keep the matrix separate from random sample size.
CONDITIONS = (
    "if", "unless", "error", "isset", "empty", "auth", "guest", "switch",
    "foreach", "forelse", "while", "for", "disk",
)
NAME_FAMILIES = {
    "name-suffix-digit": "2",
    "name-suffix-underscore": "_foo",
    "name-suffix-letter": "Suffix",
    "name-suffix-qualified": "::fn",
}
NAME_ARGUMENTS = ("", "(x)", " (x)", "('{{ 1 }}')", "('@if2')", "(nested(')'))")
NAME_CONTEXTS = ("{}z", "{}\r\nZ", "X{}|Y", "@{}|Y", "<script>{}</script>", '<b title="{}">Y</b>')

def name_variants(name):
    return name, name.upper(), name.capitalize(), name[:2] + name[2:].upper()

def directive_name_rows():
    for base in CONDITIONS:
        for name in (base, "end" + base):
            # Some short names produce the same mixed/uppercase spelling.
            for variant in dict.fromkeys(name_variants(name)):
                for family, suffix in NAME_FAMILIES.items():
                    for args in NAME_ARGUMENTS:
                        for context in NAME_CONTEXTS:
                            source = context.format("@" + variant + suffix + args)
                            yield family, source, source

def argument_site_rows():
    # Keep lexical coverage independent of whether the two engines allow
    # arguments on this directive (e.g. @endif) or can render it standalone.
    ast = (ROOT / "crates/oxblade/src/ast.rs").read_text()
    builtins = ast.split("pub(crate) fn builtin(", 1)[1].split("_ => return None", 1)[0]
    names = re.findall(r'"([a-z]+)" => Self::', builtins)
    names += ["disk", "unlessdisk", "elsedisk", "enddisk"]
    for outer in names:
        for inner in (*CONDITIONS, *("end" + name for name in CONDITIONS), "break", "continue"):
            for args in ("('@{}')", "(nested('@{}', ')'))"):
                statement = "@" + outer + args.format(inner)
                for context in ("{}|Z", "@{}|Z", '<b title="{}">Z</b>'):
                    source = context.format(statement)
                    yield "directive-argument-site", source, source

def directive_argument_rows():
    # Executable pairs for argument forms shared by both engines. In
    # contrast to the site matrix, these exercise the lexer-to-AST
    # projection and require actual matching stock output.
    expected_forms = (
        "@json('{d}')", "@js('{d}')", "@method('{d}')",
        "@class(['{d}'])", "@style(['{d}'])",
        *("@"+name+"('{d}' == '{d}')" for name in
          ("checked", "selected", "disabled", "readonly", "required")),
        "@yield('{d}', 'fallback')", "@stack('{d}')",
        "@section('{d}','X')@yield('{d}')",
        "@push('{d}')X @endpush|@stack('{d}')", "@prepend('{d}')X @endprepend|@stack('{d}')",
        "@includeIf('{d}')", "@includeWhen(false,'{d}')", "@includeUnless(true,'{d}')",
        "@if('{d}' == '{d}') A @endif",
        "@unless('{d}' == '') A @endunless",
        "@empty('{d}') A @endempty",
        "@switch('{d}')@case('x')X @break @default Y @endswitch",
        "@if(true) A @elseif('{d}' == '{d}') B @endif",
        "@if(false) A @elseif('{d}' == '{d}') B @endif",
        "@if(true) A @endif('{d}')",
        "@if(false) A @endif('{d}')",
        "@production A @endproduction('{d}')",
        "@foreach(n in rows) A @endforeach('{d}')",
        "@forelse(n in []) A @empty B @endforelse('{d}')",
        "@switch('a')@case('a') A @case('{d}') B @endswitch('{d}')",
        "@unlessdisk('{d}' == '') A @enddisk",
        "@foreach(n in rows) A @continue('{d}' == '') B @endforeach",
        "@foreach(n in rows) A @break('{d}' == '{d}') B @endforeach",
    )
    for name in CONDITIONS:
        directive = "@" + name + ("(true)" if name == "empty" else "")
        for form in expected_forms:
            source = form.format(d=directive)
            yield "directive-argument-open", source, source.replace("n in rows", "$rows as $n").replace("n in []", "[] as $n")

def rows_for(seed, n):
    if seed == "names":
        return list(directive_name_rows())
    if seed == "argument-sites":
        return list(argument_site_rows())
    if seed == "arguments":
        return list(directive_argument_rows())
    return list(generate(int(seed), n))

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
            "verbatim-between", "php-between", "comment-between",
            "repeated-openers", "quoted-close-tag",
            *NAME_FAMILIES,
            "case-variant-exit", "authored-marker", "include-trim",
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
        elif c == "verbatim-between":
            block = f"@verbatim {payload} @endverbatim"
            rs = choose([f"{op}{payload}{end}|{block} {end} {alt}",
                         f"{alt}{op}{block}|{op}Y {end}"])
        elif c == "php-between":
            code = "@code(let _unused = 1;)"
            rs = choose([f"{op}X{end}|{code} {end} {alt}",
                         f"{alt}{op}{code}|{op}Y {end}"])
            php = rs.replace(code, "@php $unused = 1; @endphp")
        elif c == "comment-between":
            rs = choose([f"{op}{payload}{end}|{comment} {end} {alt}",
                         f"{alt}{op}{comment}|{op}Y {end}"])
        elif c == "repeated-openers":
            rs = f"{alt}{op}|{op}{payload}{op}|{op}A {end} {end}"
        elif c == "quoted-close-tag":
            guard = choose(["'a?>b' == 'b'", "'a?>b' == 'a?>b'"])
            rs = f"@foreach(n in rows) @continue({guard}){payload} @endforeach|{alt}"
            php = rs.replace("n in rows", "$rows as $n")
        elif c.startswith("name-suffix-"):
            name = choose((*CONDITIONS, "elseif"))
            if name != "elseif" and choose([True, False]):
                name = "end" + name
            word = "@" + choose(name_variants(name)) + NAME_FAMILIES[c] + choose(NAME_ARGUMENTS)
            rs = choose(NAME_CONTEXTS).format(word) + "|" + payload
        elif c == "case-variant-exit":
            name = choose(["break", "continue"])
            mixed = choose([name.title(), name.upper(), name[:2] + name[2:].upper(),
                            name[0].upper() + name[1:-1] + name[-1].upper()])
            rs = f"@foreach(n in rows) {payload} @{mixed}{choose(['', '(true)', '(false)'])} {alt} @endforeach"
            php = rs.replace("n in rows", "$rows as $n")
        elif c == "authored-marker":
            literal = choose(["<!--[if BLOCK]><![endif]-->", "<!--[if ENDBLOCK]><![endif]-->"])
            rs = choose([literal + payload, f"{op}{literal} {end}|{payload}"])
        elif c == "include-trim":
            rs = f"{alt}|@include('partial')|{payload}"
            php = rs.replace("'partial'", "'wp66-trim-partial'")
        assert rs is not None, c
        yield c, rs, rs if php is None else php

# Each oracle process creates a fresh app under this exact temporary prefix.
# Leave exception wording and the fixture/compiled filename intact.
ORACLE_TEMP = re.compile(r"(?<=/)(wp66-)[0-9a-f]{12}(?=/)")

def normalize_error(error):
    return ORACLE_TEMP.sub(r"\1<oracle>", error) if error is not None else None

def oracle(rows, *, markers=True, strip=False):
    cases = {f"i{i}": php for i, (_, _, php) in enumerate(rows)}
    proc = subprocess.run(
        ["php8.4", str(ORACLE)], input=json.dumps(cases), check=True,
        encoding="utf-8", stdout=subprocess.PIPE,
        env={**os.environ, "MARKERS": "on" if markers else "off",
             "STRIP_MARKER_SITES": "1" if strip else ""},
    )
    lines = proc.stdout.splitlines()
    if len(lines) != len(rows):
        raise SystemExit(f"expected {len(rows)} native rows, got {len(lines)}")
    for i, ((cls, rs, php), line) in enumerate(zip(rows, lines, strict=True)):
        id_, result = line.split(" ", 1)
        if id_ != f"i{i}":
            raise SystemExit(f"invalid or out-of-order oracle line {line!r}")
        if result.startswith("ERROR "):
            error, count = result.rsplit(" calls=", 1)
            yield dict(rust=rs, native=None, error=error, calls=int(count), **{"class": cls})
            continue
        output, count = result.rsplit(" calls=", 1)
        assert count == "0", f"unexpected callback {line}"
        html = json.loads(output)
        if cls == "repeated-negated-comparison":
            # The first opener is literal, so substitute its corresponding
            # Rust source spelling. Compare everything else byte-for-byte.
            html = html.replace("$a<!$b", "a<!b")
        yield dict(rust=rs, native=html, calls=int(count), **{"class": cls})

def record(rows, excluded, *, start=0):
    for i in range(0, len(rows), 2048):
        batch = rows[i:i + 2048]
        for j, (stock, original, marked) in enumerate(zip(
            oracle(batch, markers=False), oracle(batch), oracle(batch, strip=True), strict=True,
        )):
            index = start + i + j
            changed = (stock["native"], normalize_error(stock.get("error")), stock["calls"]) != (
                marked["native"], normalize_error(marked.get("error")), marked["calls"]
            )
            disagreement = changed and index not in excluded
            if disagreement:
                print("CROSS-CHECK", index, repr(batch[j]), stock, marked, flush=True)
            yield {**original, "stock": stock["native"]}, changed, disagreement

if __name__ == "__main__":
    seed = sys.argv[1]
    rows = rows_for(seed, int(sys.argv[2]) if len(sys.argv) > 2 else 0)
    n = len(rows)
    OUT.mkdir(parents=True, exist_ok=True)
    output = OUT / f"native-{seed}-{n}.jsonl"
    exclusion_path = OUT / f"trace-{seed}-{n}-exclusions.jsonl"
    excluded = {json.loads(line)["row"] for line in exclusion_path.read_text().splitlines()}
    changed = disagreements = 0
    with output.open("w") as file:
        for row, strip_changed, disagreement in record(rows, excluded):
            changed += strip_changed
            disagreements += disagreement
            file.write(json.dumps(row) + "\n")
    print(output, collections.Counter(cls for cls, _, _ in rows))
    print(f"native_strip_changes={changed} cross_check_disagreements={disagreements}")
    assert disagreements == 0
