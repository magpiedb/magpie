VERDICT: GO ON
cf857b6892fe22c03dd97390daecfaba5a41426d (origin/pack/times-on-step; the diff origin/claude/pack-fixes-whole...origin/pack/times-on-step)

# Review of the format step and of the search changes of the tight pack (ANU-157)

Run of 2026-12-31, one Linux machine, 4 cores, as root. Made-up text only. No timed run. Only targeted tests.

**In short:** no MUST. I could not make the relink, the rewrite after a swap or the new search lose a span, give a wrong answer or leave a store that does not open. 14 SHOULD and 14 LATER, most of them missing tests and sentences of the pages.

**Before the release (not before the merge):** U1, U4, U6 and U7 (the pages say things that are not true or have no source), R2 (the check on a volume with no hard links), W1 (old text stays after a stop).

## Findings

Ids: R the relink (questions 1 and 2), W the rewrite after a swap (3), S the search (4), U the surface (5).

| id | kind | file:line | what happens | how I saw it |
|---|---|---|---|---|
| R1 | SHOULD | `docs-site/operations/upgrade.mdx:62` | The page says the old copy uses about as much disk as the store. After a relink it is the same files under a second name. Line 39 of the same page says so. | Read. `a_relink_gives_each_file_a_second_name_and_writes_no_segment` passes. |
| R2 | SHOULD | `crates/core/src/store/upgrade.rs:1852` (`check`), `:1471`; `upgrade.mdx:120` | `--check` asks the room of a relink and does not look if the volume makes hard links. On a volume with none it says "enough room", then the run refuses with `DISK_FULL ... must copy`. Nothing is changed. The page says only "1 MB". | Read. Not run on such a volume. |
| R3 | SHOULD | `crates/core/src/store/upgrade.rs:1510` | Planted: the new `meta.json` loses `index_settings`. No test fails. `sort_by_field` of a store made with `cluster_by_trace` is only in that file. The real code keeps the settings (read). | Planted bug 3. |
| R4 | SHOULD | `crates/core/tests/upgrade.rs:799` | The only test of "a purge removes the old copy" uses a rebuilt store. For a relinked store, where the old name and the live name are one file, no test of the branch asks it. | Planted bug 2. New test `a_purge_after_a_relink_leaves_no_name_of_the_deleted_text` fails on the plant, passes on the branch. |
| R5 | LATER | `store/upgrade.rs:947`, `store/delete.rs:301` | `old_copy_bytes` and `old_copy_bytes_removed` count the lengths of the old names. After a relink these bytes are shared: a finalize or a purge frees almost none. | Read. |
| R6 | LATER | no fixture | No test relinks a store of 0.4.0 made with `cluster_by_trace`. | Not run: no build of 0.4.0 here. |
| R7 | LATER | `store/upgrade.rs:519`, `:1505` | A store of 14 with no commit is refused: "open it for writing once". The new build cannot do that. The same words were there before this diff. | Read. |
| W1 | SHOULD | `crates/core/src/store/publish.rs:411-423` | The rewrite is tried once, in the process that made the swap. After a stop between the swap and the rewrite the store opens with every span and the pack. A quiet store then keeps the segment 20 of 30 dead, with 104,506 bytes of old text. The builder's report names this. | Test `a_stop_between_the_swap_and_the_rewrite_keeps_the_old_text` fails on the branch (run twice). |
| W2 | SHOULD | `crates/core/src/merge.rs:406`, `:415` | The same end with no stop: no room at that moment, or a merge of the rule that began before the swap holds the segment. Nothing asks again. | Read only. Not made to fail. |
| W3 | SHOULD | `crates/core/src/merge.rs:415` | No test has the room of the rewrite. Planted: the rewrite asks for no room. Every test that ran passes. | Planted bug 5. |
| W4 | LATER | `store/publish.rs:416` | No test of the branch has "only the segments of the job". | Planted bug 4. New test `a_segment_that_the_job_did_not_touch_is_not_written_again` catches it. |
| W5 | LATER | `merge.rs:415-419` | The bytes of the rewrite are not in `Shared::merging` until the rule is asked next. A small hole in the full-disk count. | Read. |
| W6 | LATER | `merge.rs:417`, `store.rs:4848` | A rewrite that ends with an error stays in `in_merge` in a quiet store. The writer keeps waking. No data is touched. | Read. Needs an I/O error. |
| W7 | LATER | `store/publish.rs:416` | A segment that the rule merged between step 4 and step 8 counts as touched. At most one more rewrite. | Read. |
| S1 | LATER | `crates/core/src/pack/search.rs:1291` | Planted: the end of a piece never takes its last words again (`last < from`). No test fails, also not mine with 40 seeds. By reading, the case cannot change an answer: a window starts `before` words left of its hit, and no part needs more words before the end of a piece. The branch can go, or needs a comment. | Planted bug 8. |
| S2 | LATER | 19 files of `crates/core/tests/pack_*.rs`, the first lines | The files say "Only in a build with the test format". They run in the normal build now (9 tests of `pack_store_search` ran with no feature). | Run. |
| U1 | SHOULD | `docs-site/operations/tight-pack.mdx:74`, `crates/server/openapi.json` (`jobsFailed`), `crates/server/src/api.rs:426` | The page says the log has the reason of a failed pack job. Nothing writes it to a log. `PackStatus::last_error` is set and read by no code of the server or the packages. | `grep last_error` (run by me too). |
| U2 | SHOULD | `crates/server/src/main.rs:836`, `:919`; `crates/core/src/store.rs:7198` | On a read-only server `--pack-scan-mb` and `--pack-after` are taken and do nothing. `--retention` is refused there. The 400 message still names the flag. | Read. Not run against a bucket. |
| U3 | SHOULD | `crates/core/src/store.rs:7447` | A store with no writer answers `rows`, `rowsLive`, `rowsDead` as 0 when it has packs. The page and openapi say "packed spans". | Read. |
| U4 | SHOULD | `tight-pack.mdx:13` | The page says the packs are in `traces/packs/`. A store that came from 0.4.0 keeps them in `traces/gen-0000000002/packs/`, also after finalize. | Read (`store.rs:6636`, `pack_job.rs:878`). |
| U5 | SHOULD | `bindings/node/test/store.test.mjs:165`, `bindings/python/tests/test_store.py:221` | The package tests pass when the binding drops the option. They have no status call to ask. | Read. Not planted. |
| U6 | SHOULD | `upgrade.mdx:62` | The same sentence as R1. | Read. |
| U7 | SHOULD | `tight-pack.mdx:15,29,39`; `CHANGELOG.md` | Three hidden marks NUMBER FROM THE MAIN SESSION are left. "Much less disk" and "slower" have no number and no source. F231 says no times and no sizes. | `grep`. |
| U8 | LATER | `tight-pack.mdx:33` | The quiet hour is counted by the process. After a restart a run with a write 5 minutes ago can be packed at the first look. A later write is still right. | Read. |
| U9 | LATER | `tight-pack.mdx:69` | The table of fields leaves out `rowsEmptied` and `lastPackMs`. | Read. |
| U10 | LATER | `crates/server/src/main.rs:73` | The help points to a README section that is not there. | `grep`. |
| U11 | LATER | `upgrade.mdx:120`, `tight-pack.mdx:105` | The pages do not say that a volume with no hard links needs room for copies. | Read. |
| U12 | LATER | `bindings/*/src/lib.rs` | `packAfterMs: 0` is taken by the packages. The server refuses `0d`. No page says what 0 means. | Read. |

## What held, by question

**1. The relink.**
- No file that both generations name is changed in place. The write log is copied, never linked.
- After 12 commits, an upsert, deletes, a drop and merges, the old copy is the fixture byte for byte (6 fixtures). An undo with `lose_writes` gives the store of 14 back.
- A purge removes the old copy first. After its Ok no file has two names, and no segment that held deleted text has a name. The page promises exactly this.
- The 10 tests of `upgrade_relink` pass here, with the kill at each of the 14 steps. A link that fails becomes a copy.
- Every read of `pk_pack` and `pk_row` goes through `packs::column` (17 places). No strict read is left.

**2. A segment of 14 as schema 15.** `column_opt` gives None for a missing column (`crates/tantivy/src/fastfield/readers.rs:118`). Run: merges of old with new segments, deletes and an upsert in old segments, a purge, packs of old documents, pieces on and off, and both test files with `--features pieces-off-default`.

**3. The rewrite after a swap.**
- A store with no pack: `merge.rs` differs from `main` by `dead_alone` alone (36 lines, checked by me), and its one caller is the pack publish. A test shows a segment 20 of 30 dead waits as on main.
- A second merge of a held segment is refused when it ends second (`segment_manager.rs:193`). Nothing is lost or doubled.
- 40 rounds of a purge against the rewrite, and 12 rounds of commits, replaces, deletes, a drop and a backup against a control store: every read the same.

**4. The search.**
- Anchor: I read `Anchor`, `left`, `right`, `State::feed` line by line and found no input that gives another answer.
- My property test `review/tests/anchor_property.rs` compares the rows of a search with a control that makes every word. 1,200 seeds: 360,000 questions, each with 4 bounds (normal, no room for sets, no room for states, both). No wrong row.
- The builder's `random_questions_have_the_count_of_the_control` with seeds 12..260: 54,560 questions, passes.
- The memory account: the start text has its own lease, is taken before it is read, and goes only when nobody holds it (`Arc::strong_count` under the lock of the slot). The holder of the lane always gets its bytes. Read only, no new test.
- The live rows: kept by segment id and delete number, in the table of one store. A switch of the folder opens the set from no set (`store.rs:6097`), so the table is new. Two planted bugs there are caught (6 and 7).

**5. The surface.** The flag parsing, the constants of the page (60 s, 1 h, 16 MiB, 30%, 2 GiB), the 11 keys of `packs` in openapi, the types of Node and Python, the nav entry and the CHANGELOG entry are right. `check-walls.py`: no wall.

## Planted bugs

10 bugs, one at a time, in scratch copies with their own target folders (all removed). The task allowed 8: I queued two more (9 and 10 below, numbered 6 and 7 in the findings) before I counted those of the helpers.

| # | where | bug | caught by |
|---|---|---|---|
| 1 | relink | the tail of the log is hard-linked, not copied | `each_release_fixture_is_upgraded_in_place` |
| 2 | relink | a purge keeps the old copy | `a_purge_removes_the_go_back_copy_and_says_so` (a rebuilt store) and the new test. Not by `upgrade_relink` or `fixtures_more`: R4 |
| 3 | relink | the new `meta.json` gets default `index_settings` | NOT CAUGHT: R3 |
| 4 | rewrite | every segment counts as touched (`>` is `>=`) | NOT CAUGHT by the branch's tests. Caught by the new test: W4 |
| 5 | rewrite | the rewrite asks for no room | NOT CAUGHT: W3 |
| 6 | search (live rows) | the kept live rows count deleted documents | `every_caller_gives_the_answer_of_the_control`, `a_delete_an_update_and_a_publish_next_to_a_reader` |
| 7 | search (live rows) | the kept table does not look at the delete number | `every_caller_gives_the_answer_of_the_control` |
| 8 | search (anchor) | the end of a piece never takes its last words again | NOT CAUGHT: S1 (by reading, no answer changes) |
| 9 | search (anchor) | `fits` has no rule for a word after a one-letter escape | the unit test `the_words_near_an_anchor_say_what_all_words_say`, my property test, `random_questions_have_the_count_of_the_control` |
| 10 | search (anchor) | the window starts one word too late on the left | the same three |

## Tests I wrote

All under `review/tests/`. Each runs as a copy in `crates/core/tests/` (the command is in its first lines).

| file | what | on the branch |
|---|---|---|
| `anchor_property.rs` | the rows of a search in a pack against a control, texts built for the edges of the anchors | passes, 1,200 seeds |
| `relink_life.rs` | the old copy after a life in the new generation; a purge after a relink | 2 pass |
| `q3_rewrite.rs` | the rewrite next to a purge, writes, a drop, a backup, a reader, a stop | 7 pass, 1 fails on purpose (W1) |

## What I did not look at

- S3: an upload, a sync or a reader between the relink and the finalize; an undo with a bucket. No MinIO here.
- A backup between the relink and the finalize was only read.
- A real volume with no hard links, a real full disk, a power cut, macOS, Windows.
- A store made by the released 0.4.0 binary (only the fixtures `v14-*`). The test format 16.
- The server command, the tenants, any run of a server or of a package.
- The memory account under load: no run with a small limit and many threads of my own. The branch's memory tests were not run by me.
- A thread that helps another pack (`ToLook`): read, no new test, no planted bug.
- A race of the rewrite with a merge of a large segment. Every race ran on small segments.
- `store/pack_job.rs:163` keeps counts of live rows by segment id and delete number, for the status of a writer. The diff does not change it. I did not test it over a switch.
- The whole suites. `mint validate` and `vale`.

## Notes on this run

- Questions 1 and 2, 3 and 5 were done by three helper sessions of the same reviewer. I read their tables, ran their tests again myself and checked U1, the diff of `merge.rs` against `main` and the relink code by reading.
- The first commit of this branch has the name of the repo owner as its author. That was my mistake (I took the name of the last commit). The later commits have the name of the tool's config.
