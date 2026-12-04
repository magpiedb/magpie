#!/usr/bin/env python3
"""The line of every reader of a span id or trace id, on main and on the three gate branches.

    python3 results/disk-i/readers.py            # writes the table into docs/disk/i-readers.md, and readers.json
    python3 results/disk-i/readers.py --check    # exit 1 when a site is on no branch, or the search finds a new line

Each site is a file and a pattern of the line. The script reads the file at each ref with `git show`, so the line
numbers are those of the ref, not of the checkout. It also runs the wide search of the design (section 8, last
paragraph) on each ref and fails when a hit is in no site and not in `NOT_A_LOOKUP`: a new reader of an id cannot
come in without a line in the table.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REFS = [("main", "origin/main"), ("G4", "origin/t3/pieces-fast-search"), ("G4c", "origin/t3/gate-4c"), ("G5", "origin/t3/gate-5")]
SRC = "crates/core/src/"

# What a reader needs of the id map. The letters are explained in docs/disk/i-readers.md.
# (number, file, pattern of the line, the call, what it needs, the case of testdata/id-lookups/cases.json)
SITES = [
    # --- queries ---------------------------------------------------------------------------------------------
    (1, "query.rs", r"let q = term\(self\.fields\.trace_id, trace_id\);", "`Store::get_trace`", "L spans", "get_trace"),
    (2, "query.rs", r"self\.scores_of\(term\(self\.fields\.trace_id, trace_id\)\)", "`Store::get_scores`", "L traces +score", "get_scores"),
    (3, "query.rs", r"\(fs\.tr_id, &tf\.trace_id\)", "`plan_filter`: `TraceFilter::trace_id`", "L traces +T", "find_traces_by_id"),
    (4, "query.rs", r"TermSetQuery::new\(ids\.into_iter\(\)\.map\(\|t\| Term::from_field_text\(self\.fields\.tr_id, &t\)\)\)", "`in_ids`: the summaries of the traces that a span join found", "S traces +T", "any_span_join"),
    (5, "query.rs", r"let inv = seg\.inverted_index\(self\.fields\.tr_id\)\?;", "`summary_addrs`: the place of the summary of each trace (for `find_sessions`, `session.rs`, and a tool, 34)", "L traces +T", "session_previews"),
    (6, "query.rs", r"\(fs\.trace_id, &fl\.trace_id\),", "`build`: `Filter::trace_id` of a span query (search, count, aggregate); on the gates also a KEY of the fast path", "L spans (+F as a key)", "search_by_trace"),
    (7, "query.rs", r"seg\.inverted_index\(fs\.trace_id\)\?, seg\.inverted_index\(fs\.span_id\)\?", "`find_copies`: the span documents of (trace, span) for a preview and for the commit's read of an old source", "P spans", "long_preview"),
    (8, "export.rs", r"let query = term\(self\.fields\.trace_id, &q\.trace_id\);", "`Store::trace_spans`", "L spans", "trace_spans"),
    (9, "export.rs", r"BooleanQuery::intersection\(vec!\[term\(self\.fields\.trace_id, trace_id\), term\(self\.fields\.span_id, span_id\)\]\)", "`Store::get_span`", "P spans", "get_span"),
    (10, "score_agg.rs", r"TermSetQuery::new\(facts\.traces\.iter\(\)\.map\(\|t\| Term::from_field_text\(fs\.tr_id, t\)\)\)", "sums of scores joined to their traces: the summaries of the scored traces", "S traces +T", "score_sums_by_trace"),
    (11, "score_agg.rs", r"Term::from_field_text\(fs\.trace_id, &facts\.traces\[\*i as usize\]\)", "sums of scores by an attribute of the root span: the traces", "S spans (with 12)", "score_sums_by_root"),
    (12, "score_agg.rs", r"Term::from_field_text\(fs\.span_id, root\)", "the same: the root span ids (a set of trace ids AND a set of span ids)", "S spans", "score_sums_by_root"),
    # --- the writer: reads of the last commit ----------------------------------------------------------------
    (13, "trace.rs", r"let inv = seg\.inverted_index\(fs\.trace_id\)\?;", "`committed_facts`: the facts of the stored spans of a trace that gets a write", "L spans", "write_to_stored_trace"),
    (14, "trace.rs", r"let inv = seg\.inverted_index\(id_field\)\?;", "`trace_nums`: the number of a trace, from its summary (`tr_id`) or its spans (`trace_id`)", "L traces +T / L spans", "write_to_stored_trace"),
    (15, "store.rs", r"trace_nums\(&self\.treader\.searcher\(\), self\.fields\.tr_id, &unknown\)", "the caller of 14 with `tr_id`", "L traces +T", "write_to_stored_trace"),
    (16, "store.rs", r"trace_nums\(&self\.reader\.searcher\(\), self\.fields\.trace_id, &orphans\)", "the caller of 14 with `trace_id` (spans with no summary after a crash)", "L spans", "(crash test)"),
    (17, "store.rs", r"let inv = seg\.inverted_index\(fs\.trace_id\)\?;", "`rebuild`: the stored spans of a trace in an hour (pieces)", "L spans +time", "(pieces tests)"),
    (18, "store.rs", r"Box::new\(TermQuery::new\(Term::from_field_text\(self\.fields\.(trace_id, trace_id|span_id, span_id)\), IndexRecordOption::Basic\)\)", "`row2`: the stored copies of (trace, span) before an upsert with pieces", "P spans", "(pieces tests)"),
    (19, "store.rs", r"TermSetQuery::new\(traces\.iter\(\)\.map\(\|t\| Term::from_field_text\(fs\.trace_id, t\)\)\)", "`scores_now`: every score of the touched traces", "S traces +score", "scores_survive_summary"),
    (20, "load.rs", r"let inv = seg\.inverted_index\(fs\.trace_id\)\?;", "`each_live`: the load of a trace that is not in the cache (pieces)", "L spans", "(pieces tests)"),
    (21, "load.rs", r"seg\.inverted_index\(fs\.trace_id\)\?\.terms\(\)\.get\(trace_id\.as_bytes\(\)\)\?\.is_some\(\)", "`load`: which segments have the trace", "E spans", "(pieces tests)"),
    (22, "owners.rs", r"let inv = seg\.inverted_index\(self\.fs\.trace_id\)\?;", "the owners of the pieces of a trace in an hour", "L spans +time", "(pieces tests)"),
    # --- the writer: deletes ---------------------------------------------------------------------------------
    (23, "store.rs", r"Box::new\(TermQuery::new\(Term::from_field_text\(self\.fields\.(trace_id, &trace_id|span_id, &fact\.span_id)\), IndexRecordOption::Basic\)\),", "`upsert`: delete the old version of (trace, span)", "D spans, P", "upsert"),
    (24, "store.rs", r"self\.index\.delete_term\(Term::from_field_text\(self\.fields\.trace_id, &trace_id\)\);", "`Prepared::DeleteTrace`: every span of the trace", "D spans, L", "delete_trace"),
    (25, "store.rs", r"self\.traces\.delete_term\(Term::from_field_text\(self\.fields\.trace_id, &trace_id\)\);", "`Prepared::DeleteTrace`: the summary AND the scores of the trace", "D traces, L (all types)", "delete_trace"),
    (26, "store.rs", r"let mut gone: Vec<Box<dyn Query>> = vec!\[Box::new\(TermQuery::new\(Term::from_field_text\(fs\.trace_id, &trace_id\), IndexRecordOption::Basic\)\)\];", "`rebuild`: delete the spans of a trace in an hour", "D spans, L +time", "(pieces tests)"),
    (27, "store.rs", r"ids\.extend\(column_text\(&id, doc\)\?\.map\(\|t\| Term::from_field_text\(fs\.trace_id, &t\)\)\);", "`drop_inner`: the scores of the traces that a drop takes", "D traces, S (all types)", "drop_before"),
    (28, "store.rs", r"self\.traces\.delete_term\(Term::from_field_text\(self\.fields\.tr_id, trace_id\)\); // the summary of the last commit", "the commit: delete the old summary of a trace. NEVER its scores", "D traces, L +T", "scores_survive_summary"),
    (29, "store/delete.rs", r"TermSetQuery::new\(ids\.iter\(\)\.map\(\|t\| Term::from_field_text\(fs\.tr_id, t\)\)\)", "`delete_traces(TraceIds)`: the summaries of the listed traces", "S traces +T", "delete_traces_by_id"),
    (30, "store/delete.rs", r"chunk\.iter\(\)\.map\(\|t\| Term::from_field_text\(fs\.trace_id, t\)\)\.collect\(\)", "the same: the scores of the listed traces, also of a trace with no span", "D traces, S +score", "delete_traces_by_id"),
    (31, "store/delete.rs", r"ids\.extend\(column_text\(&id, doc\)\?\.map\(\|t\| Term::from_field_text\(fs\.trace_id, &t\)\)\);", "a delete by user, session or filter: the scores of the found traces", "D traces, S +score", "delete_traces_by_user"),
    (32, "store/delete.rs", r"Box::new\(TermSetQuery::new\(traces\)\) as Box<dyn Query>,", "`delete_scores`: the query of 30 and 31 (also by `sc_session`: stays native)", "D traces, S +score", "delete_traces_by_user"),
    # --- tools -----------------------------------------------------------------------------------------------
    (33, "disk.rs", r"BooleanQuery::intersection\(vec!\[term\(fs\.trace_id, trace\), term\(fs\.span_id, span\)\]\)", "a tool of the bench (`internals`): one span by its ids", "P spans", "get_span"),
    (34, "disk.rs", r"let addrs = st\.summary_addrs\(&ts, &ids\)\.unwrap\(\);", "a tool of the bench: the summaries of some traces, through 5", "L traces +T", "session_previews"),
    # --- the gates: the fast search (not on main) ------------------------------------------------------------
    (35, "narrow.rs", r"match seg\.inverted_index\(key\.field\(\)\)\?\.get_term_info\(key\)\? \{", "the key start: one LOOK for each key (a trace id is one of the keys)", "E + F", "(gate tests)"),
    (36, "narrow.rs", r"keys\.sort_by_key\(\|\(_, info\)\| info\.doc_freq\);", "the choice: the key with the shortest list", "F", "(gate tests)"),
    (37, "narrow.rs", r"prim::walk_list\(&\*seg\.inverted_index\(k0\.field\(\)\)\?, info0, alive, &mut cands, &mut m\.tank\)", "the candidates: a WALK of the shortest key's list", "L spans", "(gate tests)"),
    (38, "narrow.rs", r"let inv = seg\.inverted_index\(key\.field\(\)\)\?;|let Some\(mut c\) = Cursor::open\(&inv, info, false, None, &mut m\.tank\)\?", "the other keys: a cursor on the list of each key, then a SEEK to each candidate", "L spans with seek", "(gate tests)"),
    (39, "narrow.rs", r"let trace_key: Option<String> = ", "the trace id of a candidate: the text of a trace key, or the column", "column", "(gate tests)"),
    (40, "narrow.rs", r"seg\.fast_fields\(\)\.dynamic_column_handles\(f::TRACE_ID\)", "the trace id column, opened once for a call (D302 on 4c)", "column (share it)", "(gate tests)"),
    (41, "fast.rs", r"let inv = seg\.inverted_index\(self\.fs\.trace_id\)\?;", "the owners of a trace: the documents of the trace in a segment", "L spans + F (fuel)", "(gate tests)"),
    (42, "fast.rs", r"seg\.fast_fields\(\)\.str\(f::TRACE_ID\)\?\.ok_or_else", "the trace id of a document, from the column", "column", "(gate tests)"),
    (43, "prim.rs", r"pub\(crate\) fn walk_list\(inv: &InvertedIndexReader, info: &TermInfo,", "the primitive WALK: takes a word list and a term info", "L (new: a key list)", "(gate tests)"),
    (44, "prim.rs", r"Some\(self\.list\.seek\(d\)\)", "the primitive cursor SEEK, for words and for keys: a key of a map needs a kind of its own", "L with seek", "(gate tests)"),
    (45, "query.rs", r"keys\.push\(Term::from_field_text\(field, v\)\);", "the keys of a fast search: every exact field of the filter, the trace id too", "E + F", "(gate tests)"),
]

# The wide search of the design: every line with one of these is a reader, a writer, or on the list below.
WIDE = r"fs\.trace_id|fs\.span_id|fs\.tr_id|fields\.trace_id|fields\.span_id|fields\.tr_id|f::TR_ID\b|key\.field\(\)"
# Lines of the wide search that are not a look-up by id: the reason for each.
NOT_A_LOOKUP = [
    (r"d\.add_text\((fs|fields)\.(trace_id|span_id|tr_id)", "a writer puts the value into a document"),
    (r"(text|one|id_of)\((d, )?(self\.)?fs\.(trace_id|span_id)\)", "reads the stored value of a document that it already has"),
    (r"trace_id: g\(f::TRACE_ID\)|span_id: g\(f::SPAN_ID\)|tr_id: g\(f::TR_ID\)|b\.add_text_field\(f::TR_ID", "the field of the schema"),
    (r"w\.delete_term\((tantivy::)?Term::from_field_text\(fs\.(tr_id|span_id), \"(t|dead)\"\)\)", "a unit test of the file makes a deleted document"),
    (r"trace_nums\(&index\.reader\(\)\.unwrap\(\)\.searcher\(\), fs\.tr_id, &\[\"t\"\]\)", "a unit test of export.rs"),
    (r"s\.search\(&TermQuery::new\(Term::from_field_text\(st\.fields\.trace_id, \"t\"\)", "a unit test of store.rs"),
    (r"k\.field\(\) == self\.n\.fields\.trace_id", "site 39"),
    (r"// |/// ", "a comment"),
]


def show(ref, path):
    out = subprocess.run(["git", "-C", str(ROOT), "show", f"{ref}:{path}"], capture_output=True, text=True)
    return out.stdout.splitlines() if out.returncode == 0 else None


def main():
    files = {}
    for _, ref in REFS:
        names = subprocess.run(["git", "-C", str(ROOT), "ls-tree", "-r", "--name-only", ref, SRC], capture_output=True, text=True, check=True).stdout.split()
        for name in names:
            if name.endswith(".rs") and "/idmap" not in name:
                files[(ref, name[len(SRC):])] = show(ref, name)
    shas = {name: subprocess.run(["git", "-C", str(ROOT), "rev-parse", ref], capture_output=True, text=True, check=True).stdout.strip() for name, ref in REFS}

    rows, covered, problems = [], set(), []
    for number, file, pattern, call, needs, case in SITES:
        rx = re.compile(pattern)
        cells = {}
        for name, ref in REFS:
            lines = files.get((ref, file))
            hits = [i + 1 for i, line in enumerate(lines or []) if rx.search(line)]
            covered.update((ref, file, i) for i in hits)
            cells[name] = hits if lines is not None else None
        if not any(cells.values()):
            problems.append(f"site {number} ({file}: {pattern}) is on no branch")
        rows.append({"site": number, "file": SRC + file, "call": call, "needs": needs, "case": case, "lines": cells})

    wide = re.compile(WIDE)
    for (ref, file), lines in sorted(files.items()):
        for i, line in enumerate(lines, 1):
            if wide.search(line) and (ref, file, i) not in covered and not any(re.search(rx, line) for rx, _ in NOT_A_LOOKUP):
                problems.append(f"{ref}:{SRC}{file}:{i} is in no site: {line.strip()[:120]}")

    def cell(hits):
        return "not in this branch" if hits is None else ("-" if not hits else ", ".join(map(str, hits)))

    table = ["| # | file | the call | needs | main | G4 | G4c | G5 | case |", "|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        table.append(f"| {r['site']} | `{r['file'][len(SRC):]}` | {r['call']} | {r['needs']} | " + " | ".join(cell(r["lines"][n]) for n, _ in REFS) + f" | {r['case']} |")
    head = "Refs: " + ", ".join(f"{name} = `{ref}` at `{shas[name][:7]}`" for name, ref in REFS) + ". Made by `python3 results/disk-i/readers.py`; do not edit the table by hand."
    block = "<!-- lines:begin -->\n" + head + "\n\n" + "\n".join(table) + "\n<!-- lines:end -->"

    if problems:
        print("\n".join(problems))
    if "--check" in sys.argv:
        sys.exit(1 if problems else 0)
    doc = ROOT / "docs/disk/i-readers.md"
    text = doc.read_text()
    doc.write_text(re.sub(r"<!-- lines:begin -->.*<!-- lines:end -->", lambda _: block, text, flags=re.S))
    (ROOT / "results/disk-i/readers.json").write_text(json.dumps({"refs": shas, "sites": rows, "not_in_a_site": problems}, indent=1) + "\n")
    print(f"{len(rows)} sites, {len(problems)} problems")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
