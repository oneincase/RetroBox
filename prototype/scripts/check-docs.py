#!/usr/bin/env python3
"""Verify that relative Markdown links across repo documentation resolve to existing paths."""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
FENCE_RE = re.compile(r"```.*?```", re.DOTALL)
LINK_RE = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
SKIP_PREFIXES = ("http://", "https://", "mailto:", "file://", "#")


def check_file(path: Path) -> list[str]:
    text = path.read_text(encoding="utf-8")
    stripped = FENCE_RE.sub("", text)
    errors: list[str] = []
    for match in LINK_RE.finditer(stripped):
        raw_target = match.group(1).strip()
        if not raw_target or raw_target.startswith(SKIP_PREFIXES):
            continue
        target_path = raw_target.split("#", 1)[0].strip()
        if not target_path:
            continue
        resolved = (path.parent / target_path).resolve()
        if not resolved.exists():
            rel_src = path.relative_to(ROOT)
            errors.append(f"{rel_src}: broken link '{raw_target}' -> {resolved}")
    return errors


def main() -> int:
    md_files: list[Path] = []
    for candidate in [
        ROOT / "README.md",
        ROOT / "AGENTS.md",
        *sorted((ROOT / "docs").glob("*.md")),
        *sorted((ROOT / "prototype").glob("*.md")),
        *[
            p
            for p in sorted((ROOT / "platforms").rglob("*.md"))
            if "licenses" not in p.parts
        ],
    ]:
        if candidate.is_file():
            md_files.append(candidate)

    all_errors: list[str] = []
    for md in md_files:
        all_errors.extend(check_file(md))

    if all_errors:
        for err in all_errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print(f"Verified {len(md_files)} markdown files: 0 broken relative links.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
