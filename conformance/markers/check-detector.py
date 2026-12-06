"""Pin both outcomes of the generalized token-sequence detector."""
import json
import os
import subprocess

from generate import HERE

CASES = [
    ("X@if(false){{ $probe() }}|@if(false)Z @endif", True),
    ("X@if($test()){{ $probe() }}|@if($test())Z @endif", True),
    ("@if(false)X@endif|{{ $probe() }} @endif Z", True),
    ("@if(true)X@endif|{{ $probe() }} @endif Z", True),
    ("@if(true){{ $probe() }}@endif@@endif {{--c--}} (x)", True),
    ("@if(true){{ $probe() }} @endif @@endif {{--c--}} (x)", False),
    ("X@if(false)Y|@if(false)Z @endif", False),
    ("X@if(false)@{{ 'Y' }}|@if(false)Z @endif", False),
    ("@if(false)X@endif|@{!! 'Y' !!} @endif Z", False),
    ("@if(false)X@endif|{{ '@unknown' }} @endif Z", False),
    ("@if(true)@endif@@Z{{--c--}} (x)", False),
    ("@foreach($rows as $n) @continue($n == 1) @endforeach", False),
    ("@foreach($rows as $n) @break(2) @endforeach", False),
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
