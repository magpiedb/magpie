#!/usr/bin/env python3
"""F80 (schema 13, D282). Plants one bug at a time, runs the tests, puts the files back. A bug is one or more edits:
each replaces `code` with `planted` in `file`. The unchanged code must pass first, and again at the end. The bugs: a
writer that keeps a dropped word list (twice), a query that reads a dropped word list, the wrong field or the wrong
part dropped (three), and a schema change with no new number.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,5 for some of the bugs)
Nothing else may build in the checkout while it runs."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
NICE = ["nice", "-n", "15"]
RUNS = [
    ("door_unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "--test-threads=2", "door::"]),
    ("pieces", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "pieces", "--", "--test-threads=2"]),
    ("fixtures", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "fixtures", "--", "--test-threads=2"]),
    ("previews", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "previews", "--", "--test-threads=2"]),
    ("smoke", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "smoke", "--", "--test-threads=2"]),
    ("model_small", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "--", "--test-threads=2", "model_small"]),
]
CORE = [r[0] for r in RUNS]
SPAN, QUERY = "crates/core/src/span.rs", "crates/core/src/query.rs"
ROOT_COLUMN = """                        let col = ts.segment_reader(addr.segment_ord).fast_fields().str(f::TR_ROOT_SPAN_ID)?;
                        col.map(|c| column_text(&c, addr.doc_id)).transpose()?.flatten().unwrap_or_default()"""
ROOT_TERMS = """                        let inv = ts.segment_reader(addr.segment_ord).inverted_index(fs.tr_root_span_id)?;
                        let (mut terms, mut found) = (inv.terms().stream()?, String::new());
                        while terms.advance() {
                            let mut list = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
                            if list.seek(addr.doc_id) == addr.doc_id {
                                found = String::from_utf8_lossy(terms.key()).into_owned();
                                break;
                            }
                        }
                        found"""
PARENT = "    b.add_text_field(f::PARENT_SPAN_ID, stored.clone());"
ROOT = '    b.add_text_field(f::TR_ROOT_SPAN_ID, TextOptions::default().set_fast("raw"));'
BUGS = [
    ("the writer keeps the word list of parent_span_id (schema 12's option)", [(SPAN, PARENT, "    b.add_text_field(f::PARENT_SPAN_ID, term_only.clone().set_stored());")]),
    ("the writer keeps the word list of tr_root_span_id (schema 12's option)", [(SPAN, ROOT, "    b.add_text_field(f::TR_ROOT_SPAN_ID, column.clone());")]),
    ("a query reads the dropped word list: the long preview finds the root span id in the terms of tr_root_span_id, not in its column", [(QUERY, ROOT_COLUMN, ROOT_TERMS)]),
    ("the wrong field: tr_id loses its word list (it has readers)", [(SPAN, "    b.add_text_field(f::TR_ID, term_only.clone());", "    b.add_text_field(f::TR_ID, stored.clone());")]),
    ("the wrong part: tr_root_span_id keeps its terms and loses its column", [(SPAN, ROOT, "    b.add_text_field(f::TR_ROOT_SPAN_ID, term_only.clone());")]),
    ("the wrong part: parent_span_id keeps its terms and is not stored", [(SPAN, PARENT, "    b.add_text_field(f::PARENT_SPAN_ID, term_only.clone());")]),
    ("the schema changes and the number stays 12", [(SPAN, "pub(crate) const SCHEMA_VERSION: u32 = 13;", "pub(crate) const SCHEMA_VERSION: u32 = 12;")]),
]


def run(names=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        if name not in (names or CORE):
            continue
        try:
            r = subprocess.run(NICE + cmd, cwd=repo, env=env, capture_output=True, text=True, timeout=1800)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 30 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
base, err = run()
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in schema 13 (D282, F80) by results/schema13/plant.py: it replaces `code` with `planted` in `file`, runs the tests, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (bug, edits) in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        res, err = run()
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "schema 13", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run()
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
