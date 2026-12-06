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
        "root-unset": ("", "$a", "0", "6", 0),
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


def matrix():
    yield from array_cases()
    yield from string_cases()
    yield from object_cases()
    yield from destructure_cases()
    yield from regressions()
