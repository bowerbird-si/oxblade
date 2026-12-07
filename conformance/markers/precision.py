import json
import sys
from pathlib import Path
import subprocess

from generate import HERE

rows = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
compared = native_errors = 0
diffs = []
for i in range(0, len(rows), 256):
    batch = rows[i:i + 256]
    result = subprocess.run(
        ["php8.4", str(HERE / "trace.php"), "precision"],
        input="".join(json.dumps(row["php"]) + "\n" for row in batch),
        encoding="utf-8", capture_output=True, check=True,
    )
    for row, output in zip(batch, result.stdout.splitlines(), strict=True):
        difference = json.loads(output)
        if difference and "native_precompiler_error" in difference:
            native_errors += 1
            continue
        compared += 1
        if difference:
            diffs.append({"row": row["row"], **difference})
print(f"precompiled_source_compared={compared} differences={len(diffs)} native_precompiler_errors={native_errors}")
assert not diffs, diffs[:10]
