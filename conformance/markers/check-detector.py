"""Pin both outcomes of the generalized token-sequence detector."""
import json
import os
import subprocess

from generate import HERE, record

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
}

def recorded(mode, annotate=""):
    result = {}
    for line in invoke("native.php", json.dumps(cases), MARKERS=mode,
                       RECORD_MARKER_NEWLINES=annotate).splitlines():
        name, body = line.split(" ", 1)
        html, calls = body.rsplit(" calls=", 1)
        assert calls == "0", line
        result[name] = json.loads(html)
    return result

old, native, annotated = recorded("off"), recorded("on"), recorded("on", "1")
OPEN = "<!--[if BLOCK]><![endif]-->"
CLOSE = "<!--[if ENDBLOCK]><![endif]-->"
assert native["verbatim"] == OPEN+CLOSE+" Z" and old["verbatim"] == " Z"
assert native["repeated"] == "X@if(false)|"+OPEN+CLOSE and old["repeated"] == "X"
assert native["escape"] == "X@if(false)Y|"+OPEN+CLOSE+"@Z(x)" and old["escape"] == "X@@Z (x)"
assert native["quoted"] == OPEN+" X "+CLOSE
for case, newline in [("lf", "\n"), ("crlf", "\r\n"), ("cr", "\r")]:
    assert old[case] == "X| @endif"+newline+"Z"
    assert native[case] == OPEN+"X| @endif"+CLOSE+"Z"
    assert annotated[case] == OPEN+"X| @endif<!--oxblade-marker-ENDBLOCK-"+newline.encode().hex()+"-->Z"
assert old["split-crlf"] == "X| @endif\r\nZ"
assert native["split-crlf"] == native["crlf"]
assert annotated["split-crlf"] == annotated["crlf"]
assert old["include-trim"] == "A "
assert native["include-trim"] == OPEN+" A "+CLOSE
assert native["eof"] == annotated["eof"] == OPEN+"X| @endif"+CLOSE
print(f"{len(cases)} native byte fixtures passed")

captures = [
    ("@section('s')@if(false)X @endif @endsection @hasSection('s'){{ $probe() }}@else EMPTY @endif", True),
    ("@push('s','inline')@if(true) A @endif|@stack('s')", False),
    ("@prepend('s', 'one,two')@if(true) A @endif|@stack('s')", False),
    ("@push('s','')@if(true) A @endif @endpush", True),
    ("@prepend('s', $content)@if(true) A @endif @endprepend", True),
    ("@pushOnce('s','id')@if(true) A @endif @endPushOnce", True),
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
