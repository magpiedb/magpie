#!/usr/bin/env python3
"""Disk step I, part 1 (the id map). Plants one bug at a time in the two source files, runs the tests, puts the
file back. A bug is one or more edits: each replaces `code` with `planted` in `file` (`code` must be in the file
exactly once: a bug that changes nothing is an error of this script, not a pass). The unchanged code must pass
first, and again at the end.

Usage: plant.py <checkout> <out.jsonl>     (ONLY=3,5 for some of the bugs)

Run it in a scratch checkout of its own, and as ONE heavy job:
    ~/magpie-work-notes/slot.sh nice -n 15 env CARGO_BUILD_JOBS=4 SDKROOT=... python3 results/disk-i/plant.py <checkout> <out.jsonl>
Nothing else may build in the checkout while it runs."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ)
env.setdefault("SDKROOT", "/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.setdefault("CARGO_BUILD_JOBS", "4")
RUNS = [
    ("format", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "idmap", "--", "--test-threads=2"]),
    ("stores", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "idmap_stores", "--", "--test-threads=2"]),
    ("memory", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "idmap_memory", "--", "--test-threads=2"]),
]
FAST = ["format", "stores"]  # every bug; `memory` only for a bug of the budget (it sorts 24 M pairs)
F, B = "crates/core/src/idmap_format.rs", "crates/core/src/idmap_build.rs"

BUGS = [
    # --- the four of the brief --------------------------------------------------------------------------------
    ("an off-by-one in the permutation: the reader takes the document of the ordinal before", FAST, [(F,
        "            let doc = self.f.a.packed(self.src, ord, self.f.d.doc_width)?;",
        "            let doc = self.f.a.packed(self.src, ord.saturating_sub(1), self.f.d.doc_width)?;")]),
    ("an off-by-one in the permutation: the width of a document is that of max_doc, not of max_doc - 1 (reader and builder agree, the file is not the format)", FAST, [(F,
        "        bits(u64::from(max_doc - 1))\n",
        "        bits(u64::from(max_doc))\n")]),
    ("a list cut short: the cursor stops one document before the end of a list of two or more", FAST, [(F,
        "        if self.given >= self.count {\n            return Ok(None);\n        }\n        if self.given >= self.first + self.len {",
        "        if self.given >= self.count || (self.count > 1 && self.given + 1 >= self.count) {\n            return Ok(None);\n        }\n        if self.given >= self.first + self.len {")]),
    ("a list cut short: the builder loses the last pair of each buffer that goes to a scratch file (the file is whole and one document short)", FAST, [(B,
        "        for pair in &self.buf {\n",
        "        for pair in &self.buf[..self.buf.len() - 1] {\n")]),
    ("a deleted document not filtered: the cursor of alive documents gives every document", FAST, [(F,
        "            if (self.alive)(doc) {\n                return Ok(Some(doc));",
        "            if true {\n                return Ok(Some(doc));")]),
    ("a deleted document not filtered: only the seek of the cursor of alive documents", FAST, [(F,
        "            Some(doc) if (self.alive)(doc) => Ok(Some(doc)),",
        "            Some(doc) => Ok(Some(doc)),")]),
    ("a checksum not checked: the CRC of a page of a stream", FAST, [(F,
        "                if crc32fast::hash(&whole[..page_len]) != u32_at(&whole, page_len) {",
        "                if false && crc32fast::hash(&whole[..page_len]) != u32_at(&whole, page_len) {")]),
    ("a checksum not checked: the CRC of the header", FAST, [(F,
        "        if crc32fast::hash(&zeroed) != u32_at(b, 48) {",
        "        if false && crc32fast::hash(&zeroed) != u32_at(b, 48) {")]),
    ("a checksum not checked: the CRC of the descriptors", FAST, [(F,
        "        if crc32fast::hash(&bytes) != header.descriptors_crc {",
        "        if false && crc32fast::hash(&bytes) != header.descriptors_crc {")]),
    ("a checksum not checked: the SHA-256 of the file", FAST, [(F,
        "        if sha != trailer {",
        "        if false && sha != trailer {")]),
    # --- of the design, section 11 ("I exactness", "I key-start behavior") ---------------------------------------
    ("an unchecked document: a document of a list after the last of the segment is taken", FAST, [(F,
        "            if doc >= u64::from(self.max_doc) {\n                return bad(",
        "            if false && doc >= u64::from(self.max_doc) {\n                return bad(")]),
    ("a duplicate document: a step of 0 in a list is taken", FAST, [(F,
        "            if step == 0 && (i > 0 || run > 0) {",
        "            if false && step == 0 && (i > 0 || run > 0) {")]),
    ("a duplicate document: a merge of scratch files keeps a pair that is in two of them", FAST, [(B,
        "        if last != Some(pair) {\n            out.put(pair)?;",
        "        if true {\n            out.put(pair)?;")]),
    ("a count and a list start that do not fit: the list starts leave the table of a long list out", FAST, [(B,
        "                        at += list_len(group.count, group.steps);",
        "                        at += group.steps;")]),
    ("an off-by-one base of a run: the table names the first document of a run as the document before it", FAST, [(B,
        "                row = (last, at);",
        "                row = (doc, at);")]),
    ("a seek that misses the edge of a run: a target that is the last document of a run goes to the next run", FAST, [(F,
        "            if self.row(middle)?.0 < target {",
        "            if self.row(middle)?.0 <= target {")]),
    ("a seek that reads every run (right answers, the work of a walk)", FAST, [(F,
        "        let (mut low, mut high) = (if self.len > 0 { self.first / RUN + 1 } else { 0 }, runs);",
        "        let (mut low, mut high) = (if self.len > 0 { self.first / RUN + 1 } else { 0 }, runs);\n        for run in low..high {\n            self.load(run)?;\n        }")]),
    ("a wrong count: an id has one document more than its list", FAST, [(F,
        "                Ok(count as u32)\n",
        "                Ok(count as u32 + 1)\n")]),
    ("the hash of a field is not of the column's dictionary (of nothing)", FAST, [(B,
        "Sha256::of(dictionary.as_slice())",
        "Sha256::of(&[])")]),
    ("the budget: the buffer of pairs takes the whole budget, with no room for a merge", ["memory"], [(B,
        "        let room = |held: usize| self.budget.saturating_sub(reserve + held) / 8;",
        "        let room = |_held: usize| self.budget / 8;")]),
]


def run(names):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        if name not in names:
            continue
        try:
            r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True, timeout=3600)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 60 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or re.search(r"^error(\[E\d+\])?:", text, re.M) and "test result:" not in text:
            return res, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if r.returncode != 0 and not failed:
            failed = ["(the run failed with no failed test named: rc %d)" % r.returncode]
        res[name] = failed or None
    return res, None


def main():
    only = [int(n) for n in os.environ["ONLY"].split(",")] if os.environ.get("ONLY") else None
    head = subprocess.run(["git", "-C", repo, "rev-parse", "HEAD"], capture_output=True, text=True, check=True).stdout.strip()
    rows = [{
        "what": "Bugs planted one at a time in the id map (disk step I, part 1) by results/disk-i/plant.py: it replaces `code` with `planted` in `file`, runs the tests, and puts the file back. The runs: "
        + "; ".join("`%s` (%s)" % (n, " ".join(c)) for n, c in RUNS) + ". `caught_by` names the tests that failed with the bug.",
        "head": head,
    }]
    base, err = run([r[0] for r in RUNS])
    if err or any(base.values()):
        print("the unchanged code does not pass:", base, err)
        sys.exit(1)
    rows.append({"bug": 0, "what": "the unchanged code, before the first bug", "failed": base})
    for n, (what, names, edits) in enumerate(BUGS, 1):
        if only and n not in only:
            continue
        kept = {}
        for file, code, planted in edits:
            path = os.path.join(repo, file)
            text = kept.setdefault(path, open(path).read())
            now = open(path).read()
            if now.count(code) != 1:
                print("bug %d: `code` is in %s %d times, not once" % (n, file, now.count(code)))
                sys.exit(1)
            open(path, "w").write(now.replace(code, planted))
        try:
            res, err = run(names)
        finally:
            for path, text in kept.items():
                open(path, "w").write(text)
        caught = {name: tests for name, tests in res.items() if tests}
        row = {"bug": n, "what": what, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": names,
               "caught": bool(caught) and not err, "caught_by": caught}
        if err:
            row["compile_error"] = err[-600:]
        rows.append(row)
        print(n, "CAUGHT" if row["caught"] else "NOT CAUGHT", what, {k: len(v) for k, v in caught.items()}, flush=True)
    end, err = run([r[0] for r in RUNS])
    rows.append({"bug": 0, "what": "the unchanged code, after the last bug", "failed": end, "compile_error": err})
    dirty = subprocess.run(["git", "-C", repo, "status", "--porcelain", "--", F, B], capture_output=True, text=True).stdout.strip()
    rows.append({"what": "the two source files after the run, against the commit (empty: as committed)", "git_status": dirty})
    with open(out, "w") as f:
        for row in rows:
            f.write(json.dumps(row) + "\n")
    bad = [r["bug"] for r in rows if r.get("bug") and not r.get("caught")]
    print("not caught:", bad, "; the unchanged code at the end:", end, err)
    sys.exit(1 if bad or err or any(end.values()) or dirty else 0)


if __name__ == "__main__":
    main()
