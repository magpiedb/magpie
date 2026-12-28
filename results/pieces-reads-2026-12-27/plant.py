#!/usr/bin/env python3
"""F205 (reads of stored text with pieces on). Plants one bug at a time, runs the tests of the change, puts the files back.
Each edit replaces `code` with `planted` in `file`. The unchanged code must pass first, and again at the end.

Usage: plant.py <repo> <out.jsonl>. Run it in a scratch copy of the checkout: it edits the source. ONLY=1,2: only these."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
RUN = ["cargo", "test", "--release", "-p", "magpiedb", "--no-fail-fast"] + [x for t in ["owners", "trace_memory", "read_cost", "cold_reads", "previews"] for x in ("--test", t)]
OWNERS, STORED, STORE, EXPORT = ("crates/core/src/" + f for f in ["owners.rs", "stored.rs", "store.rs", "export.rs"])
HEAD = "crates/tantivy/src/index/inverted_index_reader.rs"
BUGS = [
    (1, "get_trace looks a piece up by its number alone, without its hour", [
        (OWNERS, "self.runs.insert((hour, run.start)", "self.runs.insert((0, run.start)"),
        (OWNERS, "self.runs.range(..=(hour, n))", "self.runs.range(..=(0, n))"),
        (OWNERS, "if *h != hour || n >=", "if *h != 0 || n >=")]),
    (2, "get_trace takes the own pieces of a text with pointers to lie one after the other", [
        (OWNERS, "            made[w].iter().for_each(|m| self.move_pieces(base, mine.count(w), m));\n", "")]),
    (3, "a span that waited does not say where its own pieces went", [
        (OWNERS, "            answer.move_pieces(w.base[which], w.mine.count(which), &m);\n", "")]),
    (4, "a span that waited loses its end bytes", [
        (OWNERS, "let ends = [0, 1].map(|which| &old[which][(0..w.mine.count(which)).map(|i| val(which, i).len()).sum()..]);", "let ends = [\"\"; 2];")]),
    (5, "the string of a text with pointers grows as the pieces come", [
        (OWNERS, "let mut text = String::with_capacity(len + end.len());", "let mut text = String::new();")]),
    (6, "the owners are looked for in the segment of the reader only", [
        (OWNERS, "for i in own.into_iter().chain(0..segs.len()) {", "for i in own.into_iter().chain(0..0) {")]),
    (7, "the owners are looked for in every segment", [
        (OWNERS, "            if wanted.is_empty() {\n                break;\n            }\n", "")]),
    (8, "the runs of a second segment are put behind the first ones, not in their order", [
        (OWNERS, "                map.runs.sort_unstable_by_key(|r| r.first);\n", "")]),
    (9, "a deleted document is an owner", [(OWNERS, "if !seg.is_deleted(doc) && time", "if time")]),
    (10, "the store keeps no unpacked block", [(STORE, "const UNPACKED_BYTES: usize = 32 << 20;", "const UNPACKED_BYTES: usize = 0;")]),
    (11, "the head of a word list is read when the list is opened", [
        (HEAD, "postings_file_slice.split(8);\n", "postings_file_slice.split(8);\n        total_num_tokens.read_bytes()?;\n")]),
    (12, "a preview is cut after n bytes, not n characters", [
        (STORED, "Ok(good.char_indices().nth(n).map_or(good, |(end, _)| &good[..end]))", "Ok(&good[..good.floor_char_boundary(n)])")]),
    (13, "an owner is read again for each place that asks for it", [
        (OWNERS, "for of_owner in asks.chunk_by(|a, b| a.0 == b.0) {\n                let mut missing", "for of_owner in asks.chunks(1) {\n                let mut missing")]),
]


def run():
    """-> the failed tests, and the first line of each failure (the texts are made-up words)."""
    p = subprocess.run(RUN, cwd=repo, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=1800)
    if "could not compile" in p.stdout:
        sys.exit(p.stdout[-3000:])
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", p.stdout, re.M)))
    assert (p.returncode == 0) == (not failed), p.stdout[-3000:]
    return failed, [msg[:200] for msg in re.findall(r"panicked at \S+:\n(.*)", p.stdout)] + [m[:200] for m in re.findall(r"^Error: (.*)", p.stdout, re.M)]


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
assert run()[0] == [], "the unchanged code does not pass"
with open(out, "w") as rows:
    for n, bug, edits in BUGS:
        if only and n not in only:
            continue
        before = {f: open(os.path.join(repo, f)).read() for f, _, _ in edits}
        after = dict(before)
        for f, code, planted in edits:
            assert after[f].count(code) == 1, f"bug {n}: {after[f].count(code)} times in {f}: {code}"
            after[f] = after[f].replace(code, planted)
        try:
            for f, src in after.items():
                open(os.path.join(repo, f), "w").write(src)
            failed, why = run()
        finally:
            for f, src in before.items():
                open(os.path.join(repo, f), "w").write(src)
        row = {"n": n, "bug": bug, "caught": bool(failed), "caught_by": failed, "failed_at": why}
        print(json.dumps(row), flush=True)
        rows.write(json.dumps(row) + "\n")
assert run()[0] == [], "the code put back does not pass"
print("put back: pass")
