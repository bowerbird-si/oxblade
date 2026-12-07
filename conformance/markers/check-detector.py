"""Pin both outcomes of the generalized token-sequence detector."""
import json
import os
import subprocess

from generate import HERE, record, round12_rows

CASES = [
    ("X@if(false){{ $probe() }}|@if(false)Z @endif", True),
    ("X@if($test()){{ $probe() }}|@if($test())Z @endif", True),
    ("@if(false)X@endif|{{ $probe() }} @endif Z", True),
    ("@if(true)X@endif|{{ $probe() }} @endif Z", True),
    ("@if(true){{ $probe() }}@endif@@endif {{--c--}} (x)", True),
    ("@if(true){{ $probe() }} @endif @@endif {{--c--}} (x)", False),
    ("X@if(false)Y|@if(false)Z @endif", True),
    ("X@if(false)@{{ 'Y' }}|@if(false)Z @endif", True),
    ("@if(false)X@endif|@{!! 'Y' !!} @endif Z", True),
    ("@if(false)X@endif|{{ '@unknown' }} @endif Z", False),
    ("@if(true)@endif@@Z{{--c--}} (x)", True),
    ("@foreach($rows as $n) @continue($n == 1) @endforeach", False),
    ("@foreach($rows as $n) @break(2) @endforeach", False),
    ("@foreach($rows as $n) @continue('a?>b' == 'b') @endforeach", False),
    ("X@if(false)|@if(false)Y@if(false)|@if(false)A @endif @endif", True),
    ("X@if(false){{ 'Y' }}|@if(false)Z @endif@@Z (x)", True),
    ("@if(false)X@endif|@verbatim Y @endverbatim @endif Z", False),
    ("@if(true)X@endif| @endif\nZ", False),
    ("@if(true)X@endif| @endif\r\nZ", False),
    ("@if(true)X@endif| @endif\rZ", False),
    ("@if(true)X@endif| @endif\r{{-- --}}\nZ", False),
    ("@if(true)X@endif| @endif", False),
    ("@unknown(')@endif')|", False),
    ("@class(['@endif'])\n|", False),
    ("@json(')@endif')|", True),
]

def invoke(script, data, **env):
    return subprocess.run(
        ["php8.4", str(HERE / script)], input=data, encoding="utf-8",
        env={**os.environ, **env}, capture_output=True, check=True,
    ).stdout

traces = invoke("trace.php", "".join(json.dumps(source) + "\n" for source, _ in CASES))
for (source, excluded), line in zip(CASES, traces.splitlines(), strict=True):
    trace = json.loads(line)
    assert (isinstance(trace, list) if excluded else trace is None), (source, trace)
print(f"{len(CASES)} source-detector cases passed")

probe = json.dumps({"probe": CASES[4][0]})
off = invoke("native.php", probe, MARKERS="off")
on = invoke("native.php", probe, MARKERS="on")
assert off.startswith('probe ERROR syntax error, unexpected token "endif"'), off
assert off.rstrip().endswith(" calls=0"), off
body, count = on.strip().removeprefix("probe ").rsplit(" calls=", 1)
assert count == "1", on
assert json.loads(body) == (
    "<!--[if BLOCK]><![endif]-->outside<!--[if ENDBLOCK]><![endif]-->"
    "@endif(x)<!--[if ENDBLOCK]><![endif]-->"
), on
print("escaped closer: stock compile error and zero callbacks, native markers-on render and one callback")

# These bytes were captured from the mounted oracle rather than generated
# from the planner. The recording path restores only new marker-boundary
# consumption, not the newline PHP already consumed on a stock directive.
closer = "@if(true)X@endif| @endif"
cases = {
    "verbatim": "@if(false)X@endif|@verbatim Y @endverbatim @endif Z",
    "repeated": "X@if(false)|@if(false)Y@if(false)|@if(false)A @endif @endif",
    "escape": "X@if(false){{ 'Y' }}|@if(false)Z @endif@@Z (x)",
    "quoted": "@foreach($rows as $n) @continue('a?>b' == 'b')X @endforeach",
    "lf": closer + "\nZ",
    "crlf": closer + "\r\nZ",
    "split-crlf": closer + "\r{{-- --}}\nZ",
    "cr": closer + "\rZ",
    "eof": closer,
    "include-trim": "@include('wp66-trim-partial')",
    "authored-marker": "<!--[if BLOCK]><![endif]--><!--[if ENDBLOCK]><![endif]-->",
    "authored-marker-with-site": "@if(true)<!--[if BLOCK]><![endif]--> @endif",
    "literal-names": "@iF2(x) @EnDiF_foo",
    "letter-suffix": "@ifExtra(x) @endifExtra",
    "overlap": "@unknown(')@endif')|",
    "overlap-inner-only": "@unknown(')@endif')Z",
    "class-lf": "@class(['@endif'])\n|",
}

for index, (_, source, _) in enumerate(round12_rows()):
    if index < 4:
        cases[f"attribute-balance-{index}"] = source

def recorded(mode, strip=""):
    result = {}
    for line in invoke("native.php", json.dumps(cases), MARKERS=mode,
                       STRIP_MARKER_SITES=strip).splitlines():
        name, body = line.split(" ", 1)
        html, calls = body.rsplit(" calls=", 1)
        assert calls == "0", line
        result[name] = json.loads(html)
    return result

old, native, stripped = recorded("off"), recorded("on"), recorded("on", "1")
OPEN = "<!--[if BLOCK]><![endif]-->"
CLOSE = "<!--[if ENDBLOCK]><![endif]-->"
assert native["verbatim"] == OPEN+CLOSE+" Z" and old["verbatim"] == " Z"
assert native["repeated"] == "X@if(false)|"+OPEN+CLOSE and old["repeated"] == "X"
assert native["escape"] == "X@if(false)Y|"+OPEN+CLOSE+"@Z(x)" and old["escape"] == "X@@Z (x)"
assert native["quoted"] == OPEN+" X "+CLOSE
for case, newline in [("lf", "\n"), ("crlf", "\r\n"), ("cr", "\r")]:
    assert old[case] == "X| @endif"+newline+"Z"
    assert native[case] == OPEN+"X| @endif"+CLOSE+"Z"
    assert stripped[case] == old[case]
assert old["split-crlf"] == "X| @endif\r\nZ"
assert native["split-crlf"] == native["crlf"]
assert stripped["split-crlf"] == stripped["crlf"]
assert old["include-trim"] == "A "
assert native["include-trim"] == OPEN+" A "+CLOSE
assert native["eof"] == OPEN+"X| @endif"+CLOSE
assert old["eof"] == stripped["eof"] == "X| @endif"
assert old["include-trim"] == stripped["include-trim"]
assert native["authored-marker"] == old["authored-marker"] == stripped["authored-marker"] == OPEN+CLOSE
assert native["authored-marker-with-site"] == OPEN+OPEN+" "+CLOSE
assert old["authored-marker-with-site"] == stripped["authored-marker-with-site"] == OPEN+" "
assert native["literal-names"] == OPEN+"@iF2(x) @EnDiF_foo"+CLOSE
assert stripped["literal-names"] == old["literal-names"]
assert native["letter-suffix"] == old["letter-suffix"] == stripped["letter-suffix"]
assert native["overlap"] == "@unknown(')@endif"+CLOSE+"')"+CLOSE+"|"
assert native["overlap-inner-only"] == "@unknown(')@endif"+CLOSE+"')Z"
assert native["class-lf"] == 'class="@endif"'+CLOSE+"|"
assert old["class-lf"] == 'class="@endif"\n|'
for case in ("overlap", "overlap-inner-only", "class-lf"):
    assert old[case] == stripped[case]
for index in range(4):
    name = f"attribute-balance-{index}"
    assert native[name] == old[name] + CLOSE
    assert stripped[name] == old[name]
for name in ["Break", "BREAK", "bReAk", "bREAK", "BReAk", "brEAK",
             "Continue", "CONTINUE", "cOnTiNuE", "cONTINUE", "COnTiNuE", "coNTINUE"]:
    # Blade executes the exit case-insensitively. Livewire does not add its
    # early-exit marker, only the closer after an ordinary foreach block.
    rest = "" if name.lower() == "break" else "(true)"
    loop = "@foreach($rows as $n) A @" + name + rest + " X @endforeach"
    [(row, changed, disagreement)] = record([("mixed-exit", loop, loop)], set())
    assert row["native"] == OPEN+" A "+CLOSE and not changed and not disagreement, row
print(f"{len(cases)} native byte fixtures and 12 mixed-case exits passed")

captures = [
    ("@section('s')@if(false)X @endif @endsection @hasSection('s'){{ $probe() }}@else EMPTY @endif", True),
    ("@push('s','inline')@if(true) A @endif|@stack('s')", False),
    ("@prepend('s', 'one,two')@if(true) A @endif|@stack('s')", False),
    ("@push('s','')@if(true) A @endif @endpush", True),
    ("@prepend('s', $content)@if(true) A @endif @endprepend", True),
    ("@pushOnce('s','id')@if(true) A @endif @endPushOnce", True),
    ("@lang @if(true) A @endif @endlang", True),
    ("@lang(['x' => 'A']) @if(true) A @endif @endlang", True),
    ("@lang('hello') @if(true) A @endif", False),
    ("@componentFirst(['a','b']) @if(true) A @endif @endcomponent", True),
    ("@componentFirst(['a','b']) @endcomponentfirst @if(true) A @endif", False),
    ("@section('s', null) @if(true) A @endif @endsection", True),
    ("@component('a')@slot('s', null, []) @if(true) A @endif @endslot @endcomponent", True),
    ("<x-a>@if(true) A @endif</x-a> @if(true) B @endif", True),
    ("<x-a></x-a> @if(true) B @endif", False),
]
# Capture classification is exposed by corpus mode.
trace = subprocess.run(
    ["php8.4", str(HERE / "trace.php"), "corpus"],
    input="".join(json.dumps(source)+"\n" for source, _ in captures),
    encoding="utf-8", capture_output=True, check=True,
).stdout
for (source, capture), line in zip(captures, trace.splitlines(), strict=True):
    assert json.loads(line) == {"tokens": None, "capture": capture}, (source, line)
print("capture suppression is recorded independently of token exclusions")

error = "@if(false)X @endifZZ"
[(row, changed, disagreement)] = record([("same-error", error, error)], set())
assert row["stock"] is None and row["native"] is None and not changed and not disagreement, row
print("matching oracle errors compare equal despite different temporary paths")

long_argument = list(round12_rows())[-1]
trace = invoke("trace.php", json.dumps(long_argument[2]) + "\n")
error = json.loads(trace)["native_precompiler_error"]
assert "regular expression is too large" in error, error
[(row, changed, disagreement)] = record([long_argument], set(), native_errors={0})
assert row["native_precompiler_error"] == error and row["stock"] == long_argument[2]
assert not changed and not disagreement
print("32 KiB literal: native precompiler error counted separately from token and strip changes")
