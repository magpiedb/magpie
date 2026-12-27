"""Six old planted bugs that still fit the code, for the measurement of scripts/plant.py: two of results/d322/plant.py
(the engine) and four of results/anu140-less-work/plant/plant.py (our Tantivy)."""
DELETE, T = "crates/core/src/store/delete.rs", "crates/tantivy/src/"
refused = lambda test: ["-p", "magpiedb", "--test", "refused_delete", "--", "--test-threads=2", test]
merge = lambda test: ["-p", "magpiedb-tantivy", "--test", "magpie_changes", "--", test]
repeats = ["-p", "magpiedb", "--test", "repeats", "--", "the_index_has_the_bytes_of_one_that_read_every_text_in_full"]
BUGS = [dict(zip(("bug", "what", "file", "old", "new", "test"), b)) for b in [
    ("check-at-the-call-skipped", "the queries of a delete are built and none is run", DELETE,
     "                let (spans, ts) = self.both();\n                self.joined(&spans, &ts, tf)?;", "                self.plan_filter(tf, &mut Vec::new())?;", refused("a_filter_refused_at_the_call_puts_nothing_in_the_log")),
    ("rule-for-a-filter-only", "a refused delete by user, session or id list fails the writer", DELETE,
     "            Err(why @ Error::InvalidQuery(_)) => {", "            Err(why @ Error::InvalidQuery(_)) if matches!(what, DeleteTraces::Filter(_)) => {", refused("a_delete_refused_at_its_turn_is_never_applied_by_a_later_open")),
    ("merge-base-counts-deleted", "a merge puts the documents after a segment with deletes at the ids of before the deletes", T + "index/inverted_index_plugin.rs",
     "        next_base += reader.num_docs();", "        next_base += reader.max_doc();", merge("a_merge_with_some_deletes_has_the_documents_that_are_left")),
    ("merge-wrong-average", "the best score of a block is made with another average length", T + "postings/serializer.rs",
     "            num_docs_in_segment,\n            self.avg_fieldnorm,", "            num_docs_in_segment,\n            self.avg_fieldnorm * 50.0,", merge("a_merge_of_whole_segments_writes_the_bytes_of_one_segment")),
    ("cut-in-a-word", "a text is cut in the middle of a word of the new one", T + "postings/repeats.rs",
     "                at == text.len() || (text[at].is_ascii() && !text[at].is_ascii_alphanumeric())", "                at <= text.len()", repeats),
    ("words-are-not-counted", "the number of words of a field leaves out those that came with a link", T + "postings/postings_writer.rs",
     "postings_writer.total_num_tokens() + links.tokens;", "postings_writer.total_num_tokens();", repeats),
]]
