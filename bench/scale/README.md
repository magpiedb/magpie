# magpie-scale

Scale test for the Magpie store. Spans are generated in process (no big file on disk), and the true answers of
the 8 SPEC queries (plus Q9, Q10, Q11, and Q13, Q14, Q18, Q19, Q20, Q21a of SPEC) are computed while generating, so a run at
100 GB can still be checked.

Public reference points:
- Braintrust full-text benchmark: 3,925,153 spans of 25 KB (~98 GB), phrase search in 240 ms.
- Braintrust customer slice: 6.4 M spans of 45 KB.
- LangSmith customers: hundreds of millions of events per day, about 1,000-3,500 per second per customer.

## Run

```
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
cargo build --release -p magpie-scale
B=target/release/magpie-scale

$B gen-only --spans 1000000 --span-bytes 1000              # generator speed alone
$B run --spans 3925153 --span-bytes 25000 --name braintrust-25k --keep
$B run --spans 100000000 --span-bytes 1000 --name 100m-1k --keep
$B run --name braintrust-25k --spans 3925153 --span-bytes 25000 --query-only   # same flags + --seed as the ingest
$B run --spans 20000 --span-bytes 5000 --verify            # brute-force check of the generator truth (<= 200 MB raw)
$B pages --name 1m-1k --out /tmp/pages.json                # on a kept store: trace pages 1, 10, 100, 1000 from their cursors; previews
$B segments --name 1m-1k --out /tmp/segments.json          # on a kept store: how well its segments follow time
$B reopen --name 1m-1k --out /tmp/reopen.json              # on a kept store: the time to open it as its writer, then read-only
$B retention --name 1m-1k --keep-share 0.5 --out /tmp/retention.json   # on a kept store: drop the older half; CHANGES the store
$B delete --name 1m-1k --user user_0 --out /tmp/delete.json            # on a kept store: delete one user's traces, then purge; CHANGES the store
$B scores --name 1m-1k --scores 100000 --out /tmp/scores.json            # on a kept store: one score on each of the newest traces, then the sums of scores; CHANGES the store
```

`delete` opens a kept store (or `--store DIR`) as its writer, deletes every trace that has a span of `--user` with
`Store::delete_user` (ANU-38), closes and opens the store (a close waits for the merges that the merge rule started),
and then calls `Store::purge_deleted`. It reports, for each of the two steps: traces, spans and segments touched,
documents that merges wrote again, deleted documents left in the files, bytes, and the most memory the process held
(`phys_footprint`). `user_0` has the most traces of all users, at all times: a share of `users ^ -1/3` of the traces
(1% with the default `--users 1000000`; make the store with `--users 8000` for a user with 5%). It checks the store
after it (no span of the user, the saved sums, the summaries, no deleted document left) and exits with 1 if a check
fails. Counts and bytes do not depend on the machine; the times do (the result names the power source).

`scores` opens a kept store (or `--store DIR`) as its writer, writes one score named `quality` on each of the newest
`--scores` traces (ANU-45), commits, and runs six sums of scores with `Store::aggregate_scores`: per day; all scores
with percentiles; the 10 users with the most scores; per model; the traces that failed; a root attribute. Each
answer is checked against what the tool wrote (counts exactly, averages within 1e-9; per model against
`find_traces` with the same score and model), and the tool exits with 1 if a check fails. It reports the rows, the
documents each kind of sum reads, and the times of one cold and three warm runs. The store keeps the scores: run it
on a copy if the store is needed again.

`retention` opens a kept store (or `--store DIR`) as its writer and drops the oldest part of it with
`Store::drop_before` (ANU-37): the store's time range is cut at `--keep-share` (0.5: the older half goes). With
`--steps K` the cutoff moves there in K equal steps, one drop each; the data here covers 30 days, so `--keep-share 0.5
--steps 15` is one drop per day. After each step it closes the store, which waits for the merges that the drop
started, and opens it again. Per step it reports: spans and traces dropped, traces cut, span segments before, at the
commit and after the merges, segments that went as whole files, files and bytes freed, documents that merges wrote
again, dead span documents left, and two times (the drop call, the wait for merges). At the end it checks the store:
no span before the cutoff, the span count, the count from the saved sums, the span counts of all summaries, and the
number of trace ids among the spans against the number of summaries; exit code 1 if one is wrong. `--rewrite-dead`
runs the merge rule that the store does not use (write the segment that crosses the cutoff again when a third of it is
dead), to compare the two. The store is changed in place: on APFS, `cp -cR bench/scale/work/NAME bench/scale/work/COPY`
makes a copy that costs no disk, and `--name COPY` runs on it. It prints JSON and writes only to `--out`.

`reopen` opens a kept store (or `--store DIR`) as its writer with the default options, as a restarted server does,
and then read-only, each timed up to its span and trace counts; the close of the writer is timed apart. Compare the
counts with `truth` of the run. For a cold open, empty the OS cache before (Linux, as root: `sync; echo 3 >
/proc/sys/vm/drop_caches`). The result of `run` also has `peak_anon_mb`: the most memory the process held itself,
read every second by the watchdog (Linux `RssAnon`, macOS `phys_footprint`), without the pages of the store's
mapped files that `peak_rss_mb` (`getrusage`) counts on Linux.

`segments` opens a kept store (or `--store DIR`) read-only and reports how well its segments follow time: how many
segments cover one moment, how much of the data before a cutoff lies in whole segments, and how many segments a time
filter touches (counts, no times; FINDINGS F28).

`pages` opens a kept store read-only. It walks the trace list (pages of 50) once for the cursors and checks that no
trace comes twice, then fetches pages 1, 10, 100 and 1,000 from their cursors 15 times each (median; each must equal
the page of the walk). Then 20 span pages (the newest spans with COMMON) and 20 trace pages, each without previews,
with 200-character previews (spans not read before), and with previews again (doc store blocks cached); one row per
page is compared with the stored text. It prints JSON and writes only to `--out`, never to `results/` by default.

Flags (defaults): `--spans` 100000, `--span-bytes` 1000 (mean input+output per span), `--spans-per-trace` 12 (mean, 2..3K),
`--users` 1000000, `--store` bench/scale/work/NAME, `--name` SPANSxBYTES, `--threads` 8, `--cluster`, `--zstd-level` 9 and
`--block-bytes` 1048576 (how the stored spans are packed: `Options::compression`, `Options::docstore_block_bytes`; the defaults of the
core since F50: the scale results made before it have 3 and 16384), `--heap-mb` 1024,
`--commit-mb` 256, `--max-rss-gb` 6, `--min-free-disk-gb` 25, `--keep`, `--query-only`, `--out` results/scale-NAME.json,
`--interleave W` (W traces in flight, default 0), `--seed` 1, `--verify`, `--disk-factor` 1.5, `--conc-secs` 20, `--conc-threads` 8.
Run from the repo root. Exit code 1 if any check fails.

`run` also writes `commit_parts` (ANU-89): one row per commit of the load, with the names of the columns. Each column
is a part of the engine's timers (`magpiedb::testing::COMMIT_TIMES`: the steps of a commit on the writer thread, the
two `prepare_commit` and `commit` calls of Tantivy, the reader reloads, the merge rules and their reads of the folder)
as its change since the commit before, in ms (a count where its name says so); then the commit as the harness saw it
and the spans written. Every 100 commits the log has one such row.

The columns that say WHY a commit is slow (ANU-89 step 4): read a commit time next to the spans it holds ("spans applied"),
the merges of committed segments that ran when it began, with their bytes, and the disk reads and page faults of the
process and of the writer thread (`getrusage`, always on). The three "running" columns and "since the commit before" are
of the LAST store commit of the row, not a sum (a row can hold 2 or 3 store commits). The disk reads are 512-byte blocks
on Linux and read operations on macOS. The writer-thread columns are counted on Linux only: on macOS they are 0, not
"none". Merge and indexing threads read the disk too: their reads are in the process columns only.

## Data

Vocabulary of 50,000 synthetic words, Zipf-like. Needles (not in the vocabulary): RARE (~1 span in 100,000, at least ~40
planted), COMMON (~1 in 40), PHRASE `zqalpha zqbeta zqgamma` and its reversed DECOY (~1 in 30,000, at least ~30 planted).
Planting is calibrated so the rate counts spans that contain the needle, copies in later LLM inputs included. The truth
is read from the final text of every span. The result JSON has the real counts under `truth`.

Every span has a session (`sess_<trace number / 4>`: 4 traces in a row), a service, an environment (`prod` in 3 of 5
traces, else `staging` or `dev`) and 2 tags; model_generation spans have a cost (`in x 2.5e-6 + out x 1e-5` dollars).
The SPEC checks that this data can answer, with the SPEC rules (`FROM` = AGG_FROM, `TO` = the end of the window), are
computed on the side: the generator's random stream is the same as before (old truth fields equal, checked on
2026-11-29 with `gen-only` at 300,000 x 1,000 and 20,000 x 5,000 B), and `--verify` checks them by brute force too.
- Q13 sessions (no late errors here: errors are failed tool calls), Q14 duration percentiles, Q18 top 10 users by cost,
  Q19 per hour for `prod` model_generation spans (errors are always 0: model calls never fail in this data).
- Q20 (a filter tree, added 2026-11-30): traces that failed or cost `q20_cost_min` or more, and that have no span of the
  model `gpt-6-mini`; about a fifth of all traces. The cost limit follows the span size (1,000 nano-dollars for each
  byte of mean span size and each span of the mean trace), so the share is the same at 1 KB and at 25 KB spans.
  Q21a (a time series per model): spans and cost per hour and model over the last 7 days, about 1,000 rows.
- Magpie answers all six with one engine call each: Q13 `find_sessions`, Q14, Q18, Q19 and Q21a `aggregate_query`, Q20
  `find_traces`. Q12, Q15,
  Q16 are not run here: no substring needle, attributes or scores in this data (the store can answer Q12 since
  ANU-42; `bench/magpie` runs it). Q17 is not in `run`: the cursor walk is
  1,000 pages over every trace; `pages` above does that walk on a kept store, with its own checks.

## Safety

- Before start: free disk must be >= `--disk-factor` (1.5) x expected raw bytes + `--min-free-disk-gb`. Else exit, nothing written.
- A watchdog checks every 0.5 s. Free disk below the limit, RSS above `--max-rss-gb`, or Ctrl-C: delete the store, exit 3.
  (`--query-only` never deletes a store.)
- Bytes in flight between generator and writer: 128 MB. The store is deleted at the end unless `--keep`.
- A store dir that already exists and is not empty is refused.
