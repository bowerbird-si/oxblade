"""Measure the generalized source-level exclusion rate with the native lexer."""
from collections import Counter
import json
import random
import subprocess
import sys
from generate import HERE, OUT, rows_for

seed = sys.argv[1]
OUT.mkdir(parents=True, exist_ok=True)
rows = rows_for(seed, int(sys.argv[2]) if len(sys.argv) > 2 else 0)
count = len(rows)
# Record the exact PHP source and bytes at the native hook on every row,
# including invalid views and rows whose precompiler later rejects a regex.
path = OUT / f"trace-{seed}-{count}-sites.jsonl"
with path.open("w") as sites:
    # Selected portable pairs differ only inside an opaque block. Assert
    # their Rust precompiler input against the same captured bytes too.
    paired = seed in {"comment-in-token", "protected-arguments"}
    subprocess.run(
        ["php8.4", str(HERE / "trace.php"), "sites"],
        input="".join(json.dumps({
            "authored": "<main>" + php + "</main>",
            **({"input_deviation": family} if family == "php-halt-compiler-inline-html" else {}),
            **({"rust_equivalent": "<main>" + rust + "</main>"} if paired and rust != php else {}),
        }) + "\n" for family, rust, php in rows),
        stdout=sites, check=True, encoding="utf-8",
    )
print(f"seed={seed} native_positions={count}")
if seed in {"argument-sites", "protected-in-token-sites", "component-tag-sites"}:
    sys.exit(0)

trace = subprocess.run(
    ["php8.4", str(HERE / "trace.php")],
    input="".join(json.dumps(php) + "\n" for _, _, php in rows),
    capture_output=True, check=True, encoding="utf-8",
)
results = trace.stdout.splitlines()
assert len(results) == count, (len(results), count, trace.stderr)
families = Counter()
excluded = []
native_errors = []
for i, ((family, rust, php), result) in enumerate(zip(rows, results, strict=True)):
    sequence = json.loads(result)
    if isinstance(sequence, dict) and "native_precompiler_error" in sequence:
        native_errors.append(dict(row=i, family=family, rust=rust, php=php, **sequence))
        continue
    if isinstance(sequence, dict):
        raise RuntimeError(f"unclassified row {i}: {sequence}")
    if sequence is not None:
        families[family] += 1
        excluded.append(dict(row=i, family=family, rust=rust, php=php,
                             before=sequence[0], after=sequence[1]))
rate = len(excluded) / count
print(f"seed={seed} generated={count} excluded={len(excluded)} rate={rate:.4%} eligible={count-len(excluded)-len(native_errors)} native_precompiler_errors={len(native_errors)}")
print("exclusions by family:", dict(families))
rng = random.Random(int(seed) if seed.isdigit() else seed)
sample = []
for family in sorted(families):
    pool = [row for row in excluded if row["family"] == family]
    sample.extend(rng.sample(pool, min(5, len(pool))))
if len(sample) < 20:
    picked = {row["row"] for row in sample}
    sample.extend(rng.sample([row for row in excluded if row["row"] not in picked],
                             min(20-len(sample), len(excluded)-len(sample))))
(OUT / f"trace-{seed}-{count}-sample.json").write_text(json.dumps(sample, indent=2) + "\n")
with (OUT / f"trace-{seed}-{count}-exclusions.jsonl").open("w") as out:
    for row in excluded:
        out.write(json.dumps(row) + "\n")
with (OUT / f"trace-{seed}-{count}-native-errors.jsonl").open("w") as out:
    for row in native_errors:
        out.write(json.dumps(row) + "\n")
generated = Counter(family for family, _, _ in rows)
for family in sorted(generated):
    print(f"{family}	{generated[family]}	{families[family]}	{families[family]/generated[family]:.4%}")
