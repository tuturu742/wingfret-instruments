"""Check the programme's inline Markdown file links and one brief per family."""

import re
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import unquote, urlsplit

FAMILIES = {f"F{i:02}" for i in range(15)}
ROW = re.compile(r"^\|\s*\[(F\d+)\b[^]]*\]\(([^)]+)\)")
LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
CODE = re.compile(r"(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)")


def prose(page):
    fence = None
    for number, line in enumerate(page.read_text(encoding="utf-8").splitlines(), 1):
        marker = FENCE.match(line)
        if fence:
            if marker and marker[1].startswith(fence) and not line[marker.end():].strip():
                fence = None
        elif marker:
            fence = marker[1]
        else:
            yield number, CODE.sub("", line)


def local_path(page, target):
    # A title may follow a bare destination or one enclosed in angle brackets.
    target = target.strip()
    if not target:
        return None
    if target.startswith("<"):
        destination = target[1:].partition(">")[0]
    else:
        destination = target.split(maxsplit=1)[0]
    url = urlsplit(destination)
    if url.scheme or url.netloc or not url.path:
        return None
    return (page.parent / unquote(url.path)).resolve()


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
        for number, line in prose(page):
            where = f"{page.relative_to(root)}:{number}"
            for target in LINK.findall(line):
                path = local_path(page, target)
                if path is None:
                    continue
                if not path.is_relative_to(root) or not path.exists():
                    errors.append(f"{where} broken local link {target}")

            row = ROW.match(line) if page == index else None
            if not row:
                continue
            family, target = row.groups()
            brief = local_path(index, target)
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
            rows.append(f"| [{family} · Example](../families/{family}.md#scope) |")
            (briefs / f"{family}.md").write_text(f"# {family} Example\n", encoding="utf-8")
        index = platform / "README.md"
        examples = [
            '[Title](README.md "Programme") and `[Example](missing.md)`',
            "```md", "[Example](missing.md)", "```",
            "~~~", rows[0], "~~~",
        ]

        def verify(lines, *expected):
            index.write_text("\n".join(lines), encoding="utf-8")
            errors = check(root)
            if not expected and errors:
                raise RuntimeError(f"Valid fixture rejected {errors}")
            for message in expected:
                if not any(message in error for error in errors):
                    raise RuntimeError(f"Fixture failed to detect {message}")

        verify(rows + examples)
        verify(rows + ['`example` [Bad](missing.md "Title")'], "broken local link")
        verify(rows[1:], "Missing catalogue row", "Unlisted brief")
        verify(rows + [rows[0]], "duplicate or unknown family")
        (briefs / "F02.md").write_text("# F03 Wrong heading\n", encoding="utf-8")
        verify(rows, "heading must start")


if __name__ == "__main__":
    test_broken_fixture()
    problems = check(Path(__file__).resolve().parents[1])
    if problems:
        sys.exit("\n".join(problems))
    print(f"Programme file links and {len(FAMILIES)} family briefs verified")
