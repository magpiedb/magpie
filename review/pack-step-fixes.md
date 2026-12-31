FIXES IN WORK

# The repairs after the review of the format step (ANU-157)

The review: `origin/claude/review-pack-step`, `review/pack-step-review.md`. Base: `origin/pack/times-on-step`, 4a3f2a70. One Linux machine, 4 cores, as root. Made-up texts only. No timed run.

## The points

| point | the test that failed before, and how | the repair | the tests now |
|---|---|---|---|
| W1 | `pack_rewrite.rs` `after_a_stop_between_the_swap_and_the_rewrite_the_old_text_goes`: a segment stays 20 of 30 dead, with 104,506 bytes of old text | `store/publish.rs` `dead_text_look`: the writer thread looks once after the open of a store with packs | `pack_rewrite` 11 pass, `pack_dead_text` 2 pass |
| W2, no room | `a_rewrite_with_no_room_starts_when_there_is_room`: room is back, the segment stays 20 of 30 dead | `store/publish.rs` `write_dead_again`: while a segment waits, the writer looks again a minute later | the same |
| W2, held by a merge | `a_segment_that_a_merge_held_at_the_swap_is_written_again`: 35 dead documents, 13,455,817 bytes stay | the same; `with_packed_text` finds the new segment of the merge by what it holds, not by its id | the same |
| R2 | `upgrade_relink.rs` `check_says_the_room_of_the_copies`: `enough_room: true` with no hard links and no room for copies | `store/upgrade.rs` `check`: the room of the copies; `space.rs` `makes_no_links` | `upgrade_relink` 11 pass |
| R3 | no failure on the branch: the code was right. Fails with bug 3 planted | none. Test `a_relink_keeps_the_settings_of_a_store_that_is_clustered_by_trace` | `upgrade_relink_life` 3 pass |
| R4 | no failure on the branch. Fails with bug 2 planted | none. The reviewer's `relink_life.rs` is `upgrade_relink_life.rs` | the same |
| W3 | no failure on the branch. Fails with bug 5 planted | none. The no-room test of W2 | `pack_rewrite` |
| W4 | no failure on the branch. Fails with bug 4 planted | none. The reviewer's test, in `pack_rewrite.rs` | `pack_rewrite` |
| anchors | passes: 40 worlds of 300 questions, 18 s | none. `pack_anchor_property.rs`; `PACK_SEEDS=0..1200` for more | 1 pass |
| U1 | `crates/server/tests/pack_errors.rs`: the status has no `lastError` | `Options::on_pack_error`, `say.rs` `log_pack_errors` (one line a minute for one reason), `api.rs` `packs_json` | `pack_errors` 2 pass, `openapi` 7 pass |
| U2 | `cli.rs` `a_wrong_flag_gives_the_reason_and_a_hint`: `--pack-after` on a read-only server went on to the bucket (exit code 1, not 2) | `main.rs`: both flags are refused | `cli` 8 pass |
| U3 | words only | the page and `openapi.json`: a read-only server knows `count` and `bytes` only | `openapi` |
| U5, U12 | the package tests ask for `packAfterMs: 0` to be refused | `store.rs` `open_how` refuses `pack_after` 0. The refusal is of the engine, so a binding that drops the option fails the test | see below |
| U4, R1, U6, U8, U9, U10, U11 | words only | `tight-pack.mdx`, `upgrade.mdx`, the help of `main.rs`, `reference.md` | `check-walls.py` OK |
| R5 | words only | the line of `--finalize`, `delete.mdx`, `openapi.json`, the types of the packages: the bytes were shared | |
| S2 | words only | the first lines of the pack test files, `publish.rs`, `pack_again.rs` | |

## What the look costs at an open

- A store with no pack: nothing. `merge.rs` differs from `main` by `dead_alone` and its helper `over_the_line` alone. The test `a_store_with_no_pack_is_not_written_again` is kept.
- A store with packs and no segment over 30% dead: the list of the segments, on the writer thread, after the open returned.
- With a segment over 30% dead: also two columns of numbers (`trace_num`, `pk_row`), once. The first write after the open can wait for it. Not timed.

## Planted bugs

Each alone, in a scratch copy that is removed.

| bug | the test that fails |
|---|---|
| 2: a purge keeps the old copy | `a_purge_after_a_relink_leaves_no_name_of_the_deleted_text` |
| 3: the new `meta.json` has default `index_settings` | `a_relink_keeps_the_settings_of_a_store_that_is_clustered_by_trace` |
| 4: every segment counts as touched | `a_segment_that_the_job_did_not_touch_is_not_written_again` |
| 5: the rewrite asks for no room | `a_rewrite_with_no_room_starts_when_there_is_room` |
| mine: the look at an open takes every segment over the line | `an_open_leaves_the_segments_of_plain_deletes_to_the_rule` |
