VERDICT: FIX FIRST

# Review of gate 7 of the tight pack (notes in work, not the final page)

Read so far: the whole diff. Shown by a test that fails (`crates/core/tests/pack_review_gate7.rs`):

1. MUST FIX. `packs/ask.rs` `At::segment`: the packs of a segment are kept for the process by (segment id, delete
   number). Two copies of one store in one process share the pairs. A count of 3 gave 0, a list was empty, and a
   delete by a filter deleted nothing. Test `finding_a_store_and_its_copy_in_one_process`.
2. Answers that outlive the lane pass the limit of the account (forced). `finding_answers_of_the_lane_pass_the_limit`.
3. The kept packs of the segments fill the wide part for ever. `finding_the_kept_segments_fill_the_account`.
4. The work limit is of one condition, not of one call. `finding_the_work_limit_is_of_one_condition_not_of_one_call`.

5. The thread that asks the packs outlives a call that was refused by its live part: 67 MB read after the return.
   `finding_the_pack_thread_outlives_a_refused_call`.
6. A read-only open ignores `pack_scan_bytes`. `finding_a_read_only_open_ignores_the_work_limit`.

Found right so far: 58,725 pages against the control (two modes), 8 callers in three small accounts in both modes under
the counting allocator, 720 calls that fail on damaged frames. The five test files of the gate pass in both modes.

Still to do: the planted bugs, the final page.
