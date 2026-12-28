"""Planted bugs of ANU-131, the groups of a bulk load: each one must make a named test fail, and the code without it
must pass. Works on a COPY of the repository that it may change:

    python3 results/anu131-groups/plant/plant.py <folder of the copy> [name ...]

Writes one line of JSON per bug to stdout. A test that does not end in its time counts as a failure (a hang is one of
the bugs). CARGO_TARGET_DIR is the caller's."""
import json, os, signal, subprocess, sys, time

BULK, STORE, IMPORT, ORDERED = "crates/core/src/bulk.rs", "crates/core/src/store.rs", "crates/server/src/import.rs", "crates/server/src/import/ordered.rs"
EDGE, MERGE, ONE = "crates/core/src/edge.rs", "crates/core/src/merge.rs", "crates/core/src/one_span.rs"
core = lambda test: ["-p", "magpiedb", "--test", "bulk", "--", test]
memory = ["-p", "magpiedb", "--test", "load_memory", "--", "--include-ignored", "a_load_stays_in_its_memory"]
server = lambda test: ["-p", "magpie-server", "--test", "import", "--", test]
ordered = lambda test: ["-p", "magpie-server", "--lib", "import::ordered::tests::" + test]
ANSWERS = "a_store_with_groups_gives_the_answers_of_a_store_without"
ORDER = "a_delete_keeps_its_place_among_the_writes"

# name, what it breaks, file, the text, the text in its place, the test that must fail
PLANTS = [
    ("group-waits-for-a-full-heap", "the first try: a worker gives its place back only when a group filled its heap (the load stands still for ever)", BULK,
     "                let _ = done.send(built.unwrap_or_else(|_| Err(\"a worker of a load panicked\".into())));\n                give_back();\n                *running.0.lock().unwrap() -= slots;",
     "                let full = matches!(&built, Ok(Ok(s)) if s.len() > 1);\n                let _ = done.send(built.unwrap_or_else(|_| Err(\"a worker of a load panicked\".into())));\n                *running.0.lock().unwrap() -= slots * usize::from(full);",
     core("groups_that_do_not_fill_the_heap_of_a_worker")),
    ("delete-reaches-later-groups", "a delete also takes the documents of the groups that were written after it", BULK,
     ".is_some_and(|group| *group > self.groups)", ".is_some_and(|group| *group > self.groups && false)", core(ORDER)),
    ("delete-does-not-wait", "a delete does not wait for the groups before it", BULK,
     "        if self.queue.is_empty() {\n            return self.delete_now(w, query);", "        if true {\n            return self.delete_now(w, query);", core("a_delete_waits_for_the_groups_before_it_while_merges_run")),
    ("no-take-out", "an upsert leaves the version of the same span in the group that is collected", BULK,
     "            if same {\n                self.docs[i as usize] = None;\n            }", "", core(ORDER)),
    ("places-not-kept-up", "a span that comes after the first delete of its group is not found by the next one", BULK,
     "        if self.places.is_some() {", "        if false {", core(ORDER)),
    ("delete-trace-forgets-the-group", "the delete of a trace leaves its spans in the group that is collected", STORE,
     "let ids = waiting.into_iter().flat_map(|p| p.facts.iter()).map(|x| x.span_id.as_str());", "let ids = waiting.into_iter().flat_map(|p| p.facts.iter()).map(|x| x.span_id.as_str()).take(0);", core(ORDER)),
    ("commit-does-not-wait", "a commit of the spans does not wait for the groups: it names their number and not their segments", STORE,
     "            self.bulk.settle(&self.index)?;\n            let prepared", "            let prepared", core("a_hard_stop_in_the_middle_of_groups")),
    ("a-group-runs-between-the-two-commits", "a group of a load still writes its segment when the first half of the commit is out (D549)", STORE,
     "            self.bulk.settle(&self.index)?;\n            let prepared", "            let prepared", ["-p", "magpiedb", "--test", "backup", "--", "the_span_segments_of_a_commit_are_written_before_its_first_half"]),
    ("split-loses-a-document", "a document is lost where a worker ends a segment in the middle of a group", BULK,
     "            if w.mem_usage() >= heap {\n                break;", "            if w.mem_usage() >= heap {\n                docs.next();\n                break;", core("a_group_larger_than_the_heap_of_a_worker")),
    ("error-of-a-group-is-dropped", "a group that could not be written is no error", BULK,
     "Ok((n, built)) => (n, built.map_err(failed)?),", "Ok((n, built)) => (n, built.unwrap_or_default()),", core("a_group_that_fails_fails_the_store_and_loses_nothing")),
    ("merges-never-start", "the merges wait for ever after a load", STORE,
     "        self.hold_merges(false);\n        self.bulk.end();\n", "        self.bulk.end();\n", core("the_merges_of_a_load_start_after_it")),
    ("merges-during-the-load", "the merges do not wait for the end of a load", STORE,
     "                    self.hold_merges(true);\n", "", core("the_merges_of_a_load_start_after_it")),
    ("merges-with-the-last-commit", "the last commit of a load starts the merges, and the close waits for them", STORE,
     "        let ends = pause || self.bulk", "        self.hold_merges(false);\n        let ends = pause || self.bulk", core("a_small_last_commit_of_a_load_starts_no_merge")),
    ("small-commits-never-merge", "after a load, a store that goes on with small commits never merges", STORE,
     "        if self.holding && !self.bulk.on() {", "        if false && self.holding && !self.bulk.on() {", core("a_small_last_commit_of_a_load_starts_no_merge")),
    ("readers-stay-behind", "the readers of the store stay on the small segments after the merges", STORE,
     "            if now != reader.searcher()", "            if false && now != reader.searcher()", core("the_merges_of_a_load_start_after_it")),
    ("timer-waits-for-a-pause-only", "under writes that never pause, a load commits only at its limit of text", STORE,
     "Some((self.last_op + every).min(since + every.max(Duration::from_millis(l.max_wait_ms))))", "Some(self.last_op + every).filter(|_| since <= self.last_op)", core("the_timer_of_a_load_waits_for_a_pause_and_not_longer_than_its_limit")),
    ("no-commit-at-the-limit-of-text", "a load never commits by itself", STORE,
     "        reached(text, l.commit_text)\n", "        false\n", core("a_load_commits_after_a_limit_of_text")),
    ("no-limit-of-the-log", "a load with a write log commits by its text only: the open after a hard stop goes over the memory limit", STORE,
     "(self.opts.durability != Durability::None && reached(", "(false && reached(", memory),
    ("groups-for-small-commits", "a store with small commits makes groups too", BULK,
     "self.pool.is_none() && held >= l.start_bytes", "self.pool.is_none() && held >= l.start_bytes.min(0)", core("small_commits_make_no_group")),
    ("no-limit-of-memory", "a group ends by its text only, not by the memory of its documents", BULK,
     "        held_bytes: held.min(2 * GROUP_TEXT),", "        held_bytes: usize::MAX,", memory),
    ("no-wait-for-the-workers", "the writer thread gives groups to the workers without an end", BULK,
     "        while *running + slots > all {", "        while false {", core("groups_that_do_not_fill_the_heap_of_a_worker")),
    ("a-huge-text-counts-as-one-group", "a group of one huge text takes one slot of the budget, whatever it holds", BULK,
     "let slots = (held / one + usize::from(held % one >= one / 2)).clamp(1, all);", "let slots = 1.min(held / one + all);", memory),
    ("summaries-stay-in-parts", "the few segments that a load leaves are joined by the normal rule only, which waits for 8", MERGE,
     "cap }, count_dead, 2, !summaries)", "cap }, count_dead, MERGE_FACTOR, !summaries)", core("the_trace_summaries_of_a_load_become_one_segment")),
    ("no-join-in-a-busy-store", "a store that gets small commits without a pause never joins what a load left", STORE,
     "&& self.join_at.is_some_and(|t| Instant::now() >= t) {", "&& self.join_at.is_some_and(|_| false) {", core("a_store_that_is_never_calm_joins_a_load_too")),
    ("join-in-every-store", "a store that never had a load merges more than before after each open", STORE,
     "                join_due,\n                join_at: join_due.then(||", "                join_due: true,\n                join_at: Some(true).map(|_|", core("a_store_with_no_load_merges_as_before")),
    ("open-forgets-the-load", "a commit does not say that a load left its groups: the next open leaves them as they are", STORE,
     "let after_load = self.join_due ||", "let after_load = false &&", core("a_store_with_no_load_merges_as_before")),
    ("join-is-due-for-ever", "the commits say after the merges too that a load left its groups", STORE,
     "        (self.join_due, self.join_at) = (false, None);", "        self.join_at = None;", core("a_store_with_no_load_merges_as_before")),
    ("join-writes-a-big-segment-again", "after every open a big segment is written again for a few new spans", MERGE,
     "all >= 2 * docs().max().unwrap_or(0)", "all >= docs().max().unwrap_or(0)", ["-p", "magpiedb", "--lib", "merge::tests"]),
    ("edge-skips-the-last-hit", "the scan of the end of a time range passes over a block whose last span is at the start of the range", EDGE,
     "*last >= self.from && *first < self.to", "*last > self.from && *first < self.to", ["-p", "magpiedb", "--lib", "edge::tests"]),
    ("one-span-takes-a-neighbour", "the delete of one span also takes the span of another trace with the same span id", ONE,
     "            if of_trace == doc {\n                docs(&[doc]);", "            if of_trace == doc || of_trace == doc + 1 {\n                docs(&[doc]);", ["-p", "magpiedb", "--lib", "one_span"]),
    ("one-span-stops-early", "the delete of one span leaves a second copy of it", ONE,
     "                doc = span.advance();", "                doc = TERMINATED;", ["-p", "magpiedb", "--lib", "one_span"]),
    ("deletes-with-a-score-table", "the delete of a replaced span holds two prepared term queries again (2.1 KB)", STORE,
     "let key = || -> Box<dyn Query> { Box::new(OneSpan::new([self.fields.trace_id, self.fields.span_id], &trace_id, &fact.span_id)) };",
     "let key = || -> Box<dyn Query> { Box::new(BooleanQuery::intersection(vec![Box::new(TermQuery::new(Term::from_field_text(self.fields.trace_id, &trace_id), IndexRecordOption::Basic)), Box::new(TermQuery::new(Term::from_field_text(self.fields.span_id, &fact.span_id), IndexRecordOption::Basic))])) };", memory),
    ("import-in-another-order", "the results of two items of an import change places", ORDERED,
     "            for next in items {\n", "            let mut items = items.into_iter();\n            for next in std::iter::from_fn(|| items.next().map(|a| [items.next(), Some(a)])).flatten().flatten() {\n", ordered("the_results_come_in_order_and_the_memory_holds")),
    ("import-stands-still", "the item whose turn it is waits for the others, which wait for it", ORDERED,
     " || (s.turn == self.item && self.waiting.load(Relaxed) == 0));", " || s.held == 0);", ordered("the_results_come_in_order_and_the_memory_holds")),
    ("import-has-no-limit", "the threads of an import never wait for room", ORDERED,
     "        while !s.stop && !free(&s) {", "        while false && !s.stop && !free(&s) {", ordered("the_results_come_in_order_and_the_memory_holds")),
    ("import-cuts-the-load", "an import commits by its own count of bytes also while the store takes a bulk load", IMPORT,
     "if last || (commit && !loading(store)) {", "if last || commit {", server("a_bulk_load_gives_the_same_store")),
]


def run(args, limit):
    """The exit code of `cargo test --release ...`, or "timeout"; and the names of the tests that failed."""
    p = subprocess.Popen(["cargo", "test", "--release", *args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        out, _ = p.communicate(timeout=limit)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, _ = p.communicate()
        return "timeout", [], out
    failed = sorted({l.split()[1] for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")})
    return p.returncode, failed, out


def main():
    os.chdir(sys.argv[1])
    wanted, bad = sys.argv[2:], 0
    for name, what, file, old, new, test in PLANTS:
        if wanted and name not in wanted:
            continue
        with open(file) as f:
            text = f.read()
        assert text.count(old) == 1, f"{name}: {text.count(old)} places in {file}"
        built = subprocess.run(["cargo", "test", "--release", "--no-run", *[a for a in test if a != "--"][:4]], capture_output=True, text=True)
        assert built.returncode == 0, built.stderr[-2000:]
        good, failed, out = run(test, 900)
        assert good == 0, f"{name}: the code without the bug fails: {failed} {out[-2000:]}"
        try:
            with open(file, "w") as f:
                f.write(text.replace(old, new))
            built = subprocess.run(["cargo", "test", "--release", "--no-run", *[a for a in test if a != "--"][:4]], capture_output=True, text=True)
            t = time.time()
            code, failed, out = ("does not build", [], built.stderr) if built.returncode else run(test, 300)
        finally:
            with open(file, "w") as f:
                f.write(text)
        found = code == "timeout" or (code != "does not build" and failed != [])
        bad += not found
        print(json.dumps({"bug": name, "what": what, "file": file, "test": test[-1], "found": found, "exit": code, "failed": failed, "seconds": round(time.time() - t, 1)}), flush=True)
        if code == "does not build":
            print(out[-1500:], file=sys.stderr)
    sys.exit(bad > 0)


main()
