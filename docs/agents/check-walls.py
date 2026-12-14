#!/usr/bin/env python3
"""No walls of text on a page that a user reads (Anurag, 2026-12-14; the rule: AGENTS.md, "Write for a reader").

  python3 docs/agents/check-walls.py               the check (CI runs it): exit 1 and one line for each long block
  python3 docs/agents/check-walls.py --self-test   proves that it finds a wall

A block is one paragraph, one list item or one table cell. Code is not counted, nor is the address of a link.
OLD holds pages from before the rule, with their number of long blocks. A number only goes down, never up.
"""
import re, subprocess, sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
BLOCK = 60      # words of one block
PAGE = 500      # words of a package page, code included (the middle of 17 database packages on npm: 656)
PACKAGE_PAGES = ["README.md", "bindings/node/README.md", "bindings/python/README.md", "crates/core/README.md",
                 "crates/tantivy/README.md", "crates/server/README.md",
                 "integrations/grafana-datasource/README.md"]
# The texts that an editor shows while a user writes code. They ship in the packages.
EDITOR_TEXTS = ["bindings/node/index.d.ts", "bindings/python/python/magpiedb/__init__.pyi",
                "bindings/python/python/magpiedb/_types.py"]
# Not for users: the log of the measurements, plans, design notes, files for agents, raw results.
INTERNAL = re.compile(r"(.*/)?(AGENTS|CLAUDE)\.md$|docs/(?!guide/|README)|(results|testdata|bench|stress|web|\.github)/"
                      r"|crates/[a-z0-9-]+/docs/|crates/tantivy/(?!README)|bindings/mastra/|docs-site/STYLE\.md$")
OLD = {}


def blocks(text):
    """(line, text) of every paragraph, list item and table cell."""
    blank = lambda m: "\n" * m[0].count("\n")
    text = re.sub(r"\A---\n.*?\n---\n", blank, text, flags=re.S)
    text = re.sub(r"(?ms)^([ \t]*)```.*?^[ \t]*```[ \t]*$", blank, text)
    text = re.sub(r"\]\([^)\s]*\)", "]", text)
    text = re.sub(r"</?[A-Z]\w*[^<>]*>", lambda m: " " + blank(m), text)  # a component of the docs site is no prose
    start, part = 0, []
    for n, line in enumerate(text.split("\n") + [""], 1):
        row = re.match(r"\s*\|", line)
        if part and (not line.strip() or row or re.match(r"\s*([-*+]\s|\d+\.\s|#|<(?!https?:))", line)):
            yield start, " ".join(part)
            part = []
        if row:
            yield from ((n, cell) for cell in re.split(r"(?<!\\)\|", line.strip().strip("|")))
        elif line.strip() and not line.lstrip().startswith("#"):
            start = start if part else n
            part.append(line.strip() if part else re.sub(r"^\s*([-*+]|\d+\.)\s+", "", line).strip())


def comments(code):
    """The same lines, but only the text of the comments: /** */, a Python docstring, #:."""
    out, at = "", 0
    for m in re.finditer(r'/\*\*(.*?)\*/|"""(.*?)"""|((?:^[ \t]*#:[^\n]*(?:\n|\Z))+)|\'\'\'(.*?)\'\'\'', code, flags=re.S | re.M):
        text = re.sub(r"(?m)^[ \t]*(\*(?!\*)|#:)[ \t]?", "", m[1] or m[2] or m[3] or m[4] or "")
        out += "\n" * code.count("\n", at, m.start()) + text
        at = m.end()
    return out


def walls(text):
    return [(n, len(b.split()), b) for n, b in blocks(text) if len(b.split()) > BLOCK]


def self_test():
    wall, ok = "word " * (BLOCK + 1), "word " * BLOCK
    for name, text, want in [("paragraph", wall, 1), ("list item", "- a\n- " + wall, 1), ("table cell", f"| a | {wall} |", 1),
                             ("two lines", "word " * 40 + "\n" + "word " * 40, 1),
                             ("a line that starts with an address", "word " * 40 + "\n<https://a.b> " + "word " * 40, 1), ("short", ok, 0), ("code", f"```\n{wall}\n```", 0),
                             ("component", f"<Note title='a b'>\n{ok}\n</Note>", 0), ("wall in a component", f"<Note>\n{wall}\n</Note>", 1),
                             ("two items", f"- {ok}\n- {ok}", 0), ("two paragraphs", f"{ok}\n\n{ok}", 0)]:
        assert len(walls(text)) == want, name
    for name, code in [("JSDoc", f"a: 1\n  /**\n   * {wall}\n   */\nb: 2"), ("docstring", f'def f():\n\n    """{wall}"""'),
                       ("#:", f"a = 1\nb = 2\n    #: {ok}\n    #: word\n")]:
        assert [n for n, *_ in walls(comments(code))] == [3], name
    assert len(walls(comments(f"def f():\n    \'\'\'{wall}\'\'\'"))) == 1, "a docstring in single quotes"
    assert len(walls(comments(f"#: {wall}"))) == 1, "a comment on the last line"
    assert not walls(comments(f"a = 'x'\nb = {wall}\nc = 'y'")), "a string is no docstring"
    assert not walls(comments(f"/** {ok}\n *\n * {ok} */\n{wall}")), "two paragraphs of a comment, and code"
    assert not walls(comments(f"#: {ok}\na = {wall}\n#: {ok}\n")), "code between two comments"
    print("check-walls: self-test passed")


def main():
    files = subprocess.check_output(["git", "ls-files", "-co", "--exclude-standard", "*.md", "*.mdx"], cwd=REPO, text=True).split("\n")
    files = [f for f in files if f and not INTERNAL.match(f) and (REPO / f).is_file()] + EDITOR_TEXTS
    bad = 0
    for f in files:
        text = (REPO / f).read_text()
        found = walls(comments(text) if f in EDITOR_TEXTS else text)
        if len(found) != OLD.get(f, 0):
            bad += 1
            if len(found) < OLD.get(f, 0):
                print(f"{f}: {len(found)} long blocks now: write {len(found)} in OLD of check-walls.py (0: take the line out)")
            else:
                print(f"{f}: {len(found)} blocks over {BLOCK} words, allowed: {OLD.get(f, 0)}")
                for n, words, b in found:
                    print(f"  line {n}: {words} words: {b[:70]}")
        if f in PACKAGE_PAGES and f not in OLD and len(text.split()) > PAGE:
            bad += 1
            print(f"{f}: {len(text.split())} words, a package page has at most {PAGE}: move the rest to the docs site")
    for f in OLD.keys() - set(files):
        bad += 1
        print(f"{f}: in OLD, but not a page: take the line out")
    if bad:
        sys.exit(f"check-walls: {bad} pages to fix. Split the block, make a list or a table, or link to a page with the details.")
    print(f"check-walls: {len(files)} pages, no new wall of text ({sum(OLD.values())} old ones in {len(OLD)} pages)")


self_test() if "--self-test" in sys.argv else main()
