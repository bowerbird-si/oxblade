"""Generate executable PHP and Rust pairs for native smart-key comparison."""
import argparse
import json
import random

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("seed", type=int)
parser.add_argument("rows", type=int)
args = parser.parse_args()
rng = random.Random(args.seed)


def row(index):
    label = f"{rng.choice(('a&b', 'é', '漢', 'x-y', 'a>b', 'a<b'))}-{index}"
    key = rng.choice((
        f'wire:key="{label}"',
        f"""wire:key='{label}'""",
        f"wire:key={label}",
        'wire:{{--gone--}}' + f'key="{label}"',
        f'wire:key="{label} {{{{ 2 }}}}\n"',
        f'wire:key="{label} @verbatim{{{{ foo }}}}@endverbatim"',
        f'wire:key="{label} {{{{ \'a&b\' }}}}"',
        f'wire:key="{label} a\\\\b"',
        f'wire:key="{label} @{{{{ foo }}}}"',
    ))
    body = rng.choice((
        f'<i {key}>@probe</i>',
        f'<script> {key} @probe </script>',
        f'<p {key} {key}>@probe</p>',
        f'{key}| {key} @probe',
        f'<b title=">"> {key} @probe </b>',
    ))
    n = rng.randrange(3)
    family, rust, php = rng.choice((
        ("plain", body, body),
        ("foreach", f"@foreach(n in {list(range(n))}) {body} @endforeach",
         f"@foreach({list(range(n))} as $n) {body} @endforeach"),
        ("forelse", f"@forelse(n in {list(range(n))}) {body} @empty @probe @endforelse",
         f"@forelse({list(range(n))} as $n) {body} @empty @probe @endforelse"),
        ("while", f"@while(true) {body} @break @endwhile",
         f"@while(true) {body} @break @endwhile"),
        ("for", f"@for(n in {list(range(n))}) {body} @endfor",
         f"@for($n = 0; $n < {n}; $n++) {body} @endfor"),
    ))
    return {"id": index, "family": family, "rust": f"<main>{rust}|@probe</main>",
            "php": f"<main>{php}|@probe</main>"}


for index in range(args.rows):
    print(json.dumps(row(index), ensure_ascii=False))
