"""Portable examples for the directive argument and adjacency matrix.

The registry determines the rows. These fixtures only supply the surrounding
syntax, including parents for otherwise orphaned branch/terminator directives.
A literal @ marker inside an argument is written as MARKER. An adjacent
payload is appended to the same statement, rather than to its enclosing block.
"""
from collections import defaultdict

ARGUMENTS = defaultdict(list)
AFTER = defaultdict(list)
# Complete statements can also sit inside a block whose closer abuts them.
AFTER_CLOSER = defaultdict(list)


def fixture(name, before, args, after, *, php=None, complete=False, adjacency=True):
    php_before, php_args, php_after = php or (before, args, after)
    ARGUMENTS[name].append((before + args + after, php_before + php_args + php_after))
    if adjacency:
        # Keep payloads outside the argument; the quotes mark its old site.
        adjacent = (before + args.replace("MARKER", "fixture") + "MARKER" + after,
                    php_before + php_args.replace("MARKER", "fixture") + "MARKER" + php_after)
        AFTER[name].append(adjacent)
        if complete:
            AFTER_CLOSER[name].append(adjacent)


def inline(name, args="('MARKER')", *, before="", after="|Z", php=None,
           complete=True, adjacency=True):
    fixture(name, before + "@" + name, args, after, php=php,
            complete=complete, adjacency=adjacency)


def block(opening, closing, args, *, before="", after="|Z", body=" A ", php_args=None,
          closing_adjacency=True):
    start = before + "@" + opening
    fixture(opening, start, args, body + "@" + closing + after,
            php=(start, php_args, body + "@" + closing + after) if php_args else None,
            adjacency=opening != "switch")
    prefix = start + args.replace("MARKER", "fixture") + body + "@" + closing
    php_prefix = start + (php_args or args).replace("MARKER", "fixture") + body + "@" + closing
    fixture(closing, prefix, "('MARKER')", after, php=(php_prefix, "('MARKER')", after),
            complete=True, adjacency=closing_adjacency)


for name in ("json", "js", "method", "stack", "lang"):
    inline(name)
for name in ("class", "style"):
    inline(name, "(['MARKER'])")
for name in ("checked", "selected", "disabled", "readonly", "required", "bool"):
    inline(name, "('MARKER' == 'MARKER')")
inline("yield", "('MARKER', 'fallback')")
inline("choice", "('MARKER', 1)")
inline("section", "('MARKER', 'X')")
inline("includeif")
inline("includewhen", "(false, 'MARKER')")
inline("includeunless", "(true, 'MARKER')")
inline("include", "('matrix-view', {'value': 'MARKER'})",
       php=("@include", "('matrix-view', ['value' => 'MARKER'])", "|Z"))
inline("includeisolated", "('matrix-view', {'value': 'MARKER'})",
       php=("@includeisolated", "('matrix-view', ['value' => 'MARKER'])", "|Z"))
inline("includefirst", "(['MARKER', 'matrix-view'])")
inline("each", "('matrix-view', [], 'MARKER')")
inline("extends", "('matrix-layout', {'value': 'MARKER'})",
       php=("@extends", "('matrix-layout', ['value' => 'MARKER'])", "|Z"), complete=False)
inline("extendsfirst", "(['MARKER', 'matrix-layout'])", complete=False)
inline("csrf", before="@if(false) ", after=" @endif|Z", complete=False)
for name in ("dump", "dd", "vite", "vitereactrefresh", "fonts"):
    inline(name, before="@if(false) ", after=" @endif|Z", complete=False)
for name in ("props", "aware"):
    inline(name, "(label: String = 'MARKER')",
           before="@if(false) ", after=" @endif|Z",
           php=(f"@if(false) @{name}", "(['label' => 'MARKER'])", " @endif|Z"),
           complete=False)
inline("use", "(str as words /* MARKER */)",
       php=("@use", r"(Illuminate\Support\Str, Words /* MARKER */)", "|Z"), complete=False)
inline("inject", "(value: String /* MARKER */)", before="@if(false) ",
       after=" @endif|Z",
       php=("@if(false) @inject", "('value', 'stdClass' /* MARKER */)", " @endif|Z"),
       complete=False)
inline("unset", "(a, /* MARKER */ b)",
       php=("@unset", "($a, /* MARKER */ $b)", "|Z"))
inline("parent", before="@section('s') ", after=" @endsection|Z", complete=False,
       adjacency=False)

block("if", "endif", "('MARKER' == 'MARKER')")
fixture("endif", "@if(false) A @endif", "('MARKER')", "|Z", complete=True)
block("unless", "endunless", "('MARKER' == '')")
block("isset", "endisset", "(a /* MARKER */)", php_args="($a /* MARKER */)")
block("empty", "endempty", "('MARKER')")
block("while", "endwhile", "('MARKER' == '')")
block("foreach", "endforeach", "(n in ['MARKER'])", php_args="(['MARKER'] as $n)")
block("forelse", "endforelse", "(n in ['MARKER'])", php_args="(['MARKER'] as $n)",
      body=" A @empty B ")
block("for", "endfor", "(n in ['MARKER'])", php_args="($i = 0; $i < 1 /* MARKER */; $i++)")
block("switch", "endswitch", "('MARKER')", body="@case('x')X @break @default Y ")
inline("case", before="@switch('a')@case('a') A ", after=" B @endswitch|Z", complete=False)
inline("default", before="@switch('a')@case('x')X @break ", after=" Y @endswitch|Z",
       complete=False)
for start in ("@if(true) A ", "@if(false) A "):
    inline("elseif", "('MARKER' == 'MARKER')", before=start, after=" B @endif|Z", complete=False)
    inline("else", before=start, after=" B @endif|Z", complete=False)
for name, op in (("break", "== 'MARKER'"), ("continue", "== ''")):
    inline(name, f"('MARKER' {op})", before="@foreach(n in rows) A ", after=" B @endforeach|Z",
           php=(f"@foreach($rows as $n) A @{name}", f"('MARKER' {op})", " B @endforeach|Z"),
           complete=False)

for name in ("error", "env", "session", "context", "can", "cannot", "canany"):
    arg = "(['MARKER'])" if name == "canany" else "('MARKER')"
    block(name, "end" + name, arg)
block("production", "endproduction", "('MARKER')")
for name in ("can", "cannot", "canany"):
    arg = "(['MARKER'])" if name == "canany" else "('MARKER')"
    base = "(['fixture'])" if name == "canany" else "('fixture')"
    inline("else" + name, arg, before=f"@{name}{base} A ", after=f" B @end{name}|Z",
           complete=False)
for name in ("auth", "guest"):
    block(name, "end" + name, "('web' /* MARKER */)")
    inline("else" + name, "('web' /* MARKER */)", before=f"@{name}('web') A ",
           after=f" B @end{name}|Z", complete=False)
for name in ("hassection", "sectionmissing", "hasstack"):
    inline(name, after=" A @endif|Z", complete=False)
block("disk", "enddisk", "('MARKER' == 'MARKER')")
inline("unlessdisk", "('MARKER' == '')", after=" A @enddisk|Z", complete=False)
inline("elsedisk", "('MARKER' == 'MARKER')",
       before="@disk(false) A ", after=" B @enddisk|Z", complete=False)

block("once", "endonce", "('MARKER')")
block("push", "endpush", "('MARKER')")
block("prepend", "endprepend", "('MARKER')")
block("pushonce", "endpushonce", "('s', 'MARKER')")
block("prependonce", "endprependonce", "('s', 'MARKER')")
block("pushif", "endpushif", "(true, 'MARKER')")
inline("elsepushif", "(true, 'MARKER')", before="@pushif(false, 's') A ",
       after=" B @endpushif|Z", complete=False)
inline("elsepush", "('MARKER')", before="@pushif(false, 's') A ",
       after=" B @endpushif|Z", complete=False)
# Do not replay captured markers as part of this matrix. Capture suppression
# is the explicitly deferred PR 1b work, not an occurrence-placement error.
for name in ("endsection", "show", "stop", "append", "overwrite"):
    before = "@if(false) @section('s') A " if name == "show" else "@section('s') A "
    after = " @endif|Z" if name == "show" else "|Z"
    inline(name, before=before, after=after, complete=name != "show")
block("fragment", "endfragment", "('MARKER')", before="@if(false) ", after=" @endif|Z",
      body=" A ", closing_adjacency=True)
AFTER_CLOSER.pop("endfragment")
block("component", "endcomponent", "('matrix-view', {'value': 'MARKER'})",
      php_args="('matrix-view', ['value' => 'MARKER'])")
block("componentfirst", "endcomponentfirst", "(['MARKER', 'matrix-view'])")
block("slot", "endslot", "('MARKER')", before="@component('matrix-view') ",
      after=" @endcomponent|Z", closing_adjacency=False)
inline("lang", "({'x': 'MARKER'})", before="@if(false) ", after=" A @endlang @endif|Z",
       php=("@if(false) @lang", "(['x' => 'MARKER'])", " A @endlang @endif|Z"), complete=False)
inline("endlang", before="@if(false) @lang A ", after=" @endif|Z", complete=False)

# Endverbatim itself is removed before the native precompile. A parenthesis
# after the terminator is literal output, not an argument to the raw block.
AFTER["endverbatim"].append(("@verbatim A @endverbatim()MARKER|Z",) * 2)

# Bare @verbatim has no argument grammar. Its raw-region end can still have
# an immediately following directive, covered by the endverbatim fixture.
NON_PORTABLE = {
    "verbatim": "raw-block opener with no argument grammar",
    "endverbatim": "raw-block terminator with no argument grammar",
    "let": "Rust-only binding",
    "code": "Rust-only code",
    "endcode": "Rust-only code terminator",
    "php": "PHP is intentionally rejected by the Rust parser",
    "endphp": "raw PHP terminator",
}
