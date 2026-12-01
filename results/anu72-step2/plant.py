#!/usr/bin/env python3
"""ANU-72 build step 2 (the cut, every piece own). Plants one bug at a time (replaces `code` with `planted` in
`file`), runs the tests, puts the file back. The unchanged code must pass first, and again at the end.
Bugs 1 to 25 are of this step. Bugs 26 to 38 are the bugs of build step 1 (results/anu72-step1/plant.py) that are
not among the 25, planted again: this step changed the texts in `to_doc` and the reads, and two of their code
lines. The script of step 1 does not fit the code any more: this one takes its place.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,14 for some of the bugs)
Nothing else may build in the checkout while it runs. About 2 to 3 minutes for each bug of this step (the model
test is one of its runs), 1 minute for each bug of step 1."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MAGPIE_TESTING_CUT_TEXTS", None)
CORE = [
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "cut::", "span::", "tokenizer::"]),
    ("pieces", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "pieces"]),
    ("model_cut", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_cut"]),
]
# The cutter is one copy: the bench takes it from the core. Its own test of the cut rules runs for the cutter's bugs.
BENCH = ("bench cut_rules", ["cargo", "test", "--release", "-p", "magpie-bench", "cut_rules"])
CUT, SPAN, STORE, TOK = "crates/core/src/cut.rs", "crates/core/src/span.rs", "crates/core/src/store.rs", "crates/core/src/tokenizer.rs"
QUERY = "crates/core/src/query.rs"

BUGS = [
    # the cutter (docs/DESIGN-PIECES.md 9.3: "the 27 bugs of step 1d are planted again where their rule is in the store's code")
    ("the cutter: a cut inside a word (cut-inside-word of the bench)", CUT,
     "            } else if let Some(word_end) = pl.inside(p) {",
     "            } else if let Some(word_end) = pl.inside(p).filter(|_| false) {"),
    ("the cutter: a cut right after a backslash (cut-after-backslash of the bench)", CUT,
     "            } else if b[p - 1] == b'\\\\' {",
     "            } else if b[p - 1] == b'\\\\' && p == usize::MAX {"),
    ("the cutter: a middle piece may have 7 positions (seven-words of the bench)", CUT,
     "            } else if pl.pos_at(p) - first < MIN_POSITIONS {",
     "            } else if pl.pos_at(p) - first < MIN_POSITIONS - 1 {"),
    ("the cutter: a cut inside a character", CUT,
     "            if !pl.text.is_char_boundary(p) {",
     "            if !pl.text.is_char_boundary(p) && p == usize::MAX {"),
    ("the cutter: an end of 257 bytes with no word is taken off (the limit is 256)", CUT,
     "        Some(t) if len - t.to as usize <= END_BYTES => t.to as usize,",
     "        Some(t) if len - t.to as usize <= END_BYTES + 1 => t.to as usize,"),
    ("the cutter: the end position of a middle piece is one too high", CUT,
     "            pieces.push((s, if s == end { pl.positions } else { pl.pos_at(s) }));",
     "            pieces.push((s, if s == end { pl.positions } else { pl.pos_at(s) + 1 }));"),
    ("the cutter: no forced cut at 8 times the target", CUT,
     "            if (i + 1 >= self.min && h >> self.shift == 0) || i + 1 >= self.max {",
     "            if i + 1 >= self.min && h >> self.shift == 0 {"),
    ("the cutter: a cut by content before a quarter of the target", CUT,
     "            if (i + 1 >= self.min && h >> self.shift == 0) || i + 1 >= self.max {",
     "            if h >> self.shift == 0 || i + 1 >= self.max {"),
    ("the runs: a run can hold 257 pieces (the count does not fit its 8 bits)", CUT,
     "first << RUN_BITS | ((numbers.end - first).min(per) - 1))",
     "first << RUN_BITS | ((numbers.end - first).min(per + 1) - 1))"),
    # the write path
    ("the write: the end bytes of a cut text are not stored", SPAN,
     "                    if cut.end < text.len() {",
     "                    if cut.end < text.len() && cut.end == usize::MAX {"),
    ("the write: `o_in` says that a gap follows each piece", SPAN,
     "                        d.add_u64(self.o[i], (end_position as u64) << 1);",
     "                        d.add_u64(self.o[i], (end_position as u64) << 1 | 1);"),
    ("the write: a text under 256 bytes is cut too", SPAN,
     ".filter(|_| text.len() >= cut::CUT_FROM && text.len() < u32::MAX as usize)",
     ".filter(|_| !text.is_empty() && text.len() < u32::MAX as usize)"),
    ("the write: the pieces of the output get the numbers of the input", SPAN,
     "            next += n as u64;\n        }\n        next\n    }",
     "            next += (i * n as usize) as u64;\n        }\n        next\n    }"),
    ("the write: no recipe (`r_in`, `r_out`)", SPAN,
     "                d.add_u64(self.p[i], run);\n                d.add_u64(self.r[i], run);",
     "                d.add_u64(self.p[i], run);"),
    ("the write: the counter of piece numbers does not move (every span takes the same numbers)", STORE,
     "                    self.next_piece = self.fields.number_pieces(&mut doc, pieces, self.next_piece);",
     "                    self.fields.number_pieces(&mut doc, pieces, self.next_piece);"),
    ("the replay of the write log does not cut", STORE,
     "prepare_spans(&fields, spans, replace, cut)?.1,",
     "prepare_spans(&fields, spans, replace, false)?.1,"),
    # the read path
    ("the read: a text is its first value only (bug 14 of build step 1)", SPAN,
     "        (Some(a), Some(b)) => [a, b].into_iter().chain(values).collect::<String>().into(),",
     "        (Some(a), Some(_)) => a.into(),"),
    ("the read: a preview is read from the first value only (bug 15 of build step 1: not caught then)", SPAN,
     "        for v in d.get_all([self.input, self.output][which]).chain(d.get_all(self.r_end[which])).filter_map(|v| v.as_str()) {",
     "        for v in d.get_all([self.input, self.output][which]).chain(d.get_all(self.r_end[which])).filter_map(|v| v.as_str()).take(1) {"),
    ("the read: a text without its end bytes", SPAN,
     "    let mut values = d.get_all(field).chain(d.get_all(end)).filter_map(|v| v.as_str());",
     "    let mut values = d.get_all(field).chain(d.get_all(end).take(0)).filter_map(|v| v.as_str());"),
    ("the read: a preview without the end bytes", SPAN,
     "        for v in d.get_all([self.input, self.output][which]).chain(d.get_all(self.r_end[which])).filter_map(|v| v.as_str()) {",
     "        for v in d.get_all([self.input, self.output][which]).chain(d.get_all(self.r_end[which]).take(0)).filter_map(|v| v.as_str()) {"),
    ("the read: a preview counts the bytes of the values before, not their characters", SPAN,
     "            left -= v.chars().count();",
     "            left = left.saturating_sub(v.len());"),
    ("the read: a preview does not stop at its last character (it goes on with the next value)", SPAN,
     "            if end < v.len() {\n                break;\n            }",
     "            if end < v.len() && end == usize::MAX {\n                break;\n            }"),
    # the positions over many values (planted in build step 1 too: there only unit tests could see them)
    ("the analyzer: a word is 1 position long, so the next value starts one position late", TOK,
     "= (t.position, t.offset_from, t.offset_to, 0);", "= (t.position, t.offset_from, t.offset_to, 1);"),
    ("the analyzer: no end mark after a last word that is too long to index", TOK,
     "            0 if self.last_long => {", "            0 if self.last_long && self.last == usize::MAX => {"),
    ("the store indexes with the plain analyzer", STORE,
     "            i.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());\n        }\n        let fields = Fields::new(&index.schema())?;",
     "            i.tokenizers().register(tokenizer::NAME, tokenizer::analyzer());\n        }\n        let fields = Fields::new(&index.schema())?;"),
]
STEP2 = len(BUGS)
# The bugs of build step 1, as its script had them (two on the code lines of today: the empty text, the option).
BUGS += [
    ("step 1, design 9.3 bug 13: the query is tokenized with the analyzer of the field", QUERY,
     "    let mut a = crate::tokenizer::analyzer();\n    let mut out = Vec::new();",
     "    let mut a = crate::tokenizer::field_analyzer();\n    let mut out = Vec::new();"),
    ("step 1, design 9.3 bug 18: next_piece starts at 0 after a reopen", STORE,
     "info.map_or((0, 0, 0), |c| (c.text_bytes, c.spans, c.next_piece))",
     "info.map_or((0, 0, 0), |c| (c.text_bytes, c.spans, 0 * c.next_piece))"),
    ("step 1: the phrase limit is off", QUERY,
     "                if positions >= MAX_PHRASE_POSITIONS {",
     "                if positions >= MAX_PHRASE_POSITIONS && positions == 0 {"),
    ("step 1: an empty text is given an empty value (as until schema 9)", SPAN,
     "                None if !text.is_empty() => d.add_text(field, text),",
     "                None if !text.is_empty() || text.is_empty() => d.add_text(field, text),"),
    ("step 1: the phrase limit is one position too high (4,096 positions pass)", QUERY,
     "                if positions >= MAX_PHRASE_POSITIONS {",
     "                if positions > MAX_PHRASE_POSITIONS {"),
    ("step 1: the phrase limit counts the words, not the positions", QUERY,
     "let positions = words.last().map_or(0, |last| last.0 - words[0].0 + 1);",
     "let positions = words.len();"),
    ("step 1: next_piece is not written into a commit (always 0 in the payload)", STORE,
     "wal_seq: seq, text_bytes, spans, next_piece }).unwrap()",
     "wal_seq: seq, text_bytes, spans, next_piece: 0 * next_piece }).unwrap()"),
    ("step 1: the commit that ends a half-done drop or delete writes next_piece as 0", STORE,
     "        let mut prepared = self.index.prepare_commit()?;\n        prepared.set_payload(&payload(seq, self.text_bytes, self.spans, self.next_piece));",
     "        let mut prepared = self.index.prepare_commit()?;\n        prepared.set_payload(&payload(seq, self.text_bytes, self.spans, 0));"),
    ("step 1: the end mark for every long word, also one that is not the last", TOK,
     "(self.last, self.last_long) = (t.position, t.text.len() >= MAX_WORD_BYTES);",
     "(self.last, self.last_long) = (t.position, self.last_long || t.text.len() >= MAX_WORD_BYTES);"),
    ("step 1: the gap of an empty value is one position short", TOK,
     "mark(self.out, GAP_MARK, 0, GAP - 1);", "mark(self.out, GAP_MARK, 0, GAP - 2);"),
    ("step 1: r_piece is made with the flag INDEXED: fieldnorms are on (1 byte per document)", SPAN,
     "b.add_u64_field(f::R_PIECE, NumericOptions::default().set_indexed());",
     "b.add_u64_field(f::R_PIECE, NumericOptions::from(INDEXED));"),
    ("step 1: the words fields keep positions", SPAN,
     'set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);',
     'set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions);'),
    ("step 1: Options::pieces on: the writer cuts long texts (the option does something)", STORE,
     "        let cut = testing::CUT_TEXTS.get();",
     "        let cut = testing::CUT_TEXTS.get() || opts.pieces;"),
]


def run(file, n=1):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). The bugs of step 1 have its two
    runs (the model test of this step is not for them)."""
    res = {}
    for name, cmd in (CORE if n <= STEP2 else CORE[:2]) + ([BENCH] if file == CUT else []):
        r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


base, err = run(CUT)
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
        res, err = run(file, n)
    finally:
        open(path, "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"n": n, "bug": bug, "file": file, "code": code, "planted": planted, "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
again, _ = run(CUT)
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
