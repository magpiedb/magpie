#!/usr/bin/env python3
"""Rule 1 check of the gate 6 writer section of docs/FINDINGS.md (F-g6-writer): every number has a committed source.

Run from the repository root: `python3 results/gate6-writer/check-sources.py`. Exit 0 when all hold:

1. Every path the section cites under `results/gate6-writer/` (a glob too) matches a file that git tracks.
2. No file in `results/gate6-writer/` is left out of git (the root `.gitignore` drops `*.log`: the first logs of this
   section were cited and never committed, the review of 2026-12-05).
3. Every number of the section is found in a tracked file of `results/gate6-writer/` or in the code of the tests and
   of the budget (a count, a byte count, a value in MB of 10^6 with its decimals), or is in
   `DERIVED` below with how it is made. A small number (under 10) is matched as any number; the check is strong for
   the large ones.
"""
import fnmatch
import re
import subprocess
import sys
from pathlib import Path

FOLDER = "results/gate6-writer"
CODE = [
    "crates/core/tests/gate6_writer.rs",
    "crates/core/tests/gate6_alloc.rs",
    "crates/core/tests/gate6_support/mod.rs",
    "crates/core/src/piece_memory.rs",
    "crates/core/src/plan/budget.rs",
    "crates/core/src/store.rs",
]
# Numbers made from others, with how; each is checked by hand, and must still be in the section.
DERIVED = {
    "139": "the writer thread at its most minus W's high water, one text: 163.9 - 24.7 MB (writer-new-code.txt)",
    "0.51": "process peak small on / off: 277,920,739 / 542.2 MB (real/small-on.json, real/small-off.json)",
    "0.57": "phys_footprint small on / off: 355,549,976 / 622.1 MB (real/small-*.json)",
    "0.94": "process peak real-lmcache on / off: 291.9 / 312.2 MB (real/real-lmcache-*.json)",
    "0.88": "phys_footprint real-lmcache on / off: 447.3 / 506.8 MB (real/real-lmcache-*.json)",
    "799": "the stores of run 1: 639 places once, and 160 of them (i % 4 == 0) from there on (writer-run1-full-sweep.txt; the code at 2fd538e)",
    "49152": "48 KiB, the word cache of the tiny W (gate6_writer.rs: `48 << 10`)",
    "22.0": "printed as `22 MB` by the F69 runs (review-fix-f69-*.txt); and 299.9 - 277.9 MB, the process of the real small load after and before the merge (real/small-on-review-fix.json, real/small-on.json)",
    "43": "the lines `a number with no source` in review-fix-check-sources-first.txt",
    "96": "three quarters of W: 3/4 x 128 MiB",
}
# Wrong numbers of the first text of the section, quoted where the section says they were withdrawn.
WITHDRAWN = {
    "2600": "run 1's stores: the log says 639 places (799 stores)",
    "49148": "the tiny W's words high water of an unkept run at 7aead2c",
    "180672": "the tiny W's evicted tables of the same unkept run",
}


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def section():
    text = Path("docs/FINDINGS.md").read_text()
    m = re.search(r"^## F-g6-writer\b.*?(?=^## |\Z)", text, re.S | re.M)
    if not m:
        sys.exit("no section F-g6-writer in docs/FINDINGS.md")
    return m.group(0)


def numbers_in(text):
    # Dates, versions, hashes and names with digits (F69, D-g6w-1, g14b, 3.6, schema 14) are not numbers of a result.
    text = re.sub(r"\d{4}-\d{2}-\d{2}", " ", text)
    text = re.sub(r"`[0-9a-f]{7,40}`", " ", text)
    text = re.sub(r"(?<=\d)_(?=\d{3})", "", text)  # 5_000_000 in code
    out = []
    for m in re.finditer(r"(?<![\w.,\-])(\d{1,3}(?:,\d{3})+|\d+)(\.\d+)?(?![\w])", text):
        whole = m.group(1).replace(",", "")
        out.append(whole + (m.group(2) or ""))
    return out


def main():
    s = section()
    tracked = set(git("ls-files", FOLDER).split())
    bad = []

    cited = sorted(set(re.findall(r"results/gate6-writer/[\w./*\-]+", s)))
    for c in cited:
        c = c.rstrip(".")
        if not any(t.startswith(c) if c.endswith("/") else fnmatch.fnmatch(t, c) for t in tracked):
            bad.append(f"cited and not committed: {c}")

    on_disk = {str(p) for p in Path(FOLDER).rglob("*") if p.is_file() and "__pycache__" not in p.parts}
    for p in sorted(on_disk - tracked):
        bad.append(f"in the folder and not committed: {p}")

    sources = [Path(t).read_text(errors="replace") for t in sorted(tracked) if Path(t).exists()]
    sources += [Path(c).read_text() for c in CODE if Path(c).exists()]
    blob = "\n".join(sources)
    plain = set(numbers_in(blob))
    # A suite's counts are sums over its test binaries ("test result: ok. 29 passed; 0 failed; ...").
    for text in sources:
        for word in ("passed", "failed", "ignored", "skipped"):
            plain.add(str(sum(int(x) for x in re.findall(rf"(\d+) {word}\b", text))))
    ints = sorted({int(n) for n in plain if "." not in n and len(n) >= 5})

    def as_mb(x, decimals):
        return any(f"{i / 1e6:.{decimals}f}" == x for i in ints)

    missing = []
    for n in sorted(set(numbers_in(s)), key=lambda v: float(v)):
        if float(n) < 10 or n in plain or n in DERIVED or n in WITHDRAWN:
            continue
        if "." in n and as_mb(n, len(n.split(".")[1])):
            continue
        missing.append(n)
    for n in missing:
        bad.append(f"a number with no source: {n}")
    for n in [*DERIVED, *WITHDRAWN]:
        if n not in numbers_in(s):
            bad.append(f"DERIVED has {n}, which the section no longer has")

    for b in bad:
        print(b)
    print(f"{len(cited)} cited paths, {len(tracked)} tracked files, {len(set(numbers_in(s)))} numbers; {len(bad)} problems")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
