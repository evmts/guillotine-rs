"""Compare the reviewed inventory to all Rust sources, including vendored code."""
from pathlib import Path
import hashlib
import re
import sys

root = Path(__file__).resolve().parents[1]
marker = "<!-- reviewed inventory -->"
pattern = re.compile(r'\bunsafe\b|\bDrop\s+for|\*(?:mut|const)\b|&raw|extern "C"|\b(?:from_raw\w*|into_raw\w*|as_(?:mut_)?ptr|cast|copy_nonoverlapping)\b')
rows = []
for path in sorted(root.rglob("*.rs")):
    rel = path.relative_to(root)
    if rel.parts[0] in {"target", ".jj", ".git", ".zig-cache"}:
        continue
    lines = path.read_text().splitlines()
    sites = [str(i) for i, line in enumerate(lines, 1) if pattern.search(line.split("//")[0])]
    # Pin even safe files: a new boundary cannot hide behind a spelling or macro change.
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    rows.append(f"- `{rel}` · {', '.join(sites) or 'no sites'} · `{digest}`")
inventory = "\n".join(rows) + "\n"
if sys.argv[1:] == ["--candidate"]:
    print(inventory, end="")
elif (root / "MEMORY.md").read_text().partition(marker + "\n")[2] != inventory:
    raise SystemExit("Rust audit drift: review changed contracts and compare --candidate")
else:
    print(f"{len(rows)} Rust files pinned, zero drift")
