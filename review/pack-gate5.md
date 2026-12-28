VERDICT: IN WORK (the review is not at its end; this line is set at the end)

# Review of pack gate 5: the job and the publish

Branch `claude/pack-gate5` at `2aeb5440`, base `462126e2`. Linux, 4 CPUs, release build with `test-next-format`.
No product file is changed. The probe tests are in `review/pack-gate5-probes.patch`.

Run the probes:

```sh
git apply review/pack-gate5-probes.patch
cargo test --release -p magpiedb --features test-next-format --test pack_gate5_review -- --nocapture --test-threads=1
```

## The tests of the gate, as they are

All pass on `2aeb5440`: `pack_job` 28, `pack_job_check` 1, `pack_job_stops` 2, `pack_job_race` 1 (57 s).

## Findings

### F1. SHOULD: a store with enough quiet text is never packed

`crates/core/src/store/pack_job.rs:553` and `:705`. The rule of D-pack-5-13 keeps only the COUNT of the candidates.

Order of events:

1. Six old traces. Five had a write in the quiet time, one not.
2. Job A packs the one quiet trace: too little text. It keeps `(6, min_new)`.
3. The quiet time ends. All six are quiet, and together they have more than `min_new`.
4. Every later job: "the candidates are those of the last job". No pack, while the count is six.

Proof, probe `review_a_store_with_enough_quiet_text_is_never_packed`:

```
job A (t0 quiet, five written lately): Nothing("the candidates have 17277 bytes of new text, and a pack has at least 72596", ..)
job B0 (all six quiet, 127915 bytes of new text wait, least 72596): Nothing("the candidates are those of the last job, which had too little text for a pack", ..)
```

Who meets it: an import of old traces into a store, then no new trace that gets old. The count changes only when a
trace comes or goes. Line 562 counts the refused candidates too (`count = cands.len()` before the filter).

### F2. SHOULD: a job that does not publish leaves its segment in the index folder

`crates/core/src/store/pack_job.rs:586` to `:587` (the segment), `:337` to `:344` (`Leftovers` removes the pack file
and the spill only). The files go at the next commit of the store, or at the next open. A store with no write has
no commit.

Proof, probe `review_each_failed_job_leaves_its_segment_in_the_index_folder` (5 jobs that fail at step 6, no write):

```
before: 42 files, 150986 bytes
after failed job 0: 48 files, 160103 bytes; new: ["acf2..b0e6.fast", ".fieldnorm", ".idx", ".pos", ".store", ".term"]
after failed job 4: 72 files, 196571 bytes
```

The same for a job with too little text (probe `review_a_job_with_too_little_text_leaves_files`): 42 files before,
60 after 3 jobs. The thread starts a job every 60 s. A job that fails each time (a disk error, a check that fails)
adds one segment of facts each minute to a store with no traffic.

The task asks: "files of a job that failed are removed". For the folder `packs/` yes. For the span index no.

### F3. SHOULD: `Packer::recent` grows with every trace, for ever, when no job asks

`crates/core/src/store/publish.rs:225` puts the number of EVERY written trace into `recent`. Only `pack_watch`
empties it (`:274`).

- `pack_after: None`: no job, so no `pack_watch`. One entry for each trace that the process ever wrote.
- `pack_after: Some(30 days)` in a new store: `job` returns at "no trace is a candidate" (`pack_job.rs:550`) before
  it asks. The same.

Proof: the quoted lines. Not measured. An entry is a `u64` and an `Instant` in a `HashMap`.

This is also the answer to point 7 (feature on, no job run): the write path is not "the code of before". Each span
of each write pays one map insert (`store.rs:2960`).

### F4. SHOULD: the list of candidates holds every old document of the store

`crates/core/src/store/pack_job.rs:261` to `:275`. `found` gets one `(i64, DocAddress)` (16 bytes) for each live
document that is not packed and is before the cutoff, of the WHOLE store. The limit of 65,536 traces comes after
(`:306`).

A store of 500 million spans that turns `pack_after` on: 8 GB and more in the first job, and each minute again.
The stated bound (design 5.2: 512 MiB) has no part for it. Not measured: no machine here holds such a store.

The second part with no bound: `SEGMENT_HEAP` (`:46`, `:587`). A bare `SegmentWriter` does not end itself at its
budget; only the worker of `IndexWriter` asks `mem_usage` (`crates/tantivy/src/indexer/index_writer.rs:194`). The
job never asks. The facts of up to 524,288 rows stay in memory until `finalize`.

One number, probe of F7 (Linux, `VmRSS` and `VmHWM` of the test process, one run; not an allocator count): a job
that reads 524,000 spans of 10 bytes of text takes the resident memory from 401 MB to a peak of 573 MB. These
spans have almost no facts. Spans with attributes: not measured.

### F5. SHOULD: the job asks for free disk once, and then writes without a look

`crates/core/src/store/pack_job.rs:538` (the one question), `:633` (the spill gets every WHOLE text). D-pack-5-19
says so. The spill is the whole text, not the new text: with the ratio of the design (79 to 1) a pack of 64 MiB of
new text has a spill of about 5 GiB. Not measured.

Order of events: free disk is a little over the reserve; the job starts; its spill takes the volume under the
reserve; the writes of users are refused (`space.rs:140`) until the job ends.

### F6. LATER: `first` is wrong after a job that made `packs/` and did not publish

`crates/core/src/store/pack_job.rs:570` and `:715`. Job 1 makes the folder and ends with "too little text" (the
store folder is not flushed). Job 2 sees the folder: `first` is false, and the store folder is never flushed by the
job.

No lost data today: the swap commit flushes that folder (`crates/tantivy/src/indexer/segment_updater.rs:47`). It
is a detail of Tantivy, as the trap of 5.4. No test can see it: the stops are `abort`, not a loss of power.

### F7. SHOULD: old spans with little text are read by every job and never packed

`crates/core/src/pack/format.rs:34` (`MAX_PACK_ROWS` 524,288), `crates/core/src/store/pack_job.rs:630` (the pack is
full), `:703` (under `MIN_NEW`: no pack). Two rules of size that cannot both hold when a span has under 32 bytes
of new text on average: 524,288 rows come before 16 MiB.

Order of events: 540 old traces of 1,000 spans, 10 bytes of output each. The job (plan of the product, no quiet
time) reads 524 traces, the pack is full of rows, it has 5.24 MB of new text, and all is thrown away.

Proof, probe `review_spans_with_little_text_are_read_and_never_packed`:

```
job 0: Nothing("the candidates have 5240000 bytes of new text, and a pack has at least 16777216", ..) (it took 3.69s)
job 0: live documents that are not packed: 540000, packed: 0
job 1: Nothing("the candidates are those of the last job, which had too little text for a pack", ..) (it took 16.2ms)
```

Who meets it: plain OpenTelemetry spans have no input and no output. A store with many of them for each model
call never gets a pack. Job 1 shows the rule of D-pack-5-13 at work: it reads nothing while the count of
candidates is the same. In a store with traffic the count changes each minute, and each job reads all again.

## Checked, no fault found

Read in the code:

- A delete, a drop and a purge commit by themselves; a delete of one trace is in `pending`. So `pack_watch` sees
  each change that no commit holds (`store.rs:3359`, `delete.rs:406`, `store.rs:3995`).
- Each commit of the span index names the packs (`store.rs:4118`, `:4375`, `publish.rs:338`).
- The door: the test format is schema 15, a normal build is 14 (`span.rs:842`). A normal build refuses the folder.
- With the feature off: `Bulk::always` is false (`Fields::pk` is None), all other new code is behind the feature.
- A second job: `Ctx::one` lets one job run, and the writer answers `Busy` while a watch is not done.
- A close in the middle: `Store::stop` cancels the watch, the writer ends first, then the thread of the jobs. The
  race test and the probe of loads close stores while jobs run.

Run, each against a control store with the same writes and no pack (probes of the patch file, all pass):

| probe | what | result |
|---|---|---|
| `review_a_stop_between_the_two_commits_after_a_publish` | publish, then `abort` between the two commits of a commit (late span, replaced packed span, deleted packed trace), of a `delete_traces`, of a `drop_before` | every span once, same reads, the next job and a reopen too |
| `review_small_pages_over_a_store_with_packed_and_live_traces` | 5 rounds of traffic and 10 jobs; pages of 1, 3, 5 spans and 1, 2, 5 traces over the whole store, both orders, counts | same as the control |
| `review_a_load_with_groups_and_drops_next_to_the_thread_of_the_jobs` | 8 seeds: loads in about 170 groups each (every third one slow), a `drop_before`, a job every 2 ms; 489 publishes, 72 cancelled jobs | same reads at each round, no job failed, all packed at the end |
| `review_a_full_disk_in_the_job` | a volume of 6 MiB (tmpfs) with 160 KiB free, 12 jobs | each job fails with "No space left on device", `packs/` is empty, every span reads as written, a write and its commit pass |

Output of the full-disk probe (it shows F2 too: free space falls with each failed job, and the commit gives it back):

```
job 0: Failed("io: No space left on device (os error 28)"); free 163840; packs/: []; health Ok
job 11: Failed("io: No space left on device (os error 28)"); free 143360; packs/: []; health Ok
jobs true: a small write and its commit after that: Ok(()); free 98304; health Ok
```

Not tested here: a loss of power (every stop is `abort`), and the retention timer itself (the probe calls
`drop_before`).

The full-disk probe needs a small volume: `mount -t tmpfs -o size=6m tmpfs <folder>`, then
`MAGPIE_REVIEW_SMALL=<folder>`. Without the variable it does nothing.

## Planted bugs

In work.
