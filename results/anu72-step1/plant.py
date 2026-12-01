#!/usr/bin/env python3
"""Plants one bug at a time (replaces `code` with `planted` in `file`), runs the tests, puts the file back.
Usage: plant.py <repo> <out.jsonl>. The unchanged code must pass first."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
RUNS = [
    ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "tokenizer::", "span::"],
    ["cargo", "test", "--release", "-p", "magpiedb", "--test", "pieces"],
]

BUGS = [
    ("design 9.3 bug 13: the query is tokenized with the analyzer of the field", "crates/core/src/query.rs",
     "    let mut a = crate::tokenizer::analyzer();\n    let mut out = Vec::new();",
     "    let mut a = crate::tokenizer::field_analyzer();\n    let mut out = Vec::new();"),
    ("design 9.3 bug 18: next_piece starts at 0 after a reopen", "crates/core/src/store.rs",
     "info.map_or((0, 0, 0), |c| (c.text_bytes, c.spans, c.next_piece))",
     "info.map_or((0, 0, 0), |c| (c.text_bytes, c.spans, 0 * c.next_piece))"),
    ("the phrase limit is off", "crates/core/src/query.rs",
     "                if positions >= MAX_PHRASE_POSITIONS {",
     "                if positions >= MAX_PHRASE_POSITIONS && positions == 0 {"),
    ("an empty text is given an empty value (as until schema 9)", "crates/core/src/span.rs",
     "            if !text.is_empty() {\n                d.add_text(field, text);",
     "            if !text.is_empty() || text.is_empty() {\n                d.add_text(field, text);"),
    ("the phrase limit is one position too high (4,096 positions pass)", "crates/core/src/query.rs",
     "                if positions >= MAX_PHRASE_POSITIONS {",
     "                if positions > MAX_PHRASE_POSITIONS {"),
    ("the phrase limit counts the words, not the positions", "crates/core/src/query.rs",
     "let positions = words.last().map_or(0, |last| last.0 - words[0].0 + 1);",
     "let positions = words.len();"),
    ("next_piece is not written into a commit (always 0 in the payload)", "crates/core/src/store.rs",
     "wal_seq: seq, text_bytes, spans, next_piece }).unwrap()",
     "wal_seq: seq, text_bytes, spans, next_piece: 0 * next_piece }).unwrap()"),
    ("the commit that ends a half-done drop or delete writes next_piece as 0", "crates/core/src/store.rs",
     "        let mut prepared = self.index.prepare_commit()?;\n        prepared.set_payload(&payload(seq, self.text_bytes, self.spans, self.next_piece));",
     "        let mut prepared = self.index.prepare_commit()?;\n        prepared.set_payload(&payload(seq, self.text_bytes, self.spans, 0));"),
    ("no end mark after a last word that is too long to index", "crates/core/src/tokenizer.rs",
     "            0 if self.last_long => {", "            0 if self.last_long && self.last == usize::MAX => {"),
    ("the end mark for every long word, also one that is not the last", "crates/core/src/tokenizer.rs",
     "(self.last, self.last_long) = (t.position, t.text.len() >= MAX_WORD_BYTES);",
     "(self.last, self.last_long) = (t.position, self.last_long || t.text.len() >= MAX_WORD_BYTES);"),
    ("a word has a length of 1 position (as until schema 9): the next value starts one position late", "crates/core/src/tokenizer.rs",
     "= (t.position, t.offset_from, t.offset_to, 0);", "= (t.position, t.offset_from, t.offset_to, 1);"),
    ("the gap of an empty value is one position short", "crates/core/src/tokenizer.rs",
     "mark(self.out, GAP_MARK, 0, GAP - 1);", "mark(self.out, GAP_MARK, 0, GAP - 2);"),
    ("the store indexes with the plain analyzer (no marks in the index)", "crates/core/src/store.rs",
     "            i.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());\n        }\n        let fields = Fields::new(&index.schema())?;",
     "            i.tokenizers().register(tokenizer::NAME, tokenizer::analyzer());\n        }\n        let fields = Fields::new(&index.schema())?;"),
    ("a read takes only the first value of a text", "crates/core/src/span.rs",
     "(Some(a), Some(b)) => [a, b].into_iter().chain(values).collect::<String>().into(),",
     "(Some(a), Some(_)) => a.into(),"),
    ("a list preview takes only the first value of a text", "crates/core/src/query.rs",
     "spans[i].input_preview = Some(preview(&stored_text(&d, self.fields.input), n).to_string());",
     "spans[i].input_preview = Some(preview(text_of(&d, self.fields.input), n).to_string());"),
    ("r_piece is made with the flag INDEXED: fieldnorms are on (1 byte per document)", "crates/core/src/span.rs",
     "b.add_u64_field(f::R_PIECE, NumericOptions::default().set_indexed());",
     "b.add_u64_field(f::R_PIECE, NumericOptions::from(INDEXED));"),
    ("the words fields keep positions", "crates/core/src/span.rs",
     'set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);',
     'set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions);'),
    ("Options::pieces on: the writer takes a piece number for each span (the option does something)", "crates/core/src/store.rs",
     "                pieces_per_span: testing::PIECES_PER_SPAN.get(),",
     "                pieces_per_span: testing::PIECES_PER_SPAN.get() + opts.pieces as u64,"),
]


def run():
    failed, ok = [], True
    for cmd in RUNS:
        r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed += re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)
        ok = ok and r.returncode == 0
    return (ok, sorted(set(failed))), ""


base, err = run()
assert base is not None and base[0] and not base[1], f"the unchanged code does not pass: {base} {err}"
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
    ok, failed = res
    rows.append({"n": n, "bug": bug, "file": file, "code": code, "planted": planted, "caught": not ok, "failed_tests": failed})
    print(n, bug, "caught" if not ok else "NOT CAUGHT", failed, flush=True)
json.dump(rows, open(out, "w"), indent=1)
again, _ = run()
assert again is not None and again[0], "the code put back does not pass"
print("put back: pass")
