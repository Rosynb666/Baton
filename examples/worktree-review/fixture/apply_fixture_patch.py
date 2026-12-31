"""Apply the reproducible one-line change to the current worktree."""

from pathlib import Path


source = Path("shipping.py")
old_line = "return subtotal_cents > 5_000"
new_line = "return subtotal_cents >= 5_000"
code = source.read_text(encoding="utf-8")
if code.count(old_line) != 1:
    raise SystemExit("Expected the original shipping calculation exactly once.")
with source.open("w", encoding="utf-8", newline="\n") as handle:
    handle.write(code.replace(old_line, new_line, 1))
print(f"Changed shipping.py: {old_line} → {new_line}")
