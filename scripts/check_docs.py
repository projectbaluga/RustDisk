#!/usr/bin/env python3
"""Check relative Markdown links using only the Python standard library."""
from __future__ import annotations

import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
LINK_RE = re.compile(r"!?(?:\[[^\]]*\])\(([^)]+)\)")


def check_markdown(path: Path) -> list[str]:
    errors: list[str] = []
    text = path.read_text(encoding="utf-8")

    for match in LINK_RE.finditer(text):
        target = match.group(1).strip()
        if target.startswith("<") and ">" in target:
            target = target[1 : target.index(">")]
        else:
            target = target.split(maxsplit=1)[0] if target else ""

        if not target or target.startswith("#"):
            continue

        parsed = urlsplit(target)
        if parsed.scheme or parsed.netloc or not parsed.path:
            continue

        candidate = (path.parent / unquote(parsed.path)).resolve()
        try:
            candidate.relative_to(ROOT)
        except ValueError:
            errors.append(f"{path.relative_to(ROOT)}: link escapes repository: {target}")
            continue

        if not candidate.exists():
            errors.append(f"{path.relative_to(ROOT)}: missing target: {target}")

    return errors


def main() -> int:
    markdown = sorted(ROOT.rglob("*.md"))
    errors = [error for path in markdown for error in check_markdown(path)]
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Checked relative Markdown links in {len(markdown)} files: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
