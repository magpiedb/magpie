"""Planted bugs of ANU-140 (the same load with less work): each one must make a named test fail, and the code without it
must pass. Works on a COPY of the repository that it may change:

    python3 results/anu140-less-work/plant/plant.py <folder of the copy> [name ...]

Writes one line of JSON per bug to stdout. A test that does not end in its time counts as a failure. CARGO_TARGET_DIR is
the caller's."""
import json, os, signal, subprocess, sys, time

T = "crates/tantivy/src/"
REPEATS, POSTINGS, POSITIONS = T + "postings/repeats.rs", T + "postings/serializer.rs", T + "positions/serializer.rs"
WRITER, PLUGIN, TABLE = T + "postings/postings_writer.rs", T + "index/inverted_index_plugin.rs", T + "postings/term_table.rs"
merge = lambda test: ["-p", "magpiedb-tantivy", "--test", "magpie_changes", "--", test]
packed = lambda test: ["-p", "magpiedb-tantivy", "--lib", "positions::serializer::tests::" + test]
core = lambda test: ["-p", "magpiedb", "--test", "repeats", "--", test]
WHOLE, DELETES, SORTED = "a_merge_of_whole_segments_writes_the_bytes_of_one_segment", "a_merge_with_some_deletes_has_the_documents_that_are_left", "a_sorted_segment_has_no_links"
READ = "texts_that_repeat_give_the_bytes_of_texts_that_are_read_in_full"
SAME = "the_index_has_the_bytes_of_one_that_read_every_text_in_full"

# name, what it breaks, file, the text (or a list), the text in its place (or a list), the test that must fail
PLANTS = [
    # the merge
    ("merge-base-counts-deleted", "a merge puts the documents after a segment with deletes at the ids of before the deletes", PLUGIN,
     "        next_base += reader.num_docs();", "        next_base += reader.max_doc();", merge(DELETES)),
    ("merge-takes-deleted", "a merge takes the list of a segment with deletes over as it is", PLUGIN,
     "if readers[segment_ord].alive_bitset().is_none() {", "if readers[segment_ord].alive_bitset().is_none() || true {", merge(DELETES)),
    ("merge-copies-in-a-block", "the packed blocks are copied also when the block before them is not full", POSITIONS,
     "        if self.block.is_empty() {\n            self.bit_widths", "        if self.block.len() < COMPRESSION_BLOCK_SIZE {\n            self.bit_widths", merge(WHOLE)),
    ("merge-drops-the-rest", "a merge takes the full blocks of a term only", POSITIONS,
     "        while !tail.is_empty() {", "        while !tail.is_empty() && bit_widths.is_empty() {", merge(WHOLE)),
    ("merge-wrong-average", "the best score of a block is made with another average length", POSTINGS,
     "            num_docs_in_segment,\n            self.avg_fieldnorm,", "            num_docs_in_segment,\n            self.avg_fieldnorm * 50.0,", merge(WHOLE)),
    ("merge-no-look-at-the-size", "a list of positions that is too short is no error", POSITIONS,
     "        if full_blocks > packed.len() || bit_widths.iter().any(|&bits| bits > 32) {", "        if false {", packed("a_damaged_list_is_an_error")),
    # the repeats
    ("cut-in-a-word", "a text is cut where the old text ended, in the middle of a word of the new one", REPEATS,
     "                at == text.len() || (text[at].is_ascii() && !text[at].is_ascii_alphanumeric())", "                at <= text.len()", core(SAME)),
    ("cut-before-a-letter-that-is-not-ascii", "the byte after a cut can be the start of any character", REPEATS,
     "(text[at].is_ascii() && !text[at].is_ascii_alphanumeric())", "(!text[at].is_ascii_alphanumeric())", core(SAME)),
    ("cut-between-two-words-of-one-place", "a text is cut between a word with the letter of an escape and the same word without it", REPEATS,
     "        if self.last.byte >= self.next && position >= self.last.position {", "        if self.last.byte >= self.next {", core(SAME)),
    ("mark-at-a-word-with-no-place", "the word at the end of a text that ends with a long word is a place to cut", REPEATS,
     "            0 => 0,\n            to => self.from.byte + to,", "            to => self.from.byte + to,", core(SAME)),
    ("hash-is-proof", "two texts with one hash for their start count as the same up to the shorter end", REPEATS,
     "            let len = common_start(text, &known.text);", "            let len = text.len().min(known.text.len());", core(SAME)),
    ("field-is-not-looked-at", "a text takes the words of a text of another field", REPEATS,
     ["        hasher.write_u64(before.unwrap_or(self.seed ^ u64::from(field)));", "if known.field != field || best"], ["        hasher.write_u64(before.unwrap_or(self.seed + u64::from(field) * 0));", "if best"], core(SAME)),
    ("one-position-too-many", "a document also takes the word right after the cut", REPEATS,
     "        let keep = positions.partition_point(|&position| position < cut);", "        let keep = positions.partition_point(|&position| position <= cut);", core(SAME)),
    ("list-taken-too-early", "the last child but one takes the list of the parent away from the last one", REPEATS,
     "        if *waiting == 0 {\n", "        if *waiting <= 1 {\n", core(SAME)),
    ("a-child-is-forgotten", "the children are looked at in the order of their ids, and the first that gets nothing ends it", REPEATS,
     "                children.sort_unstable_by_key(|&(doc, cut)| (Reverse(cut), doc));", "                children.sort_unstable_by_key(|&(doc, _)| doc);", core(SAME)),
    ("an-empty-rest-is-read", "the same text again: the empty rest goes to the tokenizer, which gives a word for an empty text", PLUGIN,
     "                                if rest.is_empty() {", "                                if rest.is_empty() && doc_id == 0 {", core(SAME)),
    ("words-are-not-counted", "the number of words of a field leaves out those that came with a link", WRITER,
     "postings_writer.total_num_tokens() + links.tokens;", "postings_writer.total_num_tokens();", core(SAME)),
    ("length-without-the-start", "the length of a text leaves out the words that came with a link", WRITER,
     "            (num_tokens, end_position) = (marks.from.tokens, marks.from.end_position);", "            end_position = marks.from.end_position;", merge(READ)),
    ("links-in-a-sorted-segment", "a segment that changes the order of its documents has links", PLUGIN,
     "        let keeps_order = settings.sort_by_field.is_none() && !settings.manual_doc_id_mapping;", "        let keeps_order = true;", merge(SORTED)),
    # the table of the terms
    ("the-last-batch-is-forgotten", "the words after the last full batch of a text are not written", WRITER,
     "        batch.look_ahead(&ctx.term_index);\n        batch.take(|term, hash, pos| self.subscribe_hashed(doc_id, pos, term, hash, ctx));\n", "", merge(READ)),
    ("keys-are-compared-in-part", "two terms of the same length with the same first 8 bytes and the same hash are one", TABLE,
     "eight(a, 0) == eight(b, 0) && eight(a, n - 8) == eight(b, n - 8)", "eight(a, 0) == eight(b, 0)", ["-p", "magpiedb-tantivy", "--lib", "postings::term_table::tests::short_keys_are_compared_in_full"]),
    ("the-table-grows-later", "the table grows when it is full by three quarters: another memory count ends a segment at another document", TABLE,
     "        if self.table.len() <= self.len * 2 {", "        if self.table.len() * 3 <= self.len * 4 {", ["-p", "magpiedb-tantivy", "--lib", "postings::term_table::tests::it_is_the_table_of_the_stacker"]),
    # the memory
    ("no-limit-for-the-texts", "every text is kept, whatever the memory", REPEATS,
     "            limit: (budget / PART_OF_BUDGET).min(MAX_LIMIT),", "            limit: usize::MAX,", core("the_texts_that_are_kept_have_a_limit")),
    ("no-limit-for-the-words", "a segment takes words from earlier texts without an end", REPEATS,
     "            max_inherited: budget as u64,", "            max_inherited: u64::MAX,", core("the_memory_of_a_segment_counts_the_texts")),
    ("texts-are-not-counted", "the memory of a segment leaves out the texts that it keeps", PLUGIN,
     "self.fieldnorms_writer.mem_usage() + self.repeats.mem_usage()", "self.fieldnorms_writer.mem_usage()", core("the_memory_of_a_segment_counts_the_texts")),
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
    wanted, bad, good = sys.argv[2:], 0, set()
    for name, what, file, old, new, test in PLANTS:
        if wanted and name not in wanted:
            continue
        with open(file) as f:
            text = f.read()
        changes, bad_text = list(zip([old], [new]) if isinstance(old, str) else zip(old, new)), text
        for a, b in changes:
            assert text.count(a) == 1, f"{name}: {text.count(a)} places in {file}"
            bad_text = bad_text.replace(a, b)
        if tuple(test) not in good:
            code, failed, out = run(test, 900)
            assert code == 0 and " 0 passed" not in out, f"{name}: the code without the bug fails, or the test is not there: {failed} {out[-2000:]}"
            good.add(tuple(test))
        try:
            with open(file, "w") as f:
                f.write(bad_text)
            built = subprocess.run(["cargo", "test", "--release", "--no-run", *[a for a in test if a != "--"][:4]], capture_output=True, text=True)
            t = time.time()
            code, failed, out = ("does not build", [], built.stderr) if built.returncode else run(test, 300)
        finally:
            with open(file, "w") as f:
                f.write(text)
        found = code == "timeout" or (code != "does not build" and failed != [])
        bad += not found
        print(json.dumps({"bug": name, "what": what, "file": file, "test": test[-1], "found": found, "exit": code, "failed": failed, "seconds": round(time.time() - t, 1)}), flush=True)
        if not found:
            print(out[-1500:], file=sys.stderr)
    sys.exit(bad > 0)


main()
