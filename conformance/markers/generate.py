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

# Take the Cartesian-product inventories from the code that recognizes
# them. "disk" is the custom condition installed by both oracle runners.
REGISTERED_CONDITIONS = ("disk",)
PORT = (ROOT / "crates/oxblade/src/lexer/structural/precompiler.rs").read_text()
AST = (ROOT / "crates/oxblade/src/ast.rs").read_text()
CONDITIONS = (*re.findall(r'b"([a-z]+)"', PORT.split("const OPEN:", 1)[1].split("];", 1)[0]),
              *REGISTERED_CONDITIONS)
BUILTINS = AST.split("pub(crate) fn builtin(", 1)[1].split("_ => return None", 1)[0]
REGISTRY = (*re.findall(r'"([a-z]+)" => Self::', BUILTINS),
            *(prefix + name for name in REGISTERED_CONDITIONS
              for prefix in ("", "unless", "else", "end")))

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

def marker_spellings():
    for name in (*CONDITIONS, *("end" + name for name in CONDITIONS), "break", "continue"):
        for variant in dict.fromkeys(name_variants(name)):
            for at in ("@", "@@"):
                yield at + variant + ("(true)" if name == "empty" else "")


def argument_site_rows():
    # Keep lexical coverage independent of the two runtimes' argument and
    # nesting grammars. Check both raw rewrites even for invalid templates.
    for outer in REGISTRY:
        contexts = ["{}|Z", "@{}|Z", '<b title="{}">Z</b>']
        if outer == "endverbatim":
            contexts.append("@verbatim V {}|Z")
        elif outer == "verbatim":
            contexts.append("{} V @endverbatim|Z")
        for inner in marker_spellings():
            for context in contexts:
                for probe in (f"@{outer}('{inner}')", f"@{outer}(nested('{inner}', ')'))",
                              f"@{outer}(true){inner}", f"@{outer}{inner}"):
                    source = context.format(probe)
                    yield "directive-argument-site", source, source

    for name in ("break", "continue"):
        for args in ("02", "002", "  \t002 \n", "-02", " -002 ", "+02", "0001", "0000", "-0", "99999999999999999999"):
            source = f"@{name}({args})"
            yield "exit-literal-depth", source, source


def directive_argument_rows():
    from argument_fixtures import ARGUMENTS, AFTER, AFTER_CLOSER, NON_PORTABLE
    assert set(ARGUMENTS) | set(NON_PORTABLE) == set(REGISTRY)
    assert not set(ARGUMENTS) & set(NON_PORTABLE)
    assert set(AFTER) <= set(REGISTRY)
    # Safe operands for real nested blocks, in Rust and PHP respectively.
    # This map supplies syntax, not the inventory: adding a native opener
    # without its fixture will fail instead of silently omitting rows.
    operands = {
        "if": ("true", "true"), "unless": ("false", "false"),
        "error": ("'fixture'", "'fixture'"), "isset": ("a", "$a"),
        "empty": ("[]", "[]"), "auth": ("'web'", "'web'"), "guest": ("'web'", "'web'"),
        "switch": ("'a'", "'a'"), "foreach": ("n in rows", "$rows as $n"),
        "forelse": ("n in rows", "$rows as $n"), "while": ("false", "false"),
        "for": ("n in [1]", "$n = 0; $n < 1; $n++"), "disk": ("true", "true"),
    }
    assert set(operands) == set(CONDITIONS)
    for name in REGISTRY:
        for fixture in ARGUMENTS.get(name, ()):
            for inner in marker_spellings():
                yield (f"inside-{name}", *(source.replace("MARKER", inner) for source in fixture))
        for fixture in AFTER.get(name, ()):
            for inner in marker_spellings():
                if inner.startswith("@@"):
                    yield (f"after-escaped-{name}", *(source.replace("MARKER", inner) for source in fixture))
            for base in CONDITIONS:
                for variant in dict.fromkeys(name_variants(base)):
                    if base in REGISTERED_CONDITIONS and variant != base:
                        # Both registries are case-sensitive for custom names.
                        bodies = (f"@{variant}(true)",) * 2
                    else:
                        body = "@case('a') M " if base == "switch" else " M "
                        if base == "forelse":
                            body += "@empty E "
                        bodies = tuple(f"@{variant}({arg}){body}@end{base}" for arg in operands[base])
                    yield (f"after-open-{name}", *(source.replace("MARKER", fragment)
                                                  for source, fragment in zip(fixture, bodies, strict=True)))
        for fixture in AFTER_CLOSER.get(name, ()):
            for base in CONDITIONS:
                # The wrapper may not have ordinary output before its first case.
                for variant in dict.fromkeys(name_variants("end" + base)):
                    if base in REGISTERED_CONDITIONS and variant != "end" + base:
                        wrapped = (source.replace("MARKER", "@" + variant) for source in fixture)
                    else:
                        indent = "@case('a')" if base == "switch" else ""
                        # @forelse needs its @empty branch before the closer,
                        # so place the host in the empty branch.
                        indent += "@empty " if base == "forelse" else ""
                        wrapper_operands = ("n in []", "[] as $n") if base == "forelse" else operands[base]
                        wrapped = (
                            f"@{base}({arg}){indent}" + source.replace("MARKER", "@" + variant)
                            for source, arg in zip(fixture, wrapper_operands, strict=True)
                        )
                    yield f"after-close-{name}", *wrapped


def overlap_rows():
    """Exercise literal and executable matches with a ')' before an inner @."""
    names = tuple(dict.fromkeys(marker_spellings()))
    for inner in names:
        if inner.lstrip("@").lower() in {"break", "continue"}:
            # Early exits have their own trace rows in the argument matrix.
            # Outside a loop PHP rejects these at script compile time, before
            # the mount oracle can turn the failure into a row.
            continue
        for quote in ("'", '"'):
            for outer in ("unknown", "unknown_2", "unknown::helper"):
                for tail in ("|", "Z"):
                    row = f"@{outer}({quote}){inner}{quote}){tail}"
                    yield "overlap-unknown", row, row
            for outer in ("unknown", "class", "style", "json"):
                row = f"@{outer}([{quote}){inner}{quote}])|"
                yield "overlap-array", row, row
            for brackets in ("[)]", "[(())]", "][)](", "[x) y]"):
                row = f"@unknown({quote}{brackets}{inner}{quote})|"
                yield "overlap-string", row, row

    closers = ("@endif", "@endunless", "@endif2", "@endif(x)", "@endif_foo")
    for first in closers:
        for second in closers:
            for between in (" ) ", " [)] ", " / ", " ) {{-- removed --}}"):
                row = f"@unknown('){first}{between}{second}')|"
                yield "overlap-multiple", row, row
        for newline in ("\n", "\r\n", "\r"):
            rows = (
                f"@unknown('){first}{newline}'){newline}|",
                f"@unknown('){first}'){{-- space --}}{newline}|",
                f"@unknown('){first}\r{{-- split --}}\n'){newline}|",
                f"@class(['){first}']){newline}|",
                f"@class(['{first}']){newline}|",
                f"@style(['{first}']){newline}|",
                f"@json('{first}'){newline}|",
            )
            for row in rows:
                yield "overlap-newline", row, row


def round12_rows():
    for opening, closing in [("@if(true)", "@endif"), ("@unless(false)", "@endunless")]:
        for quote, argument in [('"', "'"), ("'", '"')]:
            source = f"{opening}<a title={quote}@label({argument}){opening}{argument}){quote}> OK </a> {closing}"
            yield "attribute-balance-order", source, source
    source = "@unknown('" + "x" * 32768 + "@endif')|"
    yield "pcre-limit", source, source

def protected_argument_rows():
    blocks = {
        "verbatim": ("@verbatim HELLO @endverbatim",) * 2,
        "comment": ("{{-- HELLO --}}",) * 2,
        "php": ("@code let _unused = 1; @endcode", "@php $unused = 1; @endphp"),
        "raw-echo": ("{!! nl2br('HELLO') !!}",) * 2,
    }
    for family, pair in blocks.items():
        variants = [pair]
        if family == "verbatim":
            variants += [("@verbatim" + newline + " HELLO @endverbatim",) * 2
                         for newline in ("\n", "\r\n", "\r")]
        for block_pair in variants:
            yield from protected_argument_contexts(family, block_pair)


def protected_argument_contexts(family, pair):
    for name in ("@endif2", "@endif_foo", "@endunless2", "@if2"):
        for args in ("(x)", "(true)x", " (x)", "\t(nested(')'))"):
            for context in ("{}|", "{}\r\nZ", "Q {}|", '<b title="{}">Z</b>'):
                yield (f"protected-argument-{family}",
                       *(context.format(name + block + args) for block in pair))


def comment_in_token_rows():
    directives = (
        ("@json", "('@endif')", ""),
        ("@json", "('@if')", ""),
        ("@yield", "('@endif', 'fallback')", ""),
        ("@yield", "('@if', 'fallback')", ""),
        ("@if", "('@if' == '@if')", " YES @endif"),
    )
    comments = ("{{-- T --}}", "{{-- @if(false) <b> ) --}}", "{{--\r\n @endif --}}")
    contexts = ("{}|", "{}\nZ", "{}\r\nZ", "{}\rZ", '<b title="{}">Z</b>')
    for name, args, suffix in directives:
        for comment in comments:
            for position, directive in (
                ("between", name + comment + args),
                # A source comment in a Rust operand isn't portable on its
                # own. The surrounding block comment is valid in both engines.
                ("inside", name + "(/*" + comment + "*/" + args[1:]),
            ):
                for context in contexts:
                    source = context.format(directive + suffix)
                    yield f"comment-in-directive-{position}", source, source
    for comment in comments:
        for context in contexts:
            # Both comparisons are true whether the operand parser retains
            # the comment as string data or Blade removes it before parsing.
            literal = "'" + comment + "@if'"
            source = context.format(f"@if({literal} == {literal}) YES @endif")
            yield "comment-in-directive-quoted", source, source
    for comment in comments:
        for context in contexts:
            for position, echo in (
                ("before", comment + "{!! nl2br('HELLO') !!}"),
                ("inside", "{!! " + comment + "nl2br('HELLO') !!}"),
                ("quoted", "{!! nl2br('HEL" + comment + "LO') !!}"),
            ):
                source = context.format(echo)
                yield f"comment-at-raw-echo-{position}", source, source
            # A Blade comment in a PHP block remains part of that block. Use
            # a PHP/Rust comment so each stock engine can execute the pair.
            for space in (" ", "\n"):
                body = space + "/*" + comment + "*/ "
                yield ("comment-in-php-block",
                       context.format("@code" + body + "let _x = 1; @endcode"),
                       context.format("@php" + body + "$x = 1; @endphp"))


def protected_in_token_rows(*, lexical_only=False):
    for newline in (" ", "\n", "\r\n", "\r"):
        for context in ("{}|", "{}\nZ", '<b title="{}">Z</b>'):
            for family, opening, closing in (
                ("verbatim", "@verbatim", "@endverbatim"),
                ("php", "@php", "@endphp"),
                ("raw-echo", "{!!", "!!}"),
                ("raw-php", "<?php", "?>"),
            ):
                inside = opening + newline + "/* @endif */" + newline + closing
                argument = context.format(f"@yield('{inside}', 'ok')")
                # A literal PHP tag splits Blade's inline-HTML token, even
                # inside a directive argument. Keep that #119 shape in the
                # lexical matrix rather than requiring a native stock render.
                if (family == "raw-php") == lexical_only:
                    yield f"{family}-inside-argument", argument, argument
                comment = f"{{{{-- {inside} --}}}}"
                split = f"{{{{-- {opening}{newline} --}}}}X{{{{-- {closing} --}}}}"
                if not lexical_only:
                    source = context.format(f"@if(true)yes @endif{comment}")
                    yield f"{family}-inside-comment", source, source
                if (family in {"raw-php", "raw-echo"}) == lexical_only:
                    source = context.format(f"@if(true)yes @endif{split}")
                    yield f"{family}-across-comments", source, source
    if lexical_only:
        return
    for source in (
        "@yield('@verbatim @endif @endverbatim', 'ok')|",
        "@if(true)yes @endif{{-- @verbatim --}}X{{-- @endverbatim --}}|",
    ):
        yield "round-15-regression", source, source


def component_rows(*, lexical_only):
    # The mounted app uses empty component views to expose writes at the call
    # boundary, and a panel that actually forwards its named and default slots.
    # The lexical batch can also ask questions about invalid PHP/Rust pairs.
    attributes = {
        "literal-directive": ('title="x@if"', 'title="x@endif"', 'title="x@if2"'),
        "extra-directive": ('data-title="x@if"', 'data-title="x@endif"'),
        "echo": ("""title="{{ 1 }}" """, """title="{{ 'a' }}" """,
                 """title="{!! 'a' !!}" """, """title="@{{ 1 }}" """),
        "php-close-quoted": ("""title="{{ '?>' }}" """, """title="a'{{ '?>' }}'b" """,
                             """title='{{ "?>" }}' """),
        "echo-trim": tuple('title="{{'+space+'1'+space+'}}"'
                           for space in ("\u00a0", "\u2003", "\u200b", "\ufeff")),
        "colon": (':foo-bar="1" ::class="active"', ':title="true" ::title="x@if"'),
        "event": ('@click="open = !open"', '@click.stop="x@if"'),
        "quotes": ("""title="don't" """, """title='has "quotes"' """, 'title=""', 'title=bare'),
        "attribute-directive": ("""@class(['box' => true])""", """@style(['color: red'])"""),
    }
    lexical = {
        "literal-php": (
            """title="<?= '?>' ?>it's HTML" """,
            """title="<?php /* ?> */ echo '?>'; ?>all's good" """,
            """title="<?php // ?>it's HTML" """,
            """title="<?php echo `?>`; ?>it's HTML" """,
            """title="<?php\f echo '?>'; ?>it's HTML" """,
            """title="<? echo '?>'; ?>it's HTML" """,
            """title="<?php echo <<<TEXT\r\n?>'inside\r\nTEXT; ?>it's HTML" """,
            """title="<?php echo <<<'TEXT'\n?>'inside\nTEXT; ?>it's HTML" """,
            """title='{{ "${functionCall("?>")}" }}' """,
        ),
        "attr-bag-short": ("""{{ $attributes }} :$foo""", """{{ $attributes->only('title') }}"""),
        "echo-semicolon": ("""title="{{ 1; }}" """, """title="{{ 1;\u00a0 }}" """),
        "echo-lexical": ("""title="{{{ '?>' }}}" """, """title="@{{{ '?>' }}}" """,
                         """title="{{ 'a\\' }}\r\n'" """),
        "binding-details": (':title="0" :foo-bar="10.0e2" bind:bind:foo-bar',
                            '::title bind:::title="2" title="replacement"'),
        "attr-keys": ('%%data="x@if" 00="a" 0="b" 1="c"', 'foo-bar="a" foo_bar="x@if"'),
    }
    for family, attrs in (lexical if lexical_only else attributes).items():
        for attr in attrs:
            for tag in ("ab", "card", "wp66-class"):
                for shape in (f'<x-{tag} {attr.strip()} />', f'<x:{tag} {attr.strip()}>body</x:{tag}>'):
                    yield family, shape, shape
    if lexical_only:
        # Valid token_get_all halting with an opaque non-PHP tail. Input
        # escaping differs, but the preceding marker edits must be identical.
        source = """@if(true) A @endif|<x-ab title="<?php __halt_compiler();it's data" />"""
        yield "php-halt-compiler-inline-html", source, source
    else:
        for family, tags in {
            "component-anonymous-namespace": ("ui::alert", "ending::panel", "ui::group.item"),
            "component-package-namespace": ("wp66-package::panel",),
            "component-anonymous-path": (
                "wp66-loose",
                "wp66-path::wp66-repeat",
                "wp66-path::wp66-prefixed",
                "wp66-path::wp66-shared",
                "wp66-order",
            ),
        }.items():
            for tag in tags:
                for source in (f"<x-{tag} />", f"<x:{tag}>body</x:{tag}>"):
                    yield family, source, source
    if lexical_only:
        for slot in ("<x-slot:my-title name='other' 8='eight' :other='false'>S</x-slot:my-title>",
                     '<x-slot:my-title name="" :name="1">S</x-slot>',
                     '<x-slot:my-title bind:name="false" name="overwritten">S</x-slot>',
                     '<x-slot:0>S</x-slot:0>', '<x-wp66-panel><x-slot:title>S</x-slot:title>T</x-wp66-panel>',
                     '<x-wp66-panel><x-slot:title data-name="x@if">S</x-slot:title>|T</x-wp66-panel>',
                     '<x-slot title="x@if" />',
                     """<x-dynamic-component :component="'ab'" :other="foo()" />"""):
            yield "slot-or-dynamic-lexical", slot, slot
    else:
        for slot in ("<x-slot:title>S</x-slot:title>", "<x-slot name='title'>S</x-slot>",
                     """<x-slot :name="'title'">S</x-slot>"""):
            source = f"<x-wp66-panel>{slot}|T</x-wp66-panel>"
            yield "slot", source, source
        for source in ('@if(false)<x-ab title="x@if" />@endif|',
                       '@if(true)<x-ab title="x@if" />@endif|',
                       '<x-ab title="x@if" /> <x-ab title="x@if" />',
                       '<x-ab title="x@if">{{--hidden--}}</x-ab>|',
                       '<x-{{--name--}}ab title="x@if" />'):
            yield "component-anchor", source, source


def rows_for(seed, n):
    if seed in {"component-tags", "component-tag-sites"}:
        return list(component_rows(lexical_only=seed == "component-tag-sites"))
    if seed == "names":
        return list(directive_name_rows())
    if seed == "argument-sites":
        return list(argument_site_rows())
    if seed == "arguments":
        return list(directive_argument_rows())
    if seed == "overlaps":
        return list(overlap_rows()) + list(round12_rows())
    if seed == "comment-in-token":
        return list(comment_in_token_rows())
    if seed == "protected-in-token-sites":
        return list(protected_in_token_rows(lexical_only=True))
    if seed == "protected-in-token":
        return list(protected_in_token_rows())
    if seed == "protected-arguments":
        return list(protected_argument_rows())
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

def oracle(rows, *, markers=True, strip=False, full=False, dump_input=False):
    cases = {f"i{i}": php for i, (_, _, php) in enumerate(rows)}
    proc = subprocess.run(
        ["php8.4", str(ORACLE)], input=json.dumps(cases), check=True,
        encoding="utf-8", stdout=subprocess.PIPE,
        env={**os.environ, "MARKERS": "on" if markers else "off",
             "STRIP_MARKER_SITES": "1" if strip else "",
             "FULL_RENDER": "1" if full else "",
             "DUMP_PRECOMPILER_INPUT": "1" if dump_input else ""},
    )
    lines = proc.stdout.splitlines()
    if len(lines) != len(rows):
        raise SystemExit(f"expected {len(rows)} native rows, got {len(lines)}")
    for i, ((cls, rs, php), line) in enumerate(zip(rows, lines, strict=True)):
        id_, result = line.split(" ", 1)
        if id_ != f"i{i}":
            raise SystemExit(f"invalid or out-of-order oracle line {line!r}")
        extra = {}
        if dump_input:
            result, prepared = result.rsplit(" input=", 1)
            extra["precompiler_input"] = json.loads(prepared)
        if result.startswith(("ERROR ", "PRECOMPILER_ERROR ")):
            category, rest = result.split(" ", 1)
            error, count = rest.rsplit(" calls=", 1)
            row = dict(rust=rs, native=None, error=error, calls=int(count), **{"class": cls}, **extra)
            if category == "PRECOMPILER_ERROR":
                row["native_precompiler_error"] = error
            yield row
            continue
        output, count = result.rsplit(" calls=", 1)
        assert count == "0", f"unexpected callback {line}"
        html = json.loads(output)
        if cls == "repeated-negated-comparison":
            # The first opener is literal, so substitute its corresponding
            # Rust source spelling. Compare everything else byte-for-byte.
            html = html.replace("$a<!$b", "a<!b")
        yield dict(rust=rs, native=html, calls=int(count), **{"class": cls}, **extra)

def record(rows, excluded, *, native_errors=frozenset(), start=0, full=False):
    for i in range(0, len(rows), 2048):
        batch = rows[i:i + 2048]
        for j, (stock, original, marked) in enumerate(zip(
            oracle(batch, markers=False, full=full), oracle(batch, full=full, dump_input=True),
            oracle(batch, strip=True, full=full), strict=True,
        )):
            index = start + i + j
            precompiler_error = original.get("native_precompiler_error")
            assert "native_precompiler_error" not in stock, "markers-off precompiler ran"
            assert precompiler_error == marked.get("native_precompiler_error"), (index, precompiler_error, marked)
            assert bool(precompiler_error) == (index in native_errors), (index, precompiler_error)
            if precompiler_error:
                yield {**original, "stock": stock["native"], "full": full}, False, False
                continue
            changed = (stock["native"], normalize_error(stock.get("error")), stock["calls"]) != (
                marked["native"], normalize_error(marked.get("error")), marked["calls"]
            )
            disagreement = changed and index not in excluded
            if disagreement:
                print("CROSS-CHECK", index, repr(batch[j]), stock, marked, flush=True)
            yield {**original, "stock": stock["native"], "full": full}, changed, disagreement

if __name__ == "__main__":
    seed = sys.argv[1]
    rows = rows_for(seed, int(sys.argv[2]) if len(sys.argv) > 2 else 0)
    n = len(rows)
    OUT.mkdir(parents=True, exist_ok=True)
    output = OUT / f"native-{seed}-{n}.jsonl"
    exclusion_path = OUT / f"trace-{seed}-{n}-exclusions.jsonl"
    excluded = {json.loads(line)["row"] for line in exclusion_path.read_text().splitlines()}
    native_error_path = OUT / f"trace-{seed}-{n}-native-errors.jsonl"
    native_errors = {json.loads(line)["row"] for line in native_error_path.read_text().splitlines()}
    changed = disagreements = input_differences = 0
    sites = OUT / f"trace-{seed}-{n}-sites.jsonl"
    with output.open("w") as file, sites.open() as inputs:
        for row, strip_changed, disagreement in record(rows, excluded, native_errors=native_errors, full=seed in {"arguments", "comment-in-token"}):
            changed += strip_changed
            disagreements += disagreement
            expected = json.loads(next(inputs))["prepared"]
            prepared = row.pop("precompiler_input")
            if expected != prepared:
                input_differences += 1
                if input_differences <= 10:
                    print("MOUNT INPUT", repr(expected), repr(prepared))
            file.write(json.dumps(row) + "\n")
        assert next(inputs, None) is None
    print(output, collections.Counter(cls for cls, _, _ in rows))
    print(f"native_strip_changes={changed} cross_check_disagreements={disagreements} native_precompiler_errors={len(native_errors)} mounted_input_rows={n} mounted_input_differences={input_differences}")
    assert disagreements == input_differences == 0
