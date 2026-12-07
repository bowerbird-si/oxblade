#!/usr/bin/env python3
"""Compare bounded numeric and variable-flow Blade templates with Laravel and oxblade v0.3.3."""

import argparse
import concurrent.futures
from decimal import Decimal
import json
import os
from pathlib import Path
import random
import re
import subprocess
import tempfile
from write_matrix import matrix

SEED = 0x67CDA2C
PROFILES = {
    "int": (["-3", "-2", "-1", "0", "1", "2", "3", "5"], ["1", "2", "3", "4"]),
    "float": (["-3.5", "-2.0", "-1.25", "0.0", "1.0", "2.5", "3.25", "5.0"],
              ["1.0", "1.5", "2.0", "2.5"]),
    "string": (["-3", "-2.5", "-1", "0", "1", "2.0", " 3", "5e0"], ["1", "1.5", "2", "3e0"]),
    "untyped": (["-3", "-2.5", "-1", "0", "1", "2", "3.25", "5e0"], ["1", "1.5", "2", "3e0"]),
}
BODIES = {
    "auth-skip": '@php($n = 2)@if($flag)@auth @php($n = 0.5)@endauth @else @php($n = 1.5)@endif{{ $n + 1.0 }}',
    "auth-skip-jump": '@php($n = 0.5)@foreach([1, 2] as $i)@if($flag)@auth @php($n = 0.0)@break @endauth @php($n = +$x)@continue @endif @php($n = 0.0)@endforeach{{ $n + 1.0 }}',
    "foreach-new-binding": '@foreach(array_slice([1], 0, (int)$flag) as $i)@endforeach{{ ($i ?? 0) + 1.0 }}',
    "guarded-break": '@php($n = 0.5)@foreach([1, 2] as $i)@guest @if($flag)@php($n = +$x)@break @endif @endguest @php($n = 0.0)@endforeach{{ $n + 1.0 }}',
    "guarded-continue": '@php($n = 0.5)@foreach([1, 2] as $i)@php($n += 1.0)@env("production")@if($flag)@php($n = +$x)@continue @endif @endenv @php($n = 0.0)@endforeach{{ $n + 1.0 }}',
    "isset-skip": '@php($n = 2)@php($maybe = array_slice([1], 0, (int)$flag))@isset($maybe[0])@php($n = +$x)@endisset{{ $n + 1.0 }}',
    "php-foreach-reuse": '@php $i = 0.5; foreach ([1, 2] as $i) { for ($j = $i; $j < 3; $j++) {} } @endphp\n{{ $i + 1.0 }}',
    "blade-foreach-reuse": '@php($i = 0.5)@foreach([1, 2] as $i)@for($j = $i; $j < 3; $j++)<i>{{ $j }}</i>@endfor @endforeach{{ $i + 1.0 }}',
    "foreach-zero-or-more": '@php($i = 0.5)@foreach(array_slice([1, 2], 0, (int)$flag) as $i)@endforeach{{ $i + 1.0 }}',
    "foreach-key-and-value": '@php($k = 0.5)@php($n = 0.5)@foreach([1, 2] as $k => $n)@endforeach{{ $k + 1.0 }}|{{ $n + 1.0 }}',
    "blade-first-assignment": '@if($flag)@php($n = +$x)@endif{{ ($n ?? 0) + 1.0 }}',
    "forelse-first-assignment": '@forelse([] as $i)@empty @php($n = +$x)@endforelse{{ ($n ?? 0) + 1.0 }}',
    "standalone-first-assignment": '@php { $n = +$x; } @endphp\n{{ $n + 1.0 }}',
    "php-first-conditional": '@php if ($flag) { $n = +$x; } @endphp\n{{ ($n ?? 0) + 1.0 }}',
    "string-to-number": '@php($n = "2")@foreach([1, 2] as $i){{ $n === "2" }}|@php($n = 2)@endforeach{{ $n === "2" }}',
    "php-string-to-number": '@php $n = "2"; $s = ""; foreach ([1, 2] as $i) { $s = $s . ($n === "2" ? "T" : "F"); $n = 2; } @endphp\n{{ $s }}',
    "unary": '{{ abs(-$x) }}|{{ +(-$x) }}|{{ abs(+($x - $y)) }}',
    "arithmetic": '{{ $x + $y }}|{{ $x - $y }}|{{ $x * $y }}',
    "division": '{{ $x / $y }}|{{ X_MOD % Y_MOD }}',
    "rounding": '{{ floor($x / $y) }}|{{ ceil($x / $y) }}|{{ round($x + $y, 1) }}',
    "comparison": '{{ X_CMP <=> Y_CMP }}|{{ X_CMP < Y_CMP }}|{{ X_CMP <= Y_CMP }}|{{ X_CMP > Y_CMP }}|{{ X_CMP >= Y_CMP }}|{{ $x == $y }}|{{ $x != $y }}|{{ $x === $y }}',
    "match": '{{ floor(match($flag) {true => +$x, default => 1.5}) }}',
    "ternary": '{{ ceil($flag ? +$x : 1.5) }}|{{ abs($flag ? 2 : 1.5) }}',
    "coalesce": '{{ floor((+$x) ?? 1.5) }}|{{ ($flag ? +$x : null) ?? 1.5 }}',
    "compound-float": '@php $n = 0.5; $n += +$x; $n -= +$y; @endphp\n{{ $n }}',
    "compound-int": '@php $n = 2; $n += +$x; $n -= +$y; @endphp\n{{ $n }}',
    "compound-number": '@php $n = +$x; $n *= $y; $n /= $y; TRUNCATE_N$n %= Y_MOD; @endphp\n{{ $n }}',
    "compound-string": '@php $n = "2.5"; $n -= $x; @endphp\n{{ $n }}',
    "for": '@for($i = 0; $i < $y; $i++)<i>{{ $i }}</i>@endfor',
    "while": '@php($n = +$x)@while($n < $y)<i>{{ $n }}</i>@php($n++)@endwhile',
    "while-carried": '@php($n = 0)@while($n < 2)@php($n += 1.5 + +$y)@endwhile{{ floor($n) }}',
    "php-branch": '@php $n = 2; if ($flag) { $n = +$x; } else { $n = 1.5; } @endphp\n{{ floor($n) }}',
    "blade-branch": '@php($n = 2)@if($flag)@php($n = +$x)@else@php($n = 1.5)@endif{{ floor($n) }}',
    "reject": '{{ collect([1, 2])->reject(+$x)->count() }}|{{ collect([0, 1, 2])->reject(+$y)->count() }}',
    "intdiv": '{{ intdiv((int)(+$x), (int)(+$y)) }}|{{ round((+$x) / $y, 2) }}',
    "php-for-carried": '@php $n = 1; for ($i = 0; $i < 2; $i++) { $n += +$y; } @endphp\n{{ floor($n) }}',
    "php-break": '@php $n = 0.5; for ($i = 0; $i < 2; $i++) { if ($flag) { $n = +$x; break; } $n = 0.0; } $n += 1.0; @endphp\n{{ $n }}',
    "php-continue": '@php $n = 0.5; foreach ([0, 1, 2] as $i) { $n += 1.0; if ($flag) { $n = +$x; continue; } $n = 0.0; } $n += 1.0; @endphp\n{{ $n }}',
    "php-numbered-break": '@php $n = 0.5; for ($i = 0; $i < 2; $i++) { foreach ([1, 2] as $j) { if ($flag) { $n = +$x; break 2; } } $n = 0.0; } $n += 1.0; @endphp\n{{ $n }}',
    "php-numbered-continue": '@php $n = 0.5; for ($i = 0; $i < 2; $i++) { foreach ([0, 1] as $j) { while ($j < 1) { if ($flag) { $n = +$x; continue 3; } break; } } $n = 0.0; } $n += 1.0; @endphp\n{{ $n }}',
    "php-block": '@php $n = 0.5; { if ($flag) { $n = +$x; } } $n += 1.0; @endphp\n{{ $n }}',
    "php-back-edge-chain": '@php $a = 0.5; $b = 0.5; for ($i = 0; $i < 3; $i++) { $b += 1.0; if ($flag) { $b = $a; $a = +$x; continue; } $b = 0.0; } @endphp\n{{ $b + 1.0 }}',
    "blade-break": '@php($n = 0.5)@for($i = 0; $i < 2; $i++)@if($flag)@php($n = +$x)@break @endif @php($n = 0.0)@endfor @php($n += 1.0){{ $n }}',
    "blade-guarded-break": '@php($n = 0.5)@foreach([1, 2] as $i)@php($n = +$x)@break($flag)@php($n = 0.0)@endforeach @php($n += 1.0){{ $n }}',
    "blade-continue": '@php($n = 0.5)@foreach([1, 2] as $i)@php($n += 1.0)@if($flag)@php($n = +$x)@continue @endif @php($n = 0.0)@endforeach @php($n += 1.0){{ $n }}',
    "blade-guarded-continue": '@php($n = 0.5)@php($i = 0)@while($i < 2)@php($i++)@php($n += 1.0)@php($n = +$x)@continue($flag)@php($n = 0.0)@endwhile @php($n += 1.0){{ $n }}',
    "blade-numbered-break": '@php($n = 0.5)@foreach([1, 2] as $i)@foreach([1, 2] as $j)@if($flag)@php($n = +$x)@break(2)@endif @endforeach @php($n = 0.0)@endforeach @php($n += 1.0){{ $n }}',
    "blade-numbered-continue": '@php($n = 0.5)@foreach([1, 2] as $i)@php($n += 1.0)@foreach([1, 2] as $j)@if($flag)@php($n = +$x)@continue(2)@endif @endforeach @php($n = 0.0)@endforeach @php($n += 1.0){{ $n }}',
    "blade-switch": '@php($n = 0.5)@foreach([1, 2] as $i)@switch($flag ? (abs((int)$x) % 2) : 2)@case(0)@php($n = +$x)@case(1)@php($n += 1.0)@break @default @php($n = 0.0)@endswitch @endforeach @php($n += 1.0){{ $n }}',
    "blade-switch-continue": '@php($n = 0.5)@foreach([1, 2] as $i)@php($n += 1.0)@switch($flag)@case(true)@php($n = +$x)@continue(2)@default @php($n = 0.0)@endswitch @endforeach @php($n += 1.0){{ $n }}',
    "blade-forelse": '@php($n = 0.5)@forelse(array_slice([1], 0, (int)$flag) as $i)@php($n = +$x)@break @empty @php($n = 0.0)@endforelse @php($n += 1.0){{ $n }}',
    "blade-match-in-loop": '@php($n = 0.5)@foreach([1, 2] as $i)@if($flag)@php($n = match($i) {1 => +$x, default => +$y})@continue @endif @php($n = 0.0)@endforeach @php($n += 1.0){{ $n }}',
}


# The generated component does not receive these locals from its caller.
# Initialize them to the PHP default explicitly so the migrator can prove it.
FLOW_BODIES = {
    "conditional-index-write": '@php($n = null)@if($flag)@php($n = [5])@endif @php($n[0] = 4){{ $n[0] }}',
    "conditional-nested-index-write": '@if($flag)@php($n = [[5]])@else @php($n = [[6]])@endif @php($n[0][0] = 4){{ $n[0][0] }}',
    "conditional-append": '@php($n = null)@if($flag)@php($n = [5])@endif @php($n[] = 4){{ count($n) }}',
    "nullable-loop-carried": '@php($n = null)@foreach([1, 2] as $i){{ $n === null ? 1 : 0 }}@php($n = $i)@endforeach',
    "nullable-guarded-back-edge": '@php($n = null)@foreach([1, 2, 3] as $i){{ $n !== null ? 1 : 0 }}@if($flag)@php($n = "2")@continue @endif @php($n = null)@endforeach',
    "foreach-key-value-alias": '@php($i = 5)@foreach([6, 7] as $i => $i){{ $i }}|@endforeach{{ $i }}',
    "foreach-new-key-value-alias": '@foreach(["a" => 6, "b" => 7] as $i => $i){{ $i }}|@endforeach{{ $i }}',
    "foreach-destructured-key-alias": '@php($i = "old")@foreach([[6, 7], [8, 9]] as $i => [$i, $v]){{ $i }}:{{ $v }}|@endforeach{{ $i }}',
    "foreach-key-alias-existing": '@php($i = 5)@foreach(array_slice([6, 7], 0, (int)$flag) as $i => $v){{ $i }}:{{ $v }}|@endforeach{{ $i }}',
    "foreach-value-alias-existing": '@php($i = 5)@foreach(array_slice([6, 7], 0, (int)$flag) as $k => $i){{ $k }}:{{ $i }}|@endforeach{{ $i }}',
    "for-counter-reused": '@php($i = 8)@for($i = 0; $i < 2; $i++)@endfor{{ $i }}',
    "for-new-counter-zero-or-more": '@for($i = (int)!$flag; $i < 1; $i++)<i>{{ $i }}</i>@endfor{{ $i }}',
    "for-counter-break-continue": '@php($i = 8)@for($i = 6; $i > 0; $i -= 2)@if($flag)@break @endif @continue @endfor{{ $i }}',
    "php-for-counter-reused": '@php $i = 8; for ($i = 1; $i <= 5; $i += 2) { if ($flag) { break; } continue; } @endphp\n{{ $i }}',
    "conditional-index-json-shape": '@php($n = null)@if($flag)@php($n = [5])@endif @php($n[0] = 4)@json($n)',
    "conditional-nested-autovivification": '@php($n = null)@if($flag)@php($n = [[5]])@endif @php($n[0][0] = 4)@json($n)',
    "sparse-array-write": '@php($n = [5])@php($n[$flag ? 3 : 1] = 4)@json($n)',
    "for-body-mutated": '@for($i = 0; $i < 4; $i++){{ $i }}@php($i++)@endfor',
    "for-body-mutated-closer-args": '@for($i = 0; $i < 4; $i++){{ $i }}@php($i++)@endfor()',
    "for-predeclared-closer-args": '@php($i = 8)@for($i = 0; $i < 2; $i++){{ $i }}@endfor()',
    "for-nonnumeric-update": '@php($i = 8)@for($i = 0; $i < 2; $i++){{ $i }}@php($i = $flag ? "a" : "Az9")@endfor|{{ $i }}',
    "php-for-body-mutated": '@php $seen = ""; for ($i = 0; $i < 4; $i++) { $seen = $seen . $i; $i++; } @endphp\n{{ $seen }}',
    "sparse-foreach-integer-keys": "@php($a = [5])@php($a[3] = 4)@foreach($a as $k => $v){{ $k === 3 ? 'Y' : 'N' }}@endforeach",
    "destructured-counter": '@for($i = 0; $i < 4; $i++){{ $i }}@php([$i] = [3])@endfor',
    "destructured-existing-locals": '@php($a = 1)@php($b = 2)@if(true)@php(list($a, $b) = [$b, $a])@endif{{ $a }}{{ $b }}',
    "indexed-list-retains-type": '@php($a = [1, 2])@php($a[0] = 4)@json(array_reverse($a))',
    "conditional-nested-append": '@php($a = null)@if($flag)@php($a = [[5]])@endif @php($a[0][] = 4)@json($a)',
    "first-indexed-write": '@php($a = null)@php($a[0] = 4)@json($a)',
    "nested-string-offset": "@php($a = ['xy'])@php($a[0][$flag ? 0 : 1] = 'z')@json($a)",
    "nested-named-write": '@php($a = ["wrapper" => null])@php($a["wrapper"]["value"] = +$x)@json($a)',
    "nested-named-coalesce": '@php $a = $flag ? ["wrapper" => ["class" => "wide"]] : []; $a["wrapper"]["class"] = $a["wrapper"]["class"] ?? "narrow"; $a["wrapper"]["class"] = $a["wrapper"]["class"]." required"; @endphp\n@json($a)',
    "nested-named-conditional": '@php $a = $flag ? ["wrapper" => ["class" => "wide"]] : []; if (!isset($a["wrapper"]["class"])) { $a["wrapper"]["class"] = "narrow"; } @endphp\n@json($a)',
    "nested-named-foreach": '@php $a = $flag ? [["value" => +$x]] : ["item" => ["value" => +$y]]; foreach ($a as $k => $v) { $a[$k]["class"] = $v["class"] ?? "wide"; } @endphp\n@json($a)',
    "nested-named-attribute-keys": '@php $a = ["attrs" => [2 => "ignored", "name" => "field"], "obj" => json_decode(\'{"2":"object"}\')]; $a["attrs"]["class"] = $flag ? "wide" : "narrow"; @endphp\n@foreach($a["attrs"] as $k => $v)@if(is_string($k)){{ $k }}={{ $v }}|@endif @endforeach @foreach($a["obj"] as $k => $v)@if(is_string($k)){{ $k }}={{ $v }}@endif @endforeach',
    "nested-named-first-loop-write": '@php $seen = ""; $a = null; foreach ([0, 1] as $i) { $seen = $seen.($a[0]["value"] ?? "none")."|"; $a[$i]["value"] = $flag ? +$x : +$y; } @endphp\n@json($a)|{{ $seen }}',
}

MATRIX = tuple(matrix())
TOTAL = 64 * (len(BODIES) + len(FLOW_BODIES)) * len(PROFILES) + len(MATRIX)


def cases(seed, matrix_only=False):
    variation = [(x, y, flag) for x in range(8) for y in range(4) for flag in (False, True)]
    random.Random(seed).shuffle(variation)
    # The fixed subset contains two complete variations. Exercise both sides
    # of each conditional there regardless of the seed's initial shuffle.
    opposite = next(i for i, (_, _, flag) in enumerate(variation) if flag != variation[0][2])
    variation[1], variation[opposite] = variation[opposite], variation[1]
    for families in (() if matrix_only else (BODIES, FLOW_BODIES)):
        for x, y, flag in variation:
            for family, body in families.items():
                for profile, (xs, ys) in PROFILES.items():
                    # PHP 8.4 diagnoses implicit fractional-to-integer modulo.
                    # Explicitly truncate fractional values rather than discarding
                    # their diagnostics or silently dropping any generated case.
                    x_value, y_value = Decimal(xs[x]), Decimal(ys[y])
                    x_whole, y_whole = x_value == int(x_value), y_value == int(y_value)
                    # Untyped caller inputs may hold PHP objects, so ordering
                    # operators require proven-plain operands (#123). Keep raw
                    # $x/$y for typed profiles and for == / != / ===.
                    x_cmp = "(+$x)" if profile == "untyped" else "$x"
                    y_cmp = "(+$y)" if profile == "untyped" else "$y"
                    snippet = (body.replace("X_MOD", "$x" if x_whole else "(int)$x")
                               .replace("Y_MOD", "$y" if y_whole else "(int)$y")
                               .replace("X_CMP", x_cmp)
                               .replace("Y_CMP", y_cmp)
                               .replace("TRUNCATE_N", "" if x_whole else "$n = (int)$n; "))
                    yield {
                        "profile": profile,
                        "family": family,
                        "x": xs[x],
                        "y": ys[y],
                        "flag": flag,
                        "body": snippet,
                    }
    rng = random.Random(seed)
    for family, body, deprecation in MATRIX:
        profile = rng.choice(tuple(PROFILES))
        xs, ys = PROFILES[profile]
        # Always exercise both outcomes of the maybe-empty loops.
        flag = not family.endswith("/empty")
        if rng.choice((False, True)) and family.startswith("write/"):
            body = body.replace(" = 7;", " = +$x;")
        yield dict(profile=profile, family=family, x=rng.choice(xs), y=rng.choice(ys),
                   flag=flag, body=body, matrix=True, deprecation=deprecation)


def component(name, case):
    def attr(key):
        value = case[key]
        bound = case["profile"] in ("int", "float")
        if case["profile"] == "untyped" and key == "x":
            # Untyped props see numeric strings as well as native numeric values.
            bound = re.fullmatch(r"-?\d+", value) is not None
        return f'{":" if bound else ""}{key}="{value}"'

    flag = "true" if case["flag"] else "false"
    defaults = {"string": ("'1'", "'2'"), "float": ("1.0", "2.0")}
    x_default, y_default = defaults.get(case["profile"], ("1", "2"))
    return (
        f'<x-{name} {attr("x")} {attr("y")} :flag="{flag}" />',
        f"@props(['x' => {x_default}, 'y' => {y_default}, 'flag' => false])\n" + case["body"],
    )


def run(command, *, timeout=180):
    return subprocess.run(command, capture_output=True, timeout=timeout, check=False)


def successful(result):
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace"))
    return result.stdout


def migrate(binary, tree, config, output, report):
    successful(run([binary, "migrate", tree, "--config", config, "--out", output, "--report", report]))
    return {entry["file"]: entry
            for entry in json.loads(report.read_bytes())["files"]}


def php_shard(repo, php, source, indexes, label, deprecated=False):
    # Every snippet has its own included view and anonymous component scope.
    # Split an unsuccessful batch so no fixture is silently dropped.
    entry = source / f"shard-{label}.blade.php"
    entry.write_text("".join(
        f'<!--wp67:{i:04}-->@include(\'entries.p{i:04}\')' for i in indexes
    ))
    warnings = [str(len(indexes))] if deprecated else []
    result = run([php, repo / "conformance/php/render.php", "--corpus", source, entry, "", *warnings])
    if result.returncode:
        if len(indexes) == 1:
            return {indexes[0]: (None, result.stderr.decode(errors="replace"))}
        mid = len(indexes) // 2
        return (php_shard(repo, php, source, indexes[:mid], label + "a", deprecated)
                | php_shard(repo, php, source, indexes[mid:], label + "b", deprecated))
    prefix = b"OXBLADE CORPUS\n"
    if not result.stdout.startswith(prefix):
        raise RuntimeError("PHP oracle did not reach the end of the render")
    fields = re.split(rb"<!--wp67:(\d+)-->", result.stdout[len(prefix):])
    if fields[0] or [int(i) for i in fields[1::2]] != indexes:
        raise RuntimeError("PHP oracle returned invalid snippet boundaries")
    return {
        int(i): (None, "Laravel leaked an uncompiled raw PHP block")
        if b"@__raw_block_" in data else (data, "")
        for i, data in zip(fields[1::2], fields[2::2], strict=True)
    }


def verify(args, work):
    repo = Path(__file__).resolve().parents[1]
    suite = list(cases(args.seed, args.matrix_only))
    assert len(suite) == (len(MATRIX) if args.matrix_only else TOTAL)
    suite = suite[:args.limit]
    php = args.php
    version = successful(run([php, "-r", 'echo PHP_MAJOR_VERSION.".".PHP_MINOR_VERSION;']))
    if version != b"8.4":
        raise RuntimeError("the numeric oracle must use PHP 8.4")

    source = work / "php"
    by_profile = {name: [] for name in PROFILES}
    for i, case in enumerate(suite):
        name = f"p{i:04}"
        label, component_blade = component(name, case)
        case["id"] = name
        case["entry"] = label
        case["component"] = component_blade
        group = work / case["profile"] / "input"
        for folder, text in (("entries", label), ("components", component_blade)):
            shared = source / folder / f"{name}.blade.php"
            target = group / folder / f"{name}.blade.php"
            shared.parent.mkdir(parents=True, exist_ok=True)
            target.parent.mkdir(parents=True, exist_ok=True)
            shared.write_text(text)
            os.link(shared, target)
        by_profile[case["profile"]].append(i)

    changes = []
    regressions = []
    matrix_increases = []
    compatibility = set()
    object_views = 0
    byte_failures = []
    for profile, indexes in by_profile.items():
        group = work / profile
        config = group / "oxblade.toml"
        decl = f'x = "{profile}"\ny = "{profile}"\n' if profile != "untyped" else ""
        config.write_text('[types]\nflag = "bool"\n' + decl)
        after, baseline_main = [
            migrate(binary, group / "input", config, group / label, group / f"{label}.json")
            for binary, label in ((args.current, "current"), (args.main, "main"))
        ]
        before = (baseline_main if args.baseline == args.main else
                  migrate(args.baseline, group / "input", config, group / "baseline", group / "baseline.json"))
        for i in indexes:
            case = suite[i]
            name = case["id"]
            paths = [f"{folder}/{name}.blade.php" for folder in ("entries", "components")]
            case["baseline"] = [before[path]["pending"] for path in paths]
            case["pending"] = [after[path]["pending"] for path in paths]
            is_object_compare = case["family"].startswith("object-compare/")
            for path in paths:
                if after[path].get("object_fallback", False) and not is_object_compare:
                    object_views += 1
                    compatibility.add(i)
                    target = Path(path).with_suffix(".html")
                    if (group / "current" / target).read_bytes() != (group / "main" / target).read_bytes():
                        byte_failures.append((i, "object template differs from main", path))
                prior = baseline_main[path]["pending"]
                now = after[path]["pending"]
                if prior != now:
                    delta = (i, path, prior, now)
                    changes.append(delta)
                    if prior < now:
                        # The systematic matrix deliberately includes shapes
                        # the old migrator converted incorrectly. Raw marker
                        # counts are evidence, not an oracle for those rows.
                        (matrix_increases if case.get("matrix") else regressions).append(delta)
    rendered = [i for i, case in enumerate(suite)
                if i not in compatibility and not any(case["pending"])]
    # Generate a PHP reference for the fixed 300 cases, even if a case is pending today.
    fixed = set() if args.matrix_only else set(range(300))
    oracle_only = fixed | {i for i, case in enumerate(suite) if case.get("matrix")}
    references = sorted(set(rendered) | oracle_only)
    shards = []
    for deprecated in (False, True):
        indexes = [i for i in references if suite[i].get("deprecation", False) == deprecated]
        shards.extend((indexes[i:i+48], deprecated) for i in range(0, len(indexes), 48))
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(
            lambda entry: php_shard(repo, php, source, entry[1][0], str(entry[0]), entry[1][1]),
            enumerate(shards),
        ))
        expected = {i: value for shard in results for i, value in shard.items()}

        def render(i):
            case = suite[i]
            tree = work / case["profile"] / "current"
            expected_bytes, php_error = expected[i]
            if php_error:
                return i, "PHP oracle failed", php_error
            try:
                result = run([args.renderer, "render", tree / "entries" / f'{case["id"]}.blade.html',
                              tree, ""])
            except (subprocess.TimeoutExpired, OSError) as exc:
                return i, "Clean migration failed to render", str(exc)
            if result.returncode:
                error = result.stderr.decode(errors="replace")
                if case["family"].startswith("object-compare/"):
                    if not error.strip():
                        return i, "Object comparison failed without a diagnostic", f"exit status {result.returncode}"
                    return None
                return i, "Clean migration failed to render", error or f"exit status {result.returncode}"
            if expected_bytes != result.stdout:
                return i, f"expected {expected_bytes!r}", f"got {result.stdout!r}"
            return None

        def render_shard(tree, indexes):
            # Keep each view in its own scope. If a batch fails, bisect
            # until a standalone render supplies the actual diagnostic.
            if len(indexes) == 1:
                return [failure] if (failure := render(indexes[0])) is not None else []
            entry = tree / f"shard-{indexes[0]}-{len(indexes)}.blade.html"
            entry.write_text("".join(
                f"<!--wp67:{i:04}-->@includeIsolated('entries.p{i:04}')" for i in indexes
            ))
            try:
                result = run([args.renderer, "render", entry, tree, ""])
                if result.returncode == 0:
                    fields = re.split(rb"<!--wp67:(\d+)-->", result.stdout)
                    if not fields[0] and [int(i) for i in fields[1::2]] == indexes:
                        differences = (i for i, data in zip(indexes, fields[2::2], strict=True)
                                       if data != expected[i][0] or expected[i][1])
                        return [failure for i in differences if (failure := render(i)) is not None]
            except (subprocess.TimeoutExpired, OSError):
                pass
            finally:
                entry.unlink()
            mid = len(indexes) // 2
            return render_shard(tree, indexes[:mid]) + render_shard(tree, indexes[mid:])

        render_jobs = []
        object_compare_rendered = [
            i for i in rendered if suite[i]["family"].startswith("object-compare/")
        ]
        plain_rendered = [
            i for i in rendered if not suite[i]["family"].startswith("object-compare/")
        ]
        for profile in PROFILES:
            tree = work / profile / "current"
            indexes = [i for i in plain_rendered if suite[i]["profile"] == profile]
            render_jobs.extend((tree, indexes[i:i+48]) for i in range(0, len(indexes), 48))
        mismatches = [failure for shard in pool.map(lambda job: render_shard(*job), render_jobs)
                      for failure in shard]
        mismatches.extend(
            failure for failure in pool.map(render, object_compare_rendered) if failure is not None
        )
    mismatches.extend(byte_failures)
    for i, case in enumerate(suite):
        if case["family"].startswith("object-legacy/") and i not in compatibility:
            mismatches.append((i, "object-source probe did not take main's path", case["id"]))
    for i in sorted(oracle_only):
        if i not in rendered and expected[i][1]:
            mismatches.append((i, "PHP oracle failed for a required reference", expected[i][1]))
        elif i not in rendered and i not in compatibility and suite[i]["family"].startswith(("round5/", "round6/", "round7/")):
            mismatches.append((i, "expected a clean migration", str(suite[i]["pending"])))
    for i, path, old, new in changes:
        print(f"pending {path} {suite[i]['family']} {suite[i]['profile']}: {old} -> {new}")
    for i, problem, detail in mismatches:
        case = suite[i]
        print(f'{case["id"]} {case["family"]} {case["profile"]}'
              f' x={case["x"]!r} y={case["y"]!r} flag={case["flag"]}: {problem}: {detail.strip()}')
    before_total = sum(sum(case["baseline"]) for case in suite)
    after_total = sum(sum(case["pending"]) for case in suite)
    print(f"{len(suite)} snippets, {len(suite)*2} files, pending {before_total} -> {after_total}, "
          f"{len(changes)} file deltas, {len(regressions)} increases, "
          f"{len(rendered)} converted/rendered, {len(mismatches)} mismatches, "
          f"{len(matrix_increases)} diagnostic matrix increases, "
          f"{object_views} object-bearing files checked byte-for-byte against main "
          f"({len(compatibility)} snippets)")
    if regressions or mismatches:
        return 1
    if args.write_regression:
        fields = ("id", "profile", "family", "entry", "component", "baseline", "pending")
        cases_300 = [
            {**{field: suite[i][field] for field in fields}, "expected": expected[i][0].decode()}
            for i in range(300)
        ]
        lines = [json.dumps(case, ensure_ascii=False) for case in cases_300]
        args.write_regression.write_text(
            f'{{"seed": {args.seed}, "cases": [\n' + ",\n".join(lines) + '\n]}\n'
        )
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, help="Optional v0.3.3 binary for the frozen subset counters")
    parser.add_argument("--main", type=Path, required=True, help="Pinned origin/main migrator")
    parser.add_argument("--current", type=Path, required=True)
    parser.add_argument("--renderer", type=Path, required=True)
    parser.add_argument("--php", default=os.environ.get("PHP_BIN", "php8.4"))
    parser.add_argument("--work-dir", type=Path, required=True,
                        help="Directory for generated source, reports and oracle shards")
    parser.add_argument("--write-regression", type=Path)
    parser.add_argument("--seed", type=lambda value: int(value, 0), default=SEED)
    parser.add_argument("--matrix-only", action="store_true", help="Run only the systematic write matrix")
    parser.add_argument("--limit", type=int, default=TOTAL, help=f"Local smoke-run size (default: all {TOTAL})")
    args = parser.parse_args()
    if not 300 <= args.limit <= TOTAL:
        parser.error(f"--limit must be between 300 and {TOTAL}")
    if args.matrix_only and args.write_regression:
        parser.error("--matrix-only cannot replace the fixed numeric regression subset")
    args.work_dir.mkdir(parents=True, exist_ok=True)
    if args.baseline is None:
        args.baseline = args.main
    for name in ("baseline", "current", "main", "renderer"):
        setattr(args, name, getattr(args, name).resolve())
    with tempfile.TemporaryDirectory(dir=args.work_dir.resolve(), prefix="numeric-") as work:
        return verify(args, Path(work))


if __name__ == "__main__":
    raise SystemExit(main())
