FIXES DONE 73d986a9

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
| U5, U12 | the package tests ask for `packAfterMs: 0` to be refused | `store.rs` `open_how` refuses `pack_after` 0. The refusal is of the engine, so a binding that drops the option fails the test | Node 338 pass, Python 38 pass. With the option dropped by hand in each binding: 1 fails in each |
| U4, R1, U6, U8, U9, U10, U11 | words only | `tight-pack.mdx`, `upgrade.mdx`, the help of `main.rs`, `reference.md` | `check-walls.py` OK |
| R5 | words only | the line of `--finalize`, `delete.mdx`, `openapi.json`, the types of the packages: the bytes were shared | |
| S2 | words only | the first lines of the pack test files, `publish.rs`, `pack_again.rs` | the whole suite |
| helpers | no change of a test | `pack_docs.rs` and `pack_store_search.rs` include the files that were copied from them; four functions of two purge tests are in `pack_purge_support/files.rs` | the same number of tests in each file |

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

## The whole runs

| run | pass | fail | why it failed |
|---|---|---|---|
| `magpiedb`, plain | 1,413 | 4 | 2 for root; `model_packs`, repaired in 73d986a9 and passed alone after it; `a_damaged_frame_gives_every_lease_back`, below |
| `magpiedb`, `pieces-off-default` | 1,415 | 2 | 2 for root |
| `upgrade*`, `fixtures*`, `pack*` with `test-next-format` | 356 | 3 | 2 for root; `a_damaged_frame_gives_every_lease_back` |
| `magpie-s3 --lib` | 110 | 0 | |
| `magpie-server`, without `the_flags_of_the_login_are_checked` | 543 | 0 | |
| Node, Python | 338, 38 | 0 | |

- **For root:** `a_cleanup_that_fails_does_not_hide_the_cause` and `check_only_reads_and_every_command_removes_a_leftover`. Both pass as user 65534 (run here).
- **`model_packs`:** it asked for `pack_after` 0, which an open refuses now. It asks for 1 ms. The plain suite was not run whole again after that one line.
- **`a_damaged_frame_gives_every_lease_back`** (`pack_lists_walks.rs`) is not from these repairs. On the base commit it failed in 7 of 12 runs, here in 5 of 12, on a busy machine. It asks for the held bytes right after the calls. In 6 runs on the base with a wait, the 856 bytes that were held went within 3 ms. So the test is too early, and nothing leaks there. I did not change the test.
- `cargo check --workspace --all-targets`: no error. `check-split.py` and `check-walls.py`: OK.

## Decisions to look at

- **An open refuses `pack_after` 0** (D-pack-fs-14). It is a rule of the engine, so it holds for Rust too. Seven tests ask for 1 ms now.
- **`upgrade --check` makes no file** (D-pack-fs-15), as its page says. So it knows a volume with no hard links by its kind only: FAT and exFAT. On another volume it says 'enough room if the volume makes hard links' and the number for copies, when less than that is free.
- **`lastError` can name a trace or a path** in `GET /v1/storage`. The answer is for the key of that store.
- **New public names in Rust:** `Options::on_pack_error`, `OnPackError`, `UpgradeCheck::need_bytes_with_copies`. The CHANGELOG has the field of `Options`.

## Not done, and why

- `mint validate` and `vale`: no internet for the first, no `vale` here.
- The log line was not seen from the real server program: its switch for quick pack jobs works on the S3 path only. The test runs the server library in a child process, with one store and with tenants.
- S3 with MinIO (not here), macOS, Windows, a real FAT volume, a real full disk, a power cut.
- The three marks NUMBER FROM THE MAIN SESSION are as they were. No size and no time was measured.

## For the backlog

- R6: a relink of a store that release 0.4.0 made with `cluster_by_trace`. The test of R3 sets a store of this build back to 14.
- R7: a store of 14 with no commit is told to 'open it for writing once', which this build cannot do.
- W5: the bytes of a rewrite are not in `Shared::merging` until the rule is asked next.
- W6: a rewrite that ends with an error stays in `in_merge` in a quiet store, and the writer keeps waking. The minute look does not start that segment again.
- W7: a segment that the rule merged between steps 4 and 8 of the swap counts as touched.
- S1: the branch `last < from` in `pack/search.rs` can go.
- `a_damaged_frame_gives_every_lease_back`: let it wait a moment for the helper threads.
- Helpers that are still copied: `struct Rng` (three kinds of numbers, so a change would change what a seed makes), `struct Dir` (another folder name in each file), `fn seeds` (another variable and range), `fn words` and `fn pack_files` where the bodies differ, and the small equal pairs in `pack_read_write.rs` with `pack_search.rs`, and `pack_again.rs` with `pack_pages_control.rs`.
