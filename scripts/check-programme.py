"""Check the programme's inline Markdown file links and one brief per family."""

import re
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import unquote, urlsplit

FAMILIES = {f"F{i:02}" for i in range(15)}
ROW = re.compile(r"^\|\s*\[(F\d+)\b[^]]*\]\(([^)]+)\)")
LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")


def check(root):
    platform = root / "docs/platform"
    index = platform / "README.md"
    briefs = set((root / "docs/families").glob("*.md"))
    if not index.is_file():
        return ["Missing docs/platform/README.md"]

    errors = []
    seen = set()
    linked = set()
    for page in sorted(briefs | set(platform.glob("*.md"))):
        for number, line in enumerate(page.read_text(encoding="utf-8").splitlines(), 1):
            where = f"{page.relative_to(root)}:{number}"
            for target in LINK.findall(line):
                url = urlsplit(target)
                if url.scheme or url.netloc or not url.path:
                    continue
                path = (page.parent / unquote(url.path)).resolve()
                if not path.is_relative_to(root) or not path.exists():
                    errors.append(f"{where} broken local link {target}")

            row = ROW.match(line) if page == index else None
            if not row:
                continue
            family, target = row.groups()
            brief = (platform / target).resolve()
            if family in seen or family not in FAMILIES:
                errors.append(f"{where} duplicate or unknown family {family}")
            seen.add(family)
            if brief not in briefs or brief in linked:
                errors.append(f"{where} expected a unique family brief for {family}")
                continue
            linked.add(brief)
            if not brief.read_text(encoding="utf-8").startswith(f"# {family} "):
                errors.append(f"{where} {brief.name} heading must start with # {family} ")

    for family in sorted(FAMILIES - seen):
        errors.append(f"Missing catalogue row for {family}")
    for brief in sorted(briefs - linked):
        errors.append(f"Unlisted brief {brief.name}")
    return errors


def test_broken_fixture():
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        platform = root / "docs/platform"
        briefs = root / "docs/families"
        platform.mkdir(parents=True)
        briefs.mkdir()
        rows = []
        for family in sorted(FAMILIES):
            rows.append(f"| [{family} · Example](../families/{family}.md) |")
            (briefs / f"{family}.md").write_text(f"# {family} Example\n", encoding="utf-8")
        index = platform / "README.md"
        index.write_text("\n".join(rows), encoding="utf-8")
        if check(root):
            raise RuntimeError("Valid fixture rejected")
        index.write_text("\n".join(rows[1:] + [rows[1], "[Bad](missing.md)"]), encoding="utf-8")
        (briefs / "F02.md").write_text("# F03 Wrong heading\n", encoding="utf-8")
        errors = check(root)
        for expected in ("broken local link", "Missing catalogue row", "Unlisted brief",
                         "duplicate or unknown family", "heading must start"):
            if not any(expected in error for error in errors):
                raise RuntimeError(f"Fixture failed to detect {expected}")


if __name__ == "__main__":
    test_broken_fixture()
    problems = check(Path(__file__).resolve().parents[1])
    if problems:
        sys.exit("\n".join(problems))
    print(f"Programme file links and {len(FAMILIES)} family briefs verified")
