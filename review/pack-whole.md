VERDICT: FIX FIRST
Reviewed commit: `f0359c07bb6725c88c4f0b7b31cd795be5bae9d5` (`origin/claude/pack-int5`; fetched again at the end: no new commit), against `origin/main` at `7f3e88ab`.

# Review of the whole tight pack branch (ANU-157)

One MUST (M1, feature on, a failing test). One place where a normal build does not do what main does and can delete files (W2). The rest is SHOULD and LATER.

## Findings

| id | kind | where | what happens | how I saw it |
|---|---|---|---|---|
| M1 | MUST | `crates/core/src/store.rs:6093` (`Follow::load`), `crates/core/src/packs.rs:511` (`Set::open` takes `had.kept`), `crates/core/src/packs/ask.rs:370` | Feature on. A read-only store that stays open over a switch of its folder gives a wrong text answer from the packs: count 24 for 27, one trace missing. A new open of the same folder is right. The table `kept` is by segment id and delete number; two writer lines from one commit have both equal (D62, the hard case of `tests/switch.rs`). | `review/tests/review_switch_packs.rs` fails at the reviewed commit (run by me too). No test of the branch holds a reader open over a switch with packs. |
| W1 | SHOULD | `crates/core/src/lib.rs:60,62,140` | The pack code is NOT behind the cargo feature. `mod pack`, `mod packs` (with `packs/ask.rs`, `packs/account.rs`) have no cfg: about 9,000 lines are in every build. `magpiedb::internals::pack::{check, format, read, search, util, write}` is public in a normal build. Only `store/pack_job.rs`, `publish.rs`, `pack_again.rs` are under cfg (`store.rs:56-61`). The gate is at run time: `Fields::pk` is None and no payload names a pack. | read; `grep` of every cfg line |
| W2 | SHOULD | `crates/s3/src/sync.rs:403`, `:438`; `crates/s3/src/packs.rs:33-40` | A normal build deletes files that main never touched. `ours()` lists `packs/` in every build, and `is_ours` / `in_work` have no `NEXT_FORMAT` test (`is_name` has one). A sweep of `fill` or `switch` removes in `packs/` every `<n>-<n>-<16 hex>.pack`, `pack-*.tmp`, `*.source.tmp`, `*.part`, `*.waits`, and a folder of such a name with `remove_dir_all`. A normal store has no `packs/`, so it needs a folder left by a test build or made by hand. | read; not run |
| W3 | SHOULD | `crates/server/openapi.json:8578-8602` | The public API page of a normal build has five fields of the purge answer (`packsMadeAgain` and four more). A normal server never sends them (`store/delete.rs:136-144`, under cfg). | diff, read |
| W4 | SHOULD | `crates/core/src/store.rs` `open_live` (the lines with `index.load_metas()`, `IndexDir::open(&path)`, `Set::open`), `Writer.pack_dir` | Every open of a writer in a normal build reads the span `meta.json` one more time and opens a second directory handle that the writer keeps. No change of an answer or a file found. It is new work on the open path of main. `bytes.txt` cannot see it. | read |
| W5 | SHOULD | `results/pack-int5/bytes.txt` | "writes the bytes of main" holds for ONE path only. See "How bytes.txt was measured". | read of `results/pack-gate3/bytes.sh`, `examples/pack-off-bytes.rs` |
| W6 | SHOULD | `crates/core/src/packs.rs:92-128`; `crates/core/src/store.rs` `mod testing`; `crates/server/src/main.rs:1105-1112` | New public names in a normal build: `Options::packs_for_a_test` (does nothing), `Store::pack_for_a_test` (an error), about 20 items of `testing` (`pack_rule`, `pack_memory`, `UPGRADE_UNPACK`, `BACKUP_READ`, `PURGE_WAITED` ..). A release server reads the variable `MAGPIE_TEST_PACK_EVERY` and ignores it. | read |
| W7 | SHOULD | `review/pack-int5.md:1` | The join report of the branch still says `JOIN IN WORK` and "the full test runs are in work". `review/pack-int4.md` is in no ref. So the branch itself does not say that its full runs passed. | `cat`, `git log --all` |
| W8 | SHOULD | `docs/PLAN.md`, `docs/FINDINGS.md`, `CHANGELOG.md` | 176 ids `D-pack-*` are cited; `docs/PLAN.md` has rows for 41. `agent-pack.md:3` says the decisions are in `docs/PLAN.md`. Stale rows: D-pack-3-16 ("a text condition does not find a packed span": gate 6b is built), D-pack-1 ("no store uses it"). `D-pack-3` (gate 1) and `D-pack-3-1` (gate 3) clash. `FINDINGS.md` has no F section for packs; D-pack-2-9 states measured numbers with no F. | `grep -o`, `comm` |
| W9 | SHOULD | `crates/core/Cargo.toml:19` | The crates.io package would hold the pack sources and `docs/pack-design.md`, `pack-join.md`, `pack-join-fixes.md` (the exclude has only `docs/agent-*.md` and `examples/`). | `cargo package --list -p magpiedb --allow-dirty --offline` |
| W10 | SHOULD | `crates/core/tests/pack*` (42 files, 4 support folders) | Helpers copied and changed: `struct Rng` 14 copies with 3 generators, `struct Dir` 13, `fn seeds` 12 (all differ), `fn words` 9 (7 bodies), `pack_files` 5 (all differ). `tests/shared/seeds.rs` is there and they do not use it. Three plant scripts are in `tests/` (`pack_lists_plant.py`, `pack_review_plant.py`, `pack_search_review_plant.py`), 17 more in `results/`. Files are named after reviews (`pack_fixes78.rs`, `pack_int4.rs`, `pack_gate8_review.rs`). | grep, a hash of each body |
| W11 | SHOULD | `pack-trial/` (26 files), `testdata/packs/make.py` | `pack-trial/` is not only scratch: `make.py` needs `pack-trial/writer.py` and `spec.py` to make the fixtures again. Remove it only together with a new home for the two. | grep |
| W12 | LATER | `crates/s3/src/sync.rs:688-692` | A normal build too: when the local pair of `meta.json` cannot be read, main took the old list as empty and swept first. The branch keeps every whole file until after the switch. The end is the same; it needs more free disk in that case, and `room()` does not count it. Needs a damaged `meta.json`. | read |
| W13 | LATER | `crates/core/src/lib.rs:521`, `packs/ask.rs:113` | In every build a Tantivy `InvalidArgument` whose text starts with `pack-scan-limit: ` becomes `Error::InvalidQuery`. Nothing in a normal build makes that text (every other `InvalidArgument` checked). | read |
| W14 | LATER | `results/pack-search/planted.json`, `results/pack-fixes-78`, `results/pack-gate6b` | Three older result files say bugs that no test caught (20 of 25, 22 of 24, 33 of 34). Not checked whether a later run closed them. | count |
| W15 | LATER | `crates/core/src/lib.rs:199`; `crates/core/docs/pack-design.md` section 13 | Words that are not true any more: "No store uses it yet" (the test format does); "73 files, 1.2 MB" (`du` says 1.4 MB). | read |

| W16 | SHOULD | `crates/s3/src/sync.rs:709` | With an old list that cannot be read, a file of the manifest that is in the folder but not whole must wait as `<name>.waits`. The code does it; no test without MinIO holds it. | planted bug S-P1: 21 of 21 pass |
| W17 | SHOULD | `crates/s3/src/sync.rs:652` | The last sweep of `fill` has no test without MinIO. `pack_a_catch_up_killed_at_each_step` (needs MinIO) compares `packs/`: read, not run. | planted bug S-P2: not caught here |
| W18 | SHOULD | `crates/s3/docs/agent-pack-bucket.md`, Report | It says 8 tests and "no test had both"; `packs_tests.rs` has 12. | `--list` |
| W19 | LATER | `crates/core/src/packs.rs:469` | `Set::none()` is one set for the process, with one `kept` and one `counts` for every store with no pack. `ask.rs:369` skips the table of an empty set, so nothing is shared today. | read |
| W20 | LATER | `crates/s3/src/writer.rs:1114` | When `names(cp)` fails in the commit hook, a waiter on that commit waits to its timeout. Main has the line; with packs `files()` has one more way to fail (a damaged list of packs). | read |

M1 in a few lines:

- It needs two writer lines on one folder: a takeover, or a folder that follows a bucket and is switched to another line. Main holds this case with a test of its own, so I count it as a real path, not a file made by hand. It is rare.
- It shows only when the deleted traces are the first or the last documents of a pack in the segment (`SegPack` keeps those two).
- Repair, not made: when the folder was switched, open the set with `Set::none()` as `had`.
- Not checked: whether the S3 reader (`Store::open_on`) carries `kept` over manifests of two lines too.
- It is in code that only the test format reaches. A normal build has no pack and is not touched by it.

## Why FIX FIRST

Three small things, in this order:

1. M1: one wrong answer with a failing test.
2. W2: a normal build deletes names in `packs/` that main never looked at. One `NEXT_FORMAT &&` in `ours` ends it.
3. W7: the branch does not say that its own full runs passed. I ran no whole suite, as told.

Nothing else found stops the merge with the feature off. W1 is a decision for the owner: the task says "behind the cargo feature", the code gates at run time.

## Question 1: what a normal build compiles, group by group

"Compiled" is nearly everything (W1). So the list is by what a normal build can REACH. Read, not run.

| group | same as main |
|---|---|
| `Options`: `pack_after`, `pack_scan_bytes` under cfg; no default changed; new `pub const PACK_SCAN_BYTES` | yes |
| `CommitInfo.packs`, `next_pack`: left out of the payload when empty or 0; only cfg code fills them | yes (same bytes) |
| the snapshot is (spans, traces, packs); `both()`, `all()`, `spans()`: the same mutex, taken once, one more Arc | yes |
| `open_live`: one more read of `meta.json`, a second directory handle, `Set::open` of an empty list | yes in effect (W4) |
| `Bulk::wrap_always(fields.pk.is_some())`, `delete_now` | yes (`pk` is None) |
| `Writer::rebuild`, `copy_document` / `put_facts`, `CopyColumns` | yes (same order of values) |
| `Follow::open`, `Follow::load`: `named_packs` reads the payload before the reload | yes |
| `CommitPoint::files`, `packs()`: adds the packs of the payload: none | yes |
| `disk_bytes`: adds `pack_bytes()` = 0, one more lock of the snapshot | yes |
| `open_carrying`, `prepare_carry`, `Carried`, `Fields::carried_doc`: only when the source names a pack | yes (not reached) |
| `purge_deleted`: `first_wait`, the count `PURGE_WAITED`; the order of steps is main's | yes |
| `delete.rs` `matching`, `joined`: `all()` and `At::new` | yes |
| `backup.rs`: the hook `BACKUP_READ`, `tell_flushed`; `packs/` is made only when the snapshot has a pack | yes |
| `store/upgrade.rs`: `Source::open`, `walk`, `part`, `build`, `verify`; `OLD_PACKS` false | yes |
| `span.rs`: the columns `pk_pack`, `pk_row` only inside `if next_format()`; the schema is main's | yes |
| `stored.rs` `Parts.has_text`; `piece_memory.rs` `Phase::Packs`, `PHASES` 9 | yes |
| `query.rs` `build` -> `build_parts` -> `build_live` (the body of main's `build`); `search` takes only `Built::Plain` | yes |
| previews, `get_trace`, `stored_texts`, `owners.rs` `Texts::packed`: None before any column read | yes |
| sort keys with a place: `(None, old key)`: the same order | yes |
| `export.rs` `export`: the snapshot is taken BEFORE the query is built (main: after) | yes (not visible to a caller) |
| `steps.rs`, `why.rs`, `contracts.rs`, `group.rs`, `score_agg.rs`, `session.rs`, `trace_numbers.rs`, `scan.rs` | yes (an empty set is passed on) |
| `lib.rs` `From<TantivyError>`: also `packs::limit_error` | yes (W13) |
| new public names: `internals::pack`, `packs_for_a_test`, `pack_for_a_test`, `testing::*` | behaviour yes, surface NO (W1, W6) |
| server `main.rs` `pack_tests` | yes (reads one variable, W6) |
| Node and Python `lib.rs`: `..d` after every named field | yes |
| S3 `FileAt::end`: left out when None | yes (same manifest bytes) |
| S3 `file_of_a_store`, `packs::is_name`: false with the feature off | yes |
| S3 `reader.rs` `S3File::read_bytes`; `writer.rs` upload | yes |
| S3 `sync.rs` `fill`, `switch` (`make_folders`, `flush_packs`), `has` | yes |
| S3 `sync.rs` `ours`, `sweep` | NO in one case (W2) |
| S3 `sync.rs` `switch`, the old list that cannot be read | NO in one case (W12) |
| `crates/server/openapi.json` | NO (W3) |

Not found in a normal build: a new thread, a new lock order, a folder `packs/`, a new field in a file or in JSON that is written.

### How bytes.txt was measured

- `results/pack-gate3/bytes.sh` builds `examples/pack-off-bytes.rs` in both trees. Base: `0f580131`. The file does not name the commit of the branch.
- One store: 336 spans, 4 commits, 3 replaces, 3 deletes of one trace, one indexing thread, `load_memory_bytes: Some(0)`.
- Compared: the segment files of the span index by SHA-256, both payloads, the names of all files, the text of three reads.
- The traces index: only the kind and the number of its files.
- Not covered: a load in groups, the timer commit, merges, purge, a drop by time, a delete by a filter, backup, restore, upgrade, a reader that follows, S3, the server, the bindings, the content of `wal/`, `.managed.json`, times, threads, open files.

## Question 4: not clean for a merge

W7 to W11, W14, W15 above. Also:

- `results/pack-*`: 53 files in 20 folders; 17 `plant.py`, `bytes.sh`, `counts.sh`, `before.patch` are scripts, and `results/pack-gate6b/l1-on-the-base.txt` is raw cargo output. No text of a real data set was found (names of the three real sets do not occur; 7 files opened hold counts and test names).
- No `TODO`, `FIXME`, `todo!`, `unimplemented!` in the pack code. Three new `allow(dead_code)`, each with a reason.
- `docs/agents/check-walls.py`: "128 pages, no new wall of text". `check-split.py` could not run here (a shallow clone).
- Every `uses:` is pinned. `Cargo.lock`: only `zstd` and `magpiedb-tantivy` as dev-dependencies of s3 and server.
- `docs/img/architecture.py` has no box for packs.

## Question 3

`review/tests/pack_whole.rs` (copy it to `crates/core/tests/`; the command is at its top) passes at the reviewed commit, with pieces on and off. One store next to a control: write, two packs, text filters (words, contains, not, by trace), a packed span replaced, a backup, delete, purge, every file unpacked and searched for the planted words, a reader that follows, the backup opened as a writer and purged by itself, close and open, a third pack, a drop by time, the files of `packs/` against the commit.

Answer to question 3: on the paths above I found no lost write, no deleted text after a purge that said Ok, and no store that does not open. One wrong answer: M1.

## Question 2: the joints

- (a) `Set`: each `Set::open` after no set makes its own `kept` and `counts`; `Set::apart` too. A store and its backup share nothing (my test opens and purges both). Over a switch of the folder `kept` goes on: M1.
- (b) `store/upgrade.rs`: read as a diff. Carried packs are hard links or flushed copies. `verify` compares the list of packs and the next id. `packs/` is part of the old copy (planted bug C-P4 is caught).
- (c) F230 with packs: a commit of packs that ends in an error fails the writer and sets `unsure`; old and new files stay, and no sweep runs. A drop fails the writer before `packs_gone`. The next open sweeps by what the disk says (`clean_packs`).
- (d) F228 with packs: the purge takes the turn of the pack work, ends the job, runs `round(EveryDead)`, then sweeps `packs/` by the snapshot. A pack that was not made again, or a name that cannot be removed, is an error of the purge.
- (e) the reader cache: blocks are by object key (writer id, `packs_`, the name with its 16 random digits), never by name alone. A pack made again is another object; its old blocks go at `show`/`keep` or at `close`.
- (f) `switch` with no old list: nothing whole goes before the switch; the last sweep removes all that the manifest does not name. No order found that leaves a pack named and missing, or a purged pack in place after Ok.

## Planted bugs (8, one at a time, in scratch copies, each taken out again)

| bug | patch | caught by |
|---|---|---|
| C-P1 | `store.rs` `drop_old`: `packs_gone` before the `?` of `commit_inner` | `a_drop_that_half_saved_loses_no_pack_that_is_named` (`pack_int5`) |
| C-P2 | `packs.rs` `Set::open`: takes the open file of `had` by id, not by the whole `Named` | 13 tests, among them `a_reader_over_a_purge_has_the_packs_of_its_commit` |
| C-P3 | `pack_again.rs` `purge_packs`: `Which::Rule` for `Which::EveryDead` | 10 tests, among them `the_planted_text_is_in_no_file_after_a_purge` |
| C-P4 | `upgrade.rs` `OldCopy`: `packs/` is not a part of the old copy | two tests of `pack_copies` |
| S-P1 | `sync.rs:709`: nothing waits when the old list is None | NOT CAUGHT (W16) |
| S-P2 | `sync.rs:652`: the last sweep of `fill` removed | NOT CAUGHT without MinIO (W17) |
| S-P3 | `sync.rs:732`: the final sweep keeps old files when the old list is None | `packs_tests::a_folder_whose_list_of_packs_cannot_be_read_loses_no_file_before_the_switch` |
| S-P4 | `reader.rs:426`: `keep(&newest, true)` to `false` | `reader::tests::the_cache_lets_go_of_open_files_while_a_copy_answers` |

## What ran

- `review/tests/pack_whole.rs`: 2 tests, pass. `review/tests/review_switch_packs.rs`: fails (M1).
- Unchanged branch, feature on: `pack_int5`, `pack_purge`, `pack_gate8_review`, `pack_int4`, `pack_copies`, `pack_fixes78` (50 tests, pass); 21 tests of `magpie-s3 --lib` (`packs_tests`, `reader::tests`) with `PACK_TESTS=require`, pass.
- No whole suite, no timed run.

## What I did not look at

- Nothing ran in a normal build (feature off). Question 1 is by reading only.
- No MinIO here: `crates/server/tests/s3` (the five `pack_` tests, `sync_killed_at_each_step`) did not run.
- `pack/write.rs`, `pack/check.rs`, `pack/search.rs`, `packs/ask.rs`, `packs/account.rs` were not read line by line. That a pack made again has no dead text rests on the existing tests and on my two.
- `pack_job.rs` before its publish; `prepare_carry`, `open_carrying`; the upgrade paths that unpack rows.
- The stop tests (`*_stops.rs`) and the race tests were not run. No kill of a process by me.
- The pack thread of the product (`Options::pack_after`) with the commit timer: not run by me.
- S3: `copy.rs`, `start.rs`, `row.rs`, `sink.rs`, `wal.rs`, `lifecycle.rs`; power loss; a pack over 10 MB in parts; an upgrade of a store with packs in a bucket.
- Node and Python: the two diffs were read; no test of them ran.
- Windows and macOS.
