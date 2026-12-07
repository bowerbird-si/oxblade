"""PHP-valid receiver × write × observer cases for the differential runner."""

from dataclasses import dataclass, replace
from itertools import product


@dataclass(frozen=True)
class Write:
    name: str
    code: str
    result: str
    touched: tuple[str, ...]


def block(code):
    return f"@php {code} @endphp\n"


def array_writes(path, first, fresh, next_index):
    for name, key in (("existing", first), ("sparse-int", "7"),
                      ("numeric-string", "'8'"), ("padded-numeric-string", "'09'"),
                      ("named", "'extra'")):
        target = f"{path}[{key}]"
        yield Write(f"index-{name}", f"{target} = 7;", path, (target,))
    yield Write("append", f"{path}[] = 7;", path, (f"{path}[{next_index}]",))
    for depth in (1, 2):
        target = f"{path}[{fresh}]" + "['child']" * depth
        yield Write(f"nested-{depth + 1}", f"{target} = 7;", path, (target,))
        yield Write(f"nested-append-{depth + 1}", f"{target}[] = 7;", path, (f"{target}[0]",))


def observations(write):
    v = write.result
    yield "json", f"@json({v})"
    yield "count", "{{ count(" + v + ") }}"
    yield "reverse", f"@json(array_reverse({v}))"
    yield "keys", f"@json(array_keys({v}))"
    yield "touched", "|".join("{{ " + item + " }}" for item in write.touched)
    yield "order", f"@foreach({v} as $key => $item)@json($key)=@json($item)|@endforeach"
    yield "strict-keys", (
        f"@foreach({v} as $key => $item)"
        "{{ $key === 7 ? 'I' : ($key === '09' ? 'P' : (is_string($key) ? 'S' : 'N')) }}"
        "@endforeach"
    )


def array_cases():
    # Keep a nested projection and a copied projection for both array shapes.
    # A missing leaf becomes an array on any of these writes.
    receivers = {
        "list": ("$a = [1,2];", "$a", "1", "6", 2),
        "map": ("$a = ['start'=>1];", "$a", "'start'", "'new'", 0),
        "sparse": ("$a = [0=>1,4=>2];", "$a", "4", "6", 5),
        "nested-list": ("$a = [[1,2]];", "$a[0]", "1", "6", 2),
        "nested-map": ("$a = ['box'=>['start'=>1]];", "$a['box']", "'start'", "'new'", 0),
        "copied-list": ("$a = [[1,2]]; $b = $a[0];", "$b", "1", "6", 2),
        "copied-map": ("$a = ['box'=>['start'=>1]]; $b = $a['box'];", "$b", "'start'", "'new'", 0),
        "root-null": ("$a = null;", "$a", "0", "6", 0),
        "nested-null": ("$a = [null];", "$a[0]", "0", "6", 0),
        # No caller supplies $a. Express the missing root as its PHP
        # default; unproven view inputs keep their old write semantics.
        "root-conditional-null": ("$a = $flag ? null : [];", "$a", "0", "6", 0),
        "nested-unset": ("$a = [];", "$a[0]", "0", "6", 0),
        "root-false": ("$a = false;", "$a", "0", "6", 0),
        "nested-false": ("$a = [false];", "$a[0]", "0", "6", 0),
    }
    for receiver, (setup, path, first, fresh, next_index) in receivers.items():
        for write in array_writes(path, first, fresh, next_index):
            for observer, observation in observations(write):
                yield (f"write/{receiver}/{write.name}/{observer}",
                       block(f"{setup} {write.code}") + observation,
                       "false" in receiver)
            if receiver.startswith("nested-"):
                copy = replace(write, result="$copy")
                for observer, observation in observations(copy):
                    if observer in ("strict-keys", "order", "json"):
                        yield (f"write/{receiver}/{write.name}/copied-{observer}",
                               block(f"{setup} {write.code} $copy = {path};") + observation,
                               "false" in receiver)


def string_cases():
    for receiver, setup, path in (
        ("ascii", "$a = 'ab';", "$a"),
        ("nested-ascii", "$a = ['ab'];", "$a[0]"),
        ("copied-ascii", "$a = ['ab']; $b = $a[0];", "$b"),
        ("multibyte", "$a = 'é';", "$a"),
        ("nested-multibyte", "$a = ['é'];", "$a[0]"),
        ("copied-multibyte", "$a = ['é']; $b = $a[0];", "$b"),
    ):
        for name, keys in (("existing", ("0",)), ("padding", ("3",)),
                           ("negative", ("-1",)), ("numeric-string", ("'01'",)),
                           ("replace-two-bytes", ("0", "1"))):
            write = " ".join(f"{path}[{key}] = '{byte}';" for key, byte in zip(keys, "xy"))
            # A single-byte update can leave invalid UTF-8. Base64 exposes
            # the bytes without depending on JSON or raw HTML handling.
            for observer, observation in (
                ("whole", "{{ base64_encode(" + path + ") }}"),
                ("touched", "|".join("{{ base64_encode(" + path + f"[{key}])" + " }}" for key in keys)),
            ):
                yield f"write/{receiver}/{name}/{observer}", block(f"{setup} {write}") + observation, False


def object_cases():
    for receiver, value in (("collection", "collect(['x'=>1])"),
                            ("array-object", "new \\ArrayObject(['x'=>1])")):
        for copy, write in (("nested", "$a[0]['x'] = 7;"),
                            ("copied", "$b = $a[0]; $b['x'] = 7;")):
            for observer, observation in (
                ("shared-handle", "{{ $handle['x'] }}:{{ $a[0]['x'] }}"),
                ("json", "@json($handle)@json($a)"),
            ):
                yield (f"write/{receiver}/{copy}/{observer}",
                       block(f"$handle = {value}; $a = [$handle]; {write}") + observation, False)


def destructure_cases():
    targets = {
        "fresh": ("", "[$a,$b] = [4,5];", ("$a", "$b")),
        "existing": ("$a = 1; $b = 2;", "[$a,$b] = [$b,$a];", ("$a", "$b")),
        "mixed": ("$a = 1;", "[$a,$b] = [4,5];", ("$a", "$b")),
        "nested": ("", "[[$a],$b] = [[7],5];", ("$a", "$b")),
        "keyed": ("", "['x'=>$a,'y'=>$b] = ['y'=>5,'x'=>4];", ("$a", "$b")),
    }
    for (name, (setup, write, bindings)), loop, reassign in product(
        targets.items(), ("outside", "php-loop", "blade-loop", "maybe-empty"), (False, True)
    ):
        after = "$a = 9;" if reassign else ""
        if loop == "outside":
            template = block(f"{setup} {write} {after}")
        elif loop == "blade-loop":
            template = block(setup) if setup else ""
            template += "@foreach([0,1] as $i)" + block(write) + "@endforeach\n"
            template += block(after) if after else ""
        else:
            values = "array_slice([0,1], 0, (int)$flag)" if loop == "maybe-empty" else "[0,1]"
            template = block(f"{setup} foreach ({values} as $i) {{ {write} }} {after}")
        observation = ":".join("{{ " + v + " ?? 'unset' }}" for v in bindings)
        family = f"destructure/{name}/{loop}/{'reassign' if reassign else 'value'}"
        if loop == "maybe-empty":
            yield family + "/empty", template + observation, False
        yield family, template + observation, False


def regressions():
    # The four v0.3.3 conversions checked directly against PHP by review.
    for family, code, observation in (
        ("reverse-index-one", "$a = [1,2]; $a[1] = 7;", "@json(array_reverse($a))"),
        ("nested-integer-write", "$a = [[0]]; $a[0][0] = 42;", "@json($a)"),
        ("nested-positional", "$a = 1; [[$a]] = [[7]];", "{{ $a }}"),
        ("mixed-positional", "$a = 1; [$a,$b] = [4,5];", "{{ $a }}:{{ $b }}"),
    ):
        yield f"round5/{family}", block(code) + observation, False


def handle_flows():
    setup = "$c = collect(['x'=>1]); "
    for helper, expression in (
        ("array-values", "array_values([$c])"),
        ("array-slice", "array_slice([$c], 0)"),
        ("array-merge", "array_merge([], [$c])"),
        ("collection-all", "collect([$c])->all()"),
        ("collection-to-array", "collect([$c])->toArray()"),
        ("array-map", "array_map(fn ($entry) => $entry, [$c])"),
    ):
        prefix = setup + f"$rows = {expression}; "
        for binding, mutation in (
            ("offset", "$rows[0]['x'] = 7;"),
            ("destructured", "[$item] = $rows; $item['x'] = 7;"),
            ("foreach", "foreach ($rows as $item) { $item['x'] = 7; }"),
        ):
            yield (f"handles/{helper}/{binding}", block(prefix + mutation) + "{{ $c['x'] }}", False)
    yield ("handles/foreach-pattern", block(setup + "$rows = [[$c]]; foreach ($rows as [$item]) { $item['x'] = 7; }")
           + "{{ $c['x'] }}", False)
    yield ("handles/destructured-nested", block(setup + "$rows = [[$c]]; [[$item]] = $rows; $item['x'] = 7;")
           + "{{ $c['x'] }}", False)
    for helper, expr in (("array-values", "array_values(['é'])"), ("array-slice", "array_slice(['é'], 0)")):
        yield (f"write/{helper}/multibyte", block(f"$a = {expr}; $a[0][0] = 'x'; $a[0][1] = 'y';")
               + "{{ base64_encode($a[0]) }}", False)


def computed_destructures():
    loop = "@foreach([0,1] as $i)"
    end = "@endforeach"
    pair = "{{ $a ?? '-' }}:{{ $b ?? '-' }}|"
    yield "round6/indexed-tuple", block("$rows = [[1,2], [3,4]];") + loop + block("[$a,$b] = $rows[$i];") + pair + end, False
    yield ("round6/collection-append-after-values", block(
        "$groups=collect(['a'=>1,'b'=>2]); $items=collect(['a','skip'])->filter(fn($item)=>$item!=='skip')->values()->all(); "
        "foreach($groups->keys() as $key){if(!in_array($key,$items,true)){$items[]=$key;}}") + "@json($items)", False)
    yield "round6/match-pair", loop + block("[$a,$b] = match($i) {0=>[1,2], default=>[3,4]};") + pair + end, False
    yield ("round6/match-triple", loop
           + block("[$a,$b,$c] = match($i) {0=>[1,2,'a'], default=>[3,4,'b']};")
           + "{{ $a }}:{{ $b }}:{{ $c }}|" + end, False)
    yield ("round6/method-fallback", block("$links=collect([['/docs','docs']]);")
           + loop + block("[$a,$b]=$links->get($i) ?? [null,null];") + pair + end, False)
    yield ("round6/offset-fallback", block("$badges=[[1,2]];")
           + loop + block("[$a,$b]=$badges[$i] ?? [3,4];") + pair + end, False)
    yield ("round6/loop-pair", block("$rhs=[1,2];") + "@foreach([0] as $i)"
           + block("[$a,$b]=$rhs;") + "{{ $a }}{{ $b }}" + end, False)
    yield ("round6/variable-keyed-nested", block("$rhs=['item'=>[[3=>4]]]; ['item'=>[$a]]=$rhs;")
           + "@foreach($a as $k => $v){{ $k === 3 ? 'Y' : 'N' }}:{{ $v }}@endforeach", False)
    yield ("round6/variable-reassign", block("$rhs=[4]; [$a]=$rhs; $a=7;") + "{{ $a }}", False)
    yield ("round6/variable-loop-escape", block("$rhs=[1,2];") + loop
           + block("[$a,$b]=$rhs; $a=7;") + end + "{{ $a }}:{{ $b }}", False)
    yield ("round6/indexed-scalar", block("$rows=[false,'a'];") + loop
           + block("[$a,$b]=$rows[$i];") + pair + end, False)


def approved_render_regressions():
    yield ("round7/foreach-reordered-keys",
           "@foreach([[1 => 2, 0 => 1]] as [$left, $right]){{ $left }}|{{ $right }}@endforeach", False)
    yield ("round7/foreach-nested-keyed",
           "@foreach([['row' => [1 => 2, 0 => 1]]] as ['row' => [$left, $right]])"
           "{{ $left }}|{{ $right }}@endforeach", False)
    yield ("round7-deep-bytes", block("$a = [[[[['é']]]]]; $a[0][0][0][0][0][0] = 'x'; "
           "$a[0][0][0][0][0][1] = 'y';") + "{{ $a[0][0][0][0][0] }}", False)
    yield ("round7/data-get-nested-write", block("$a = data_get(['v' => [['x' => 1]]], 'v'); "
           "$a[0]['x'] = 7;") + "{{ $a[0]['x'] }}", False)


def object_boundary_cases():
    # These are compatibility contracts, not PHP-parity waivers for ordinary
    # clean conversions. Their release output (or failure) is checked.
    cases = {
        "keyed-assignment": (block("$r = ['key' => $object]; ['key' => $v] = $r;"), "{{ $v ? 1 : 0 }}"),
        "keyed-foreach": ("@foreach([['key' => $object]] as ['key' => $v])", "{{ $v ? 1 : 0 }}@endforeach"),
        "positional-existing": (block("$v = 5; [$v] = [$object];"), "{{ $v ? 1 : 0 }}"),
        "variable-positional": (block("$r = [$object]; [$v] = $r;"), "{{ $v ? 1 : 0 }}"),
        "offset-positional": (block("$r = [[$object]]; [$v] = $r[0];"), "{{ $v ? 1 : 0 }}"),
        "match-positional": (block("[$v] = match ($flag) { true => [$object], default => [1] };"), "{{ $v ? 1 : 0 }}"),
        "coalesce-positional": (block("$r = [[$object]]; [$v] = $r[0] ?? [0];"), "{{ $v ? 1 : 0 }}"),
        "foreach-computed-pair": (block("$r = [[$object]];") + "@foreach($r as [$v])", "{{ $v ? 1 : 0 }}@endforeach"),
        "foreach-reused-value": (block("$v = 5;") + "@foreach([$object] as $v){{ $v ? 1 : 0 }}@endforeach", "{{ $v ? 1 : 0 }}"),
        "foreach-sparse-key": ("@foreach([3 => $object] as $k => $v)", "{{ $k === 3 ? 1 : 0 }}@endforeach"),
        "array-reverse": (block("$r = array_reverse([3 => $object]);"), "{{ $r[0] ? 1 : 0 }}"),
        "data-get-default": ("", "{{ data_get([], 'missing', $object) ? 1 : 0 }}"),
        "data-get-collection-default": ("", "{{ data_get([], 'missing', collect([$object])->keys()) }}"),
        "keyed-assignment-collection-derived": (
            block("$r = ['key' => collect([$object])->filter(fn ($v) => false)->keys()]; ['key' => $v] = $r;"),
            "{{ $v ? 1 : 0 }}"),

        "data-get-source": ("", "{{ data_get(['key' => $object], 'key') ? 1 : 0 }}"),
        "data-get-wildcard": (block("$r = data_get([['x' => $object]], ['*', null, '*']);"), "@json($r)"),
        "indexed-write": (block("$r = [0]; $r[0] = $object;"), "{{ $r[0] ? 1 : 0 }}"),
        "nested-write": (block("$r = [[0]]; $r[0][0] = $object;"), "{{ $r[0][0] ? 1 : 0 }}"),
        "nested-append": (block("$r = [[]]; $r[0][] = $object;"), "{{ $r[0][0] ? 1 : 0 }}"),
        "rewritten-for": (block("$i = 8;") + "@for($i = 0; $i < 1; $i++)" +
                          block("$i = $object;") + "@break @endfor", "{{ $i ? 1 : 0 }}"),
        "numbered-jump": (block("$v = 0; while (true) { foreach ([1] as $i) { $v = $object; break 2; } }"),
                           "{{ $v ? 1 : 0 }}"),
        "foreach-escape": ("@foreach([1] as $i)" + block("$v = $object;") + "@endforeach",
                           "{{ $v ? 1 : 0 }}"),
        "conditional-escape": ("@if($flag)" + block("$v = $object;") + "@endif",
                               "{{ $v ? 1 : 0 }}"),
        "php-conditional-escape": (block("if ($flag) { $v = $object; }"), "{{ $v ? 1 : 0 }}"),
    }
    for (receiver, expr), (name, (body, observation)) in product((
        ("empty-collection", "collect([])"),
        ("nonempty-collection", "collect(['x' => 1])"),
        ("model-like-object", "json_decode('{\"name\":\"model\"}')"),
    ), cases.items()):
        yield f"object-legacy/{name}/{receiver}", block(f"$object = {expr};") + body + observation, False


def object_comparison_cases():
    # Comparisons against possibly-object operands (#123): never silently
    # coerce Stringable, Collection or stdClass objects via php:: helpers.
    # Rendered and checked against PHP 8.4: every clean conversion must either
    # match PHP 8.4 bytes or fail visibly at runtime (never wrong output).
    receivers = (
        ("stringable-empty", "\\Illuminate\\Support\\Str::of('')"),
        ("stringable-zero", "\\Illuminate\\Support\\Str::of('0')"),
        ("empty-collection", "collect([])"),
        ("nonempty-collection", "collect(['x' => 1])"),
        ("model-like-object", "json_decode('{\"name\":\"model\"}')"),
    )
    for receiver, expr in receivers:
        yield (
            f"object-compare/spaceship-self/{receiver}",
            block(f"$object = {expr};") + "{{ $object <=> $object }}",
            False,
        )
        for op_name, op in (
            ("spaceship", "<=>"),
            ("lt", "<"),
            ("lte", "<="),
            ("gt", ">"),
            ("gte", ">="),
        ):
            for rhs_name, rhs in (("false", "false"), ("true", "true"), ("null", "null")):
                yield (
                    f"object-compare/{op_name}-{rhs_name}/{receiver}",
                    block(f"$object = {expr};") + f"{{{{ $object {op} {rhs} }}}}",
                    False,
                )
    for receiver, expr in (
        ("empty-collection", "collect([])"),
        ("nonempty-collection", "collect(['x' => 1])"),
    ):
        for op_name, op in (("eq", "=="), ("neq", "!=")):
            for rhs_name, rhs in (("false", "false"), ("true", "true"), ("empty-array", "[]")):
                yield (
                    f"object-compare/{op_name}-{rhs_name}/{receiver}",
                    block(f"$object = {expr};") + f"{{{{ $object {op} {rhs} }}}}",
                    False,
                )


def matrix():
    yield from array_cases()
    yield from string_cases()
    yield from object_cases()
    yield from destructure_cases()
    yield from regressions()
    yield from handle_flows()
    yield from computed_destructures()
    yield from approved_render_regressions()
    yield from object_boundary_cases()
    yield from object_comparison_cases()
