VERDICT: FIX FIRST

# Review of gate 9a (the copies of a store in crates/core)

Reviewed: `git diff origin/claude/pack-base3 origin/claude/pack-gate9a`, at `e71d4641`. No product code was changed.
One machine: a cloud container, 4 CPUs, Linux, as root. Made-up texts only. No timed run.

**In short.** One finding must be fixed first, and it is one line: a store that ever had a pack and has no live span
can never be upgraded. Every other test of part 2 held: no lost text, no wrong text, no purged text in a copy.

| promise | result |
|---|---|
| 1. A copy opens and gives every live text, and no purged text | held in every run |
| 2. A stop of an upgrade, an undo or a finalize loses nothing | held in every run |
| 3. `disk_bytes` and `CommitPoint::files` name exactly the files | held for every sound commit; see finding 5 |
| 4. A normal build writes the bytes of before | held |
| 5. Nothing else got worse | no: findings 1 and 2 (upgrades that are refused) |

## Findings

| # | class | what | where |
|---|---|---|---|
| 1 | MUST FIX | A store that had packs and has no live span cannot be upgraded | `store/upgrade.rs:1359` |
| 2 | SHOULD | Three copies of one span id: the upgrade is refused | `store/upgrade.rs:752` |
| 3 | SHOULD | A test of the gate fails by chance, 4 times of 100 | `tests/pack_copies.rs`, `an_upgrade_refuses_a_carried_span_that_names_another_row` |
| 4 | SHOULD | Seven planted bugs that matter are caught by no test | see "Planted bugs" |
| 5 | LATER | A payload that cannot be read gives "no packs" | `store.rs:5577` |
| 6 | LATER | Copies of packs: no stop, and `check` does not count their room | `store/upgrade.rs:1265`, `check` |
| 7 | LATER | The stop tests of undo and finalize have no hard links | `tests/pack_copies_stops.rs:283`, `:305` |

### 1. MUST FIX: a store that had packs and has no live span cannot be upgraded

- **What happens.** `verify` refuses the new generation, each time: "it names [] and the next id 2, and [] with 2
  were carried". The source is not changed, and no text is lost.
- **Why.** Line 1359 expects the next id 0 when the source has no span, because "a new generation with no span has no
  commit of spans". That is not so here: the new generation does have the commit, with the right next id.
- **Who meets it.** Any store that ever had a pack, then lost every span: by `drop_before` (what the retention calls)
  or by deletes. A tenant that is quiet for longer than its retention is such a store.
- **Why MUST FIX.** With `Upgrade::Auto` the open returns the error of the upgrade (`store.rs:6529`), so at the next
  format step such a store would not open. This last step is read from the code, not run: no step from a format with
  packs exists yet. The refusal itself was run with `rebuild_same`.
- **How to see it.** `r5_a_store_with_packs_and_no_live_span`: 8 of 8 cases with packs are refused (deleted or dropped,
  with and without a score, pieces on and off). The 8 cases that never had a pack pass. The random stores of `r3` met
  it by themselves: 3 of the first 300.
- **Proposal.** `let (want, next): (&[Named], u64) = (&source.carried, source.next_pack);`. Tried in a scratch tree:
  all 16 cases pass, the first new pack gets id 2, and 13 of the 14 tests of `pack_copies.rs` and both of
  `pack_copies_stops.rs` pass (the 14th was left out by the name filter). Take over the test.

### 2. SHOULD: three copies of one span id, and the upgrade is refused

- **What happens.** `verify` says that the new generation does not keep the first characters of every trace. The store
  stays the source. The refusal comes back at each try.
- **Why.** `part` finds the kept texts by the span id alone. The kept INPUT can come from one copy of the id and the
  kept OUTPUT from another. A carried copy then gets a pair of texts that no copy has, loses the tie with a live copy
  of the same facts, and the summary takes the other output.
- **The page is wrong here.** "Why the span id is enough" in `agent-pack-copies.md` looks at one text, not at the pair.
- **How to see it.** `r5_three_copies_of_one_span_id`: `write` three times with one id. The first has another start and
  an input only; the second and third have the same facts and other texts; the second is packed, the third is live.
- **How rare.** It needs three copies of one id, made with `write`. The 500 random stores did not meet it.
- **Proposal.** When a trace has more than one live copy of the span id, read the kept texts of its carried copies from
  their rows (the way of a source between its two commits).

### 3. SHOULD: a test of the gate fails by chance

- **What happens.** `an_upgrade_refuses_a_carried_span_that_names_another_row` failed 4 times of 100, alone, on the
  code with no change: "these files changed, came or went", with segment files of the source.
- **The cause.** The test hashes the folder while the store is still open, and `closed` closes it after. The close waits
  for merges, and a merge changes the segment files. The upgrade is not the cause.
- **Proposal.** Close both stores before the first `hashes`, and hash again before they open. Tried in a scratch tree:
  0 failures of 115.

### 4. SHOULD: bugs that no test catches

Planted bugs 2, 3 and 5 take a flush away, 4 takes the question for room away, 8 makes a check of `verify` half blind,
10 takes the read of the footer away, 12 lets a backup pass over a pack that it cannot open. The builder's page says already that the flushes have no test.

- **The flushes.** `testing::UPGRADE_FLUSHED` has the list of what an upgrade flushed: ask it for the copied packs and
  for `packs/`. The backup has no such list.
- **The room.** `testing::FREE_BYTES` just over the need, with `UPGRADE_NO_LINKS`.
- **The kept output.** Plant a wrong kept output with a switch, as `UPGRADE_CHANGE` 3 does for the row.
- **The footer.** A carried file of the right length with a damaged footer must stop the upgrade in `inspect`.

### 5. LATER: a payload that cannot be read gives "no packs"

- `CommitPoint::packs` returns an empty list for ANY payload that it cannot read (decision D-pack-9a-3). For a commit
  of a store that is damaged there, an uploader would get a list that lacks the packs, with no error.
- The backup should notice it: it opens the copy at the end, and that open reads the payload again. Read from the code,
  not run.
- **Proposal.** In a build with packs, an error. In a normal build, as now.

### 6. LATER: copies of packs, where no hard link works

- **No stop.** `carry_packs` copies with `io::copy` and never asks `progress.go_on()`. The text of
  `UpgradeProgress::stop` promises an end "within a moment"; a copy of many GB does not give it.
- **`check` says too little.** Its need has no pack in it, so it can say "enough room" where the run then refuses.
- **A pack that is not carried:** its rows become live spans, and the room for them is not asked. No build reaches it.
- All three are read from the code, not run.

### 7. LATER: the stop tests of the undo and the finalize have no hard links

`copy_folder` copies file by file, so the two names of a pack become two files before the undo or the finalize is
stopped. The case of a real user was not in the test. `r2` has it (`cp -a` keeps the links), and it holds.

## Part 1: the diff, question by question

| question | answer |
|---|---|
| A backup copies a file that is made again or removed meanwhile | No. All files are open before the first byte. A file that is gone at its open means a new read of `meta.json` |
| `meta.json` read twice with two answers | No. The bytes that were read are the bytes that are copied |
| A purge on one side changes the other side | No. A pack is never written in place: a new generation is a new name, and a removal takes one name |
| The undo after a new pack | The new folder goes with its packs. The old one has its own next id |
| An id used twice after an upgrade | No case seen. The next id goes over when no pack is carried too |
| The facts of a carried span | Export, searches, sums, scores and previews are those of the control |
| The pack thread in the build store | It never starts there (`commit_as`). It can start in the open that applies the tail, and that held |
| `disk_bytes` with files in work | Counts the named files only |

## Part 2: the runs

Tests: `review/pack-gate9a-tests.patch` (one new file, `crates/core/tests/review_9a.rs`). "On" is
`--features test-next-format`, "off" is `--features test-next-format,pieces-off-default`.
Findings 1 and 2 make two of its tests fail on this branch, and `r3` fails with some seeds: that is meant.

### (a) Backups next to work that never stops (`r1`): held

Four stores at once. Each has a writer, a publisher, rounds and purges on threads of their own, next to the backups.
Each copy is compared with a control at the write-log number of its report, on every read.

| | on | off |
|---|---|---|
| backups, all equal to the control | 300 | 300 |
| with packed spans | 255 | 247 |
| with a pack of a later generation | 212 | 212 |
| publishes made, cancelled or failed | 59, 76 | 63, 88 |
| rounds that changed a pack | 53 | 65 |
| purges | 87 | 97 |
| copies searched for texts purged before the backup began | 48 | 48 |

A first form of this test had 300 good backups and no pack in any of them: the work was too fast for a publish. It is
not counted. The test now fails when under a third of the copies have packs.

### (b) Kills at a random moment (`r2`): held

600 children, 300 in each mode. 403 were killed before their end; the others were done first. After each: the store
opens, every read is the control's, `packs/` has the named files only, and a second upgrade works.

| children: killed of started | on | off |
|---|---|---|
| upgrade | 78 of 120 | 89 of 120 |
| undo | 19 of 60 | 39 of 60 |
| finalize | 42 of 60 | 36 of 60 |
| a purge after an upgrade | 48 of 60 | 52 of 60 |

So 139 and 164 kills hit an upgrade, an undo or a finalize: not 300 in each mode.

### (c) Upgrade, purge on the new side, undo: held

- After the purge the text is in no file under the store folder (searched in every fifth run of the purge kills).
- The undo is refused then, in every run: the purge removes the old copy first. So "the old side opens" does not apply.
- With no purge, the undo gives the old side back, and it opens (every third run, and `r3`).

### (d) and (e): held

- **A link that fails for real:** `packs/` on another file system (a tmpfs mount). Both packs are copied, all reads hold.
- **A full disk in the copy of a pack:** a volume of 48 MB with room for half a pack. The error is `DISK_FULL`, no file
  of the source changed, the new folder is gone, and with room the upgrade works. A backup onto the full volume is
  refused and leaves nothing.

### Random stores (`r3`)

Random writes, copies with ties, replaces, deletes, drops by age, scores, publishes, rounds and purges. Then an
upgrade (links or copies, some packs not carried, many small commits), an undo or a finalize, and an upgrade again.

| mode | stores | refused | wrong reads | spans carried |
|---|---|---|---|---|
| on | 300 | 3, all finding 1 | 0 | 8,347 |
| off | 200 | 0 | 0 | 6,187 |

### The bytes of a normal build

- `results/pack-gate3/bytes.sh` against `origin/claude/pack-base3`: OK, pieces on and off, 27 segment files each.
- A second compare, of what the builder's page leaves out: one store, its backup and its upgrade in place, by both
  builds. The files of the span index, the payloads, the names and all answers are the same, pieces on and off.
- The files of the traces index are compared by name only: two runs of ONE build differ there.

## Planted bugs

Twelve, each alone, 8 of them caught by no test, none of them in the builder's list. Tests run: `pack_copies`, `pack_copies_stops`,
`pack_copies_race`, `upgrade`, `backup`. Not run: the model test.

| # | the bug | caught by |
|---|---|---|
| 1 | The upgrade moves a pack file (rename) in place of a link | 6 tests |
| 2 | The copy of a pack is not flushed | **no test** |
| 3 | The new `packs/` folder is not flushed | **no test** |
| 4 | The room for copies of packs is not asked | **no test** |
| 5 | The backup does not flush `packs/` of the copy | **no test** |
| 6 | The preview of the root span is not found | 8 tests |
| 7 | A carried span with no known kept text says that it is empty | **no test**; looks harmless |
| 8 | The check of the kept texts looks at the input alone | **no test** |
| 9 | A walk with a pack that is not carried runs on several threads | 1 test |
| 10 | The footer of a carried pack is not read before the upgrade | **no test** |
| 11 | The summary facts of a carried span say that it has no texts | 9 tests |
| 12 | A backup passes over a pack that it cannot open for another reason than "gone" | **no test** |

- **7** changed no answer in 60 random stores either. The text matters only between two commits of the build store.
- **12** needs an error of the system at the open. The open of the copy at the end should refuse it; not run.
- One run of 12 had a failing test: it was finding 3. A second run had none.

## Test counts

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`, without the tests of this review.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal | 1,156 | 2 | 63 |
| `--features pieces-off-default` | 1,156 | 2 | 63 |
| `--features test-next-format` | 1,289 | 2 | 63 |
| `--features test-next-format,pieces-off-default` | 1,289 | 2 | 63 |

- The 2 failures are the known ones for root in `tests/upgrade.rs`: `a_cleanup_that_fails_does_not_hide_the_cause`
  and `check_only_reads_and_every_command_removes_a_leftover`.
- Other work of this review ran next to these runs.

## What was not checked

- `crates/s3` (gate 9b), the server, the Node and Python packages with packs.
- A loss of power: every stop was a kill, so no flush was tested.
- macOS and any file system but the ext4 disk of the container and tmpfs.
- A store of a real size, times and memory. All stores were small.
- The hour rebuild with carried spans, and the read of a pack of an older schema number: no build wrote one.
- `Upgrade::Auto` from a format with packs: there is no such step yet.
- The planted bugs against the model test and the tests of the gates before.
