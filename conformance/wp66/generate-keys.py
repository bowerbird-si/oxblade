"""Generate executable PHP and Rust pairs for native smart-key comparison."""
import argparse
import json
import random

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("seed", type=int)
parser.add_argument("rows", type=int)
parser.add_argument("--quoted", action="store_true", help="generate overlapping and quoted spellings")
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



def quoted_row(index):
    label = f"{rng.choice(('prior', 'é', 'a&b'))}-{index}"
    nested = "wire:key='inner'"
    double = f'wire:key="{label}"'
    single = f"wire:key='{label}'"
    body = rng.choice((
        f' {double} data-wire:key=" {nested} " @probe',
        f" {double} data-wire:key=' {double} ' @probe",
        f'data-wire:key=" {nested} " @probe {nested} @probe',
        f' {nested} @probe data-wire:key=" {nested} " @probe',
        f' title=" {double} " @probe title=" {single} " @probe',
        f' {single} @probe y{single} @probe',
        f' {double} @probe \x0b{single} @probe',
        f' wire:key=" {nested} " @probe',
        f" {double} @probe wire:key=' {double} ' @probe",
        f" wire:key=' {double} ' @probe {double} @probe",
        f" {double} @probe wire:key=' {double} ' @probe {double} @probe",
    ))
    rust = php = f"<main>{body}</main>"
    if index % 2:
        rust = f"<main>@foreach(i in [1,2]) {body} @endforeach|@probe</main>"
        php = f"<main>@foreach([1,2] as $i) {body} @endforeach|@probe</main>"
    return {"id": index, "family": "quoted", "rust": rust, "php": php}


for index in range(args.rows):
    print(json.dumps((quoted_row if args.quoted else row)(index), ensure_ascii=False))
