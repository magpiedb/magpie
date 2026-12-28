#!/usr/bin/env python3
"""plants.py <branch>: puts one bug at a time into the code and runs the tests named for it. Each must FAIL with it, and
all of them must pass again when the bugs are out. A plant called "before" takes the change itself away."""
import subprocess
import sys

TT, CORE = "crates/tantivy/", "crates/core/"
TANTIVY = ["cargo", "test", "--release", "--locked", "-p", "magpiedb-tantivy"]
STORE = ["cargo", "test", "--release", "--locked", "-p", "magpiedb"]
TERM, READER, SRC = TT + "src/postings/term_table.rs", TT + "src/reader/mod.rs", CORE + "src/store.rs"

SMALL = (STORE + ["--test", "write_memory", "a_commit_of_one_span_makes_no_large_table"], "a_commit_of_one_span_makes_no_large_table")
ENDS = (TANTIVY + ["--test", "magpie_changes", "a_load_ends"], "a_load_ends_its_segments_where_tantivy_ends_them")
UNIT = (TANTIVY + ["--lib", "--", "term_table::"], "a_large_table_starts_small_and_counts_as_a_large_one")
EMPTY = (STORE + ["--test", "tenant_memory", "an_open_store"], "an_open_store_with_no_write_holds_little")
METAS = (STORE + ["--test", "commit_metas"], "a_small_commit_never_makes_the_schema_again")
ALONE = (TANTIVY + ["--lib", "--", "index::index_meta::"], "the_segments_alone_are_the_segments_of_the_whole_file")
QUIET = (STORE + ["--test", "tenant_memory", "a_store_with_little"], "a_store_with_little_traffic_holds_little_for_pieces_and_a_quiet_one_nothing")
RESTED = (STORE + ["--test", "quiet_pieces", "a_store_that_rested"], "a_store_that_rested_answers_like_one_that_did_not")
BY_HAND = (STORE + ["--test", "quiet_pieces", "a_commit_long_after"], "a_commit_long_after_the_last_write_does_not_keep_the_memory")
REST = (STORE + ["--test", "model", "model_rest"], "model_rest")
BIG = (STORE + ["--test", "quiet_pieces", "a_big_trace"], "a_big_trace_that_gets_a_span_after_a_rest_is_exact")
KILL = (STORE + ["--test", "quiet_pieces", "a_kill_right"], "a_kill_right_after_a_rest_loses_no_accepted_write")
# The call of `rest` that lets everything go, and the one with a write in no commit.
GOES = "            self.forget();\n            if much {"
WAITS = "        } else if last {\n"
RELOAD = (TANTIVY + ["--test", "magpie_changes", "a_reload_opens"], "a_reload_opens_only_what_is_new")
COST = (STORE + ["--test", "commit_cost"], "the_merge_rule_reads_no_folder_and_looks_only_at_new_segments")

PLANTS = {
    "term-table-start-small": [
        ("before: the table has all its slots at the start", [(TERM, "const FIRST_SLOTS: usize = 1 << 12;", "const FIRST_SLOTS: usize = 1 << 30;")], [SMALL]),
        ("mem_usage says the real size", [(TERM, "compute_table_memory_size(self.table.len().max(self.asked))", "compute_table_memory_size(self.table.len())")], [ENDS, UNIT]),
        ("a term is lost when the table grows", [(TERM, "into_iter().filter(|slot| !slot.entry.is_null())", "into_iter().skip(1).filter(|slot| !slot.entry.is_null())")], [ENDS, UNIT]),
    ],
    "writer-queue-memory": [
        ("before: room for four documents in each place", [
            (TT + "src/indexer/mod.rs", "type AddBatch<D> = Vec<AddOperation<D>>;", "type AddBatch<D> = smallvec::SmallVec<[AddOperation<D>; 4]>;"),
            (TT + "src/indexer/index_writer.rs", "batch(vec![AddOperation { opstamp, document }])", "batch(smallvec::smallvec![AddOperation { opstamp, document }])"),
        ], [EMPTY]),
        ("a queue of 100,000 places", [(TT + "src/indexer/index_writer.rs", "PIPELINE_MAX_SIZE_IN_DOCS: usize = 10_000;", "PIPELINE_MAX_SIZE_IN_DOCS: usize = 100_000;")], [EMPTY]),
    ],
    "meta-json-parsed-once": [
        ("before: the whole file is read for the list, and the rule is asked about an empty list", [
            (TT + "src/index/index.rs", "IndexMeta::deserialize_segments(json, &self.inventory)", "Ok(IndexMeta::deserialize(json, &self.inventory)?.segments)"),
            (TT + "src/indexer/segment_updater.rs", "if uncommitted_segments.is_empty() {", "if false {"),
        ], [METAS]),
        ("the whole file is read for the list", [(TT + "src/index/index.rs", "IndexMeta::deserialize_segments(json, &self.inventory)", "Ok(IndexMeta::deserialize(json, &self.inventory)?.segments)")], [METAS]),
        ("the rule is asked about an empty list", [(TT + "src/indexer/segment_updater.rs", "if uncommitted_segments.is_empty() {", "if false {")], [METAS]),
        ("the rule is not asked about an empty committed list (an ended merge keeps its room)", [(TT + "src/indexer/segment_updater.rs", "        let committed_merge_candidates = merge_policy", "        if committed_segments.is_empty() {\n            return;\n        }\n        let committed_merge_candidates = merge_policy")], [METAS]),
        ("the deletes of a segment are lost", [(TT + "src/index/index_meta.rs", "Ok(segments.into_iter().map(|s| s.track(inventory)).collect())", "Ok(segments.into_iter().map(|mut s| { s.deletes = None; s.track(inventory) }).collect())")], [ALONE]),
    ],
    "quiet-store-drops-facts": [
        ("before: only the tables go", [(SRC, "if last && !self.dirty {", "if false {")], [QUIET, RESTED]),
        ("a trace keeps a part of its facts", [(SRC, "            self.forget();\n            if much {", "            for c in self.cache.traces.values_mut().filter(|c| c.facts.big.is_none()) {\n                if let Some(x) = c.facts.slots.iter_mut().find(|x| x.is_some()) {\n                    *x = None;\n                    c.facts.len -= 1;\n                }\n            }\n            self.shared.cached.store(0, Relaxed);\n            if much {")], [RESTED]),
        ("the timer does not start again after a commit by hand", [(SRC, "if !self.dirty && (!self.cache.traces.is_empty() || !self.rows.is_empty()) {", "if false {")], [BY_HAND]),
        ("the rest forgets the next trace number too", [(SRC, GOES, GOES.replace("forget();", "forget();\n            self.next_num = 1;"))], [REST]),
        ("the rest forgets what the rows of the saved sums held", [(SRC, GOES, GOES.replace("self.forget();", "let rows = self.rows.keys().map(|k| (k.clone(), Totals::default())).collect();\n            self.forget();\n            self.rows = rows;"))], [REST]),
        ("the rest forgets the summary of the last commit, and the facts stay", [(SRC, GOES, GOES.replace("self.forget();", "self.cache.traces.values_mut().for_each(|c| c.facts.last = None);\n            self.shared.cached.store(0, Relaxed);"))], [REST]),
        ("the rest forgets the writes that are in no commit", [(SRC, WAITS, WAITS + "            self.pending.clear();\n            self.forget();\n")], [REST]),
        ("the facts of a trace come back from the index only up to 255 spans", [(SRC, "        testing::work(3, stored.values().map(Vec::len).sum());", "        testing::work(3, stored.values().map(Vec::len).sum());\n        stored.values_mut().for_each(|v| v.truncate(255));")], [BIG]),
        ("the rest tells the write log that every write is in a commit", [(SRC, WAITS, WAITS + "            let _ = self.wal.lock().unwrap().committed(self.applied_seq);\n")], [KILL]),
    ],
    "reader-reuse": [
        ("before: the writer store opens every segment again", [(SRC, "            self.reader.reload_changed()?;", "            self.reader.reload()?;"), (SRC, "        self.treader.reload_changed()?;", "        self.treader.reload()?;")], [COST]),
        ("new deletes of an open segment are not seen", [(READER, "open.get(&(segment.id(), segment.meta().delete_opstamp()))", "open.iter().find(|(k, _)| k.0 == segment.id()).map(|(_, r)| r)")], [RELOAD]),
        ("the readers of a merged segment are kept", [(READER, "        self.searcher.store(searcher);", "        std::mem::forget(open.to_vec());\n        self.searcher.store(searcher);")], [RELOAD]),
    ],
}


def run(command):
    p = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    return p.returncode, p.stdout


def main():
    bad = 0
    plants = PLANTS[sys.argv[1]]
    for title, edits, tests in plants:
        texts = {}
        for path, old, new in edits:
            text = open(path).read()
            texts.setdefault(path, text)
            if text.count(old) != 1:
                sys.exit(f"plants: {path} has {text.count(old)} places for: {title}")
            open(path, "w").write(text.replace(old, new))
        for command, name in tests:
            code, out = run(command)
            failed = f"{name} ... FAILED" in out
            lines = out.splitlines()
            at = next((i for i, line in enumerate(lines) if "panicked at" in line), None)
            why = [line[:200] for line in (lines[at + 1:at + 5] if at is not None else lines[-5:]) if line and "RUST_BACKTRACE" not in line]
            print(f"{'CAUGHT' if failed else 'NOT CAUGHT'}: {title}: {name}\n      " + "\n      ".join(why), flush=True)
            if not failed:
                bad += 1
                print("\n".join(out.splitlines()[-25:]))
        for path, text in texts.items():
            open(path, "w").write(text)
    for command, name in dict((t[1], t) for _, _, tests in plants for t in tests).values():
        code, out = run(command)
        ok = code == 0 and f"{name} ... ok" in out
        print(f"{'PASSES' if ok else 'FAILS'} with no plant: {name}", flush=True)
        if not ok:
            bad += 1
            print("\n".join(out.splitlines()[-40:]))
    sys.exit(bad > 0)


main()
