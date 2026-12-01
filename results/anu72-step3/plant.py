#!/usr/bin/env python3
"""ANU-72 build step 3, gates 1 and 2 (schema 11 and helpers; the scan search). Plants one bug at a time (replaces
`code` with `planted` in `file`), runs the tests, puts the file back. The unchanged code must pass first, and again
at the end. Bugs 1 to 5 are the five of gate 1 in docs/DESIGN-PIECES.md section 13, 6 to 12 are more of gate 1,
13 to 17 are the five of gate 2, 18 to 22 are more of gate 2, 23 to 25 are of the rule that closes a batch of the
scan (the first of them is the defect that the review of gates 1 and 2 found).
The bugs of build steps 1 and 2 have their own script (results/anu72-step2/plant.py): run it after this one.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,14 for some of the bugs)
Nothing else may build in the checkout while it runs. About 1.5 minutes for each bug (the model test with cut
texts is one of its runs)."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH"]:
    env.pop(name, None)
RUNS = [
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "cut::", "span::", "tokenizer::", "scan::"]),
    ("pieces", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "pieces"]),
    ("model_cut", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_cut"]),
]
CUT, SPAN, TOK = "crates/core/src/cut.rs", "crates/core/src/span.rs", "crates/core/src/tokenizer.rs"
QUERY, SCAN = "crates/core/src/query.rs", "crates/core/src/scan.rs"
SCAN_LINE = "                        Some(which) => Box::new(crate::scan::Scan { today: today(*fld)?, which, fields: *fs, state: self.scan.clone() }),"
TEXT_LINE = "            let text = self.fields.text(&stored, self.which);"

BUGS = [
    # gate 1: the five of the design
    ("gate 1: the guard counts positions that are not distinct (two words at one position are taken as neighbours: the hole is -1, which wraps)", QUERY,
     "                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) {",
     "                if words.windows(2).any(|w| w[1].0.wrapping_sub(w[0].0).wrapping_sub(1) >= crate::tokenizer::GAP) {"),
    ("gate 1: the guard allows 64 positions left out", QUERY,
     "                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) {",
     "                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP + 1) {"),
    ("gate 1: the size limit follows the gap (a phrase of 64 positions or more is refused)", QUERY,
     "pub(crate) const MAX_PHRASE_POSITIONS: usize = 1 << 12;",
     "pub(crate) const MAX_PHRASE_POSITIONS: usize = crate::tokenizer::GAP;"),
    ("gate 1: the hash has no length (two pieces of unequal length and one hash are one piece)", CUT,
     "        PieceId { hash, len: bytes.len() as u32 }",
     "        PieceId { hash, len: 0 }"),
    ("gate 1: the hash has no hour (the same bytes in two hours are one piece)", CUT,
     "                h.write_i64(hour);\n", ""),
    # gate 1: more
    ("gate 1: the guard is off", QUERY,
     "                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) {",
     "                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) && words.is_empty() {"),
    ("gate 1: the gap is still 4,096 positions (so the guard lets 64 through)", TOK,
     "pub const GAP: usize = 64;", "pub const GAP: usize = 1 << 12;"),
    ("gate 1: the gap of an empty value is 63 positions, the guard says 64", TOK,
     "mark(self.out, GAP_MARK, 0, GAP - 1);", "mark(self.out, GAP_MARK, 0, GAP - 2);"),
    ("gate 1: the hash of a text has no length of its pieces", CUT,
     "                h.write_u32(p.len);\n", ""),
    ("gate 1: the stitch fields keep no positions", SPAN,
     'let stitches = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions);',
     'let stitches = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqs);'),
    ("gate 1: the list of pieces has the dead documents too", SCAN,
     "        for doc in (0..seg.max_doc()).filter(|doc| alive.is_none_or(|a| a.is_alive(*doc))) {\n            let d: TantivyDocument = stored.get(doc)?;",
     "        for doc in 0..seg.max_doc() {\n            let d: TantivyDocument = stored.get(doc)?;"),
    ("gate 1: the list of pieces takes a slot of a stitch as 16 positions", SCAN,
     "positions.iter().map(|p| p / cut::SLOT_POSITIONS)", "positions.iter().map(|p| p / (cut::SLOT_POSITIONS / 2))"),
    # gate 2: the five of the design
    ("gate 2: the scan drops the end bytes", SCAN, TEXT_LINE,
     "            let text: String = stored.get_all(field).filter_map(|v| v.as_str()).collect();"),
    ("gate 2: the scan joins two values with a space", SCAN, TEXT_LINE,
     '            let text = format!("{}{}", stored.get_all(field).filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "), stored.get_first(self.fields.r_end[self.which]).and_then(|v| v.as_str()).unwrap_or_default());'),
    ("gate 2: the scan search takes the analyzer of the field for the query", QUERY,
     "                let words = tokenize(part); // (position, word): dropped long words leave a gap in positions",
     "                let words = if scan && fields.len() == 2 { let mut a = crate::tokenizer::field_analyzer(); let mut ts = a.token_stream(part); let mut out = Vec::new(); while ts.advance() { out.push((ts.token().position, ts.token().text.clone())); } out } else { tokenize(part) };"),
    ("gate 2: with the scan search, `prefix` is run as `contains`", QUERY,
     "                        (_, Some(inside)) => crate::contains::query(fld, &words, inside)?,",
     "                        (_, Some(inside)) => crate::contains::query(fld, &words, inside || scan)?,"),
    ("gate 2: a candidate of the scan is left out when a query word is not in its word list", QUERY, SCAN_LINE,
     "                        Some(which) => any_of(vec![\n"
     "                            Box::new(BooleanQuery::intersection(vec![Box::new(crate::scan::Scan { today: today(*fld)?, which, fields: *fs, state: self.scan.clone() }) as Box<dyn Query>, Box::new(BooleanQuery::intersection(words.iter().map(|(_, w)| term(*fld, w)).collect()))])),\n"
     "                            Box::new(BooleanQuery::new(vec![(Occur::Must, today(*fld)?), (Occur::MustNot, Box::new(tantivy::query::ExistsQuery::new(f::PIECE_COLUMNS[2 + which].to_string(), false)))])),\n"
     "                        ]),"),
    # gate 2: more
    ("gate 2: the scan reads the dead documents too", SCAN,
     "(0..seg.max_doc()).filter(|doc| cut.first(*doc).is_some() && alive.is_none_or(|a| a.is_alive(*doc))).collect();",
     "(0..seg.max_doc()).filter(|doc| cut.first(*doc).is_some() && (alive.is_none() || alive.is_some())).collect();"),
    ("gate 2: the answers of the first small index of a segment are lost when a second one starts", SCAN,
     "                self.matches(std::mem::replace(&mut small, self.small()?), &mut docs)?;",
     "                small = self.small()?;"),
    ("gate 2: the scan of the output reads the input", SCAN, TEXT_LINE,
     "            let text = self.fields.text(&stored, 0);"),
    ("gate 2: the candidates of the output are the spans with a cut input", SCAN,
     "        let cut = seg.fast_fields().u64(f::PIECE_COLUMNS[2 + self.which])?;",
     "        let cut = seg.fast_fields().u64(f::PIECE_COLUMNS[2])?;"),
    ("gate 2: the scan search also scans the error text as if it were the input", QUERY,
     "                    let which = [fs.input, fs.output].iter().position(|cut| cut == fld).filter(|_| scan);",
     "                    let which = [fs.input, fs.output, fs.error].iter().position(|cut| cut == fld).map(|i| i % 2).filter(|_| scan);"),
    ("gate 2: a batch of the scan is closed after the text that reaches 4 MB, not before the text that would pass it (the defect of the first code: 3 MiB and 2 MiB are one batch of 5 MiB)", SCAN,
     "            if !small.docs.is_empty() && small.bytes + text.len() > BATCH_BYTES {",
     "            if small.bytes >= BATCH_BYTES {"),
    ("gate 2: a text that fills a batch of the scan to exactly 4 MB starts a new batch", SCAN,
     "            if !small.docs.is_empty() && small.bytes + text.len() > BATCH_BYTES {",
     "            if !small.docs.is_empty() && small.bytes + text.len() >= BATCH_BYTES {"),
    ("gate 2: an empty batch of the scan is made and searched before a first text of over 4 MB", SCAN,
     "            if !small.docs.is_empty() && small.bytes + text.len() > BATCH_BYTES {",
     "            if small.bytes + text.len() > BATCH_BYTES {"),
]


def run():
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


base, err = run()
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = []
only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
for n, (bug, file, code, planted) in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    path = os.path.join(repo, file)
    src = open(path).read()
    assert src.count(code) == 1, f"bug {n}: the code is in {file} {src.count(code)} times"
    open(path, "w").write(src.replace(code, planted))
    try:
        res, err = run()
    finally:
        open(path, "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"n": n, "bug": bug, "file": file, "code": code, "planted": planted, "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
again, _ = run()
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
