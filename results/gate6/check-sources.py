#!/usr/bin/env python3
"""Rule 1 check of the gate 6 integration section of docs/FINDINGS.md (F102): every number has a committed source.

Run from the repository root: `python3 -I results/gate6/check-sources.py`. Exit 0 when all hold:

1. Every path the section cites under `results/` (a glob too) matches a file that git tracks.
2. No file in `results/gate6/` is left out of git (the root `.gitignore` drops `*.log`: logs are kept as `.txt`).
3. Every number of the section of 10 or more is found in a tracked file of `results/gate6/`, in one of the crash
   results, in the folders of the parts (PARTS), or in the code named in CODE (a count, a byte count, a value in MB of 10^6 with its decimals), or is in
   DERIVED below with how it is made. The check is strong for the large numbers.

(The same check as `results/gate6-writer/check-sources.py`, for this section.)
"""
import fnmatch
import re
import subprocess
import sys
from pathlib import Path

FOLDER = "results/gate6"
MORE = ["results/stress-crash-g6int-disk.json", "results/stress-crash-g6int-os.json",
        "results/stress-crash-g6int-merged-disk.json", "results/stress-crash-g6int-merged-os.json"]
CODE = [
    "crates/core/tests/gate6_writer.rs",
    "crates/core/tests/gate6_alloc.rs",
    "crates/core/tests/gate6_load.rs",
    "crates/core/tests/gate6_scan.rs",
    "crates/core/tests/alloc_gate5.rs",
    "crates/core/tests/alloc_cols.rs",
    "crates/core/src/piece_memory.rs",
    "crates/core/src/plan/budget.rs",
    "crates/core/src/fast.rs",
    "crates/core/src/packed.rs",
    "crates/core/src/scan_stream.rs",
    "crates/core/src/store.rs",
]
# The sections of the parts (F101, F91) have their own folders: a number that this section cites from them.
PARTS = ["results/gate6-writer", "results/gate6-load"]
# Numbers made from others, with how; each is checked by hand, and must still be in the section.
DERIVED = {
    "81": "the planted bugs that were caught: 27 + 13 + 28 + 10 at once, and 3 after a test was added (planted-*.jsonl)",
    "96": "three quarters of W: 128 MiB x 3 / 4",
    "1600": "100 tenants x 16 MiB of packed cache (arithmetic, said so in the text)",
}


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def section():
    text = Path("docs/FINDINGS.md").read_text()
    m = re.search(r"^## F102\b.*?(?=^## |\Z)", text, re.S | re.M)
    if not m:
        sys.exit("no section F102 in docs/FINDINGS.md")
    return m.group(0)


def numbers_in(text):
    # Dates, versions, hashes and names with digits (F69, D347, j12, 0.27.0, schema 14) are not numbers of a result.
    text = re.sub(r"\d{4}-\d{2}-\d{2}", " ", text)
    text = re.sub(r"`[0-9a-f]{7,40}`", " ", text)
    text = re.sub(r"\b\d+\.\d+\.\d+\b", " ", text)
    text = re.sub(r"(?<=\d)_(?=\d{3})", "", text)  # 5_000_000 in code
    out = []
    for m in re.finditer(r"(?<![\w.,\-])(\d{1,3}(?:,\d{3})+|\d+)(\.\d+)?(?![\w])", text):
        whole = m.group(1).replace(",", "")
        out.append(whole + (m.group(2) or ""))
    return out


def main():
    s = section()
    tracked = set(git("ls-files", FOLDER, *MORE).split())
    bad = []

    cited = sorted(set(re.findall(r"results/(?:gate6/|stress-crash-g6int)[\w./*\-]+", s)))
    for c in cited:
        c = c.rstrip(".")
        if not any(t.startswith(c) if c.endswith("/") else fnmatch.fnmatch(t, c) for t in tracked):
            bad.append(f"cited and not committed: {c}")

    on_disk = {str(p) for p in Path(FOLDER).rglob("*") if p.is_file() and "__pycache__" not in p.parts}
    for p in sorted(on_disk - tracked):
        bad.append(f"in the folder and not committed: {p}")

    sources = [Path(t).read_text(errors="replace") for t in sorted(tracked) if Path(t).exists()]
    sources += [Path(t).read_text(errors="replace") for t in git("ls-files", *PARTS).split() if Path(t).exists()]
    sources += [Path(c).read_text() for c in CODE if Path(c).exists()]
    blob = "\n".join(sources)
    plain = set(numbers_in(blob))
    # A suite's counts are sums over its test binaries ("test result: ok. 29 passed; 0 failed; ...").
    for text in sources:
        for word in ("passed", "failed", "ignored"):
            plain.add(str(sum(int(x) for x in re.findall(rf"(\d+) {word}\b", text))))
    ints = sorted({int(n) for n in plain if "." not in n and len(n) >= 5})

    def as_mb(x, decimals):
        return any(f"{i / 1e6:.{decimals}f}" == x for i in ints)

    missing = []
    for n in sorted(set(numbers_in(s)), key=lambda v: float(v)):
        if float(n) < 10 or n in plain or n in DERIVED:
            continue
        if "." in n and as_mb(n, len(n.split(".")[1])):
            continue
        missing.append(n)
    for n in missing:
        bad.append(f"a number with no source: {n}")
    for n in DERIVED:
        if n not in numbers_in(s):
            bad.append(f"DERIVED has {n}, which the section no longer has")

    for b in bad:
        print(b)
    print(f"{len(cited)} cited paths, {len(tracked)} tracked files, {len(set(numbers_in(s)))} numbers; {len(bad)} problems")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
