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
if seed in {"names", "arguments", "argument-sites", "overlaps", "protected-arguments", "comment-in-token"}:
    # Save native rewrite positions for the independent Rust matcher test.
    path = OUT / f"trace-{seed}-{count}-sites.jsonl"
    with path.open("w") as sites:
        subprocess.run(
            ["php8.4", str(HERE / "trace.php"), "names"],
            input="".join(json.dumps(php) + "\n" for _, _, php in rows),
            stdout=sites, check=True, encoding="utf-8",
        )
    if seed == "comment-in-token":
        # In this portable family Rust and PHP use identical precompiler
        # input, even where an opaque PHP block is authored as @code.
        native_sites = path.read_text().splitlines()
        with path.open("w") as sites:
            for (_, rust, _), line in zip(rows, native_sites, strict=True):
                prepared, edits = json.loads(line)
                print(json.dumps([prepared, edits, "<main>" + rust + "</main>"]), file=sites)
    print(f"seed={seed} native_positions={count}")
    if seed == "argument-sites":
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
