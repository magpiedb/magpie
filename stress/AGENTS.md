# stress: `magpie-stress`

Read the root `AGENTS.md` first. Commands: `docs/agents/commands.md` in the repo root, section "Stress".

```
stress/             crash, concurrency, updates, big spans, soak
```

## The crash test

- `magpie-stress crash --tag X` replaces the durability in the name of the result file: use `--tag x-disk` and `--tag x-os`.
- `magpie-stress crash` overwrites `results/stress-crash-os.json` and `-disk.json`: copy them to a name of your own, then `git checkout` the two files.
- The spans of the crash test have attributes and events (`with_json`: nested values, numbers at the ends of 64 bits, texts with escapes, the two reserved keys of `serde_json`), made from the ids of the span, so the child and the model of the parent make the same; `verify` compares every field of every span while the store has fewer than 6,000 traces, and of a sample of the traces above that (`verify(.., 3000)`: every second trace from 6,000 on, and so on); the runs of 20 kills stay far under 6,000. The tool is built with the feature `raw_value` of `serde_json` on (`stress/Cargo.toml`), as the server is. The result says how many spans had them (`spans_written_with`). Without them a change of JSON handling passed the crash test.
- `magpie-stress crash` checks its store with a word count (`marker`, one for each span of `span()`). A new long text of the stress tool must not hold that word (`long`), or the model fails at every position and the result looks like lost writes.
- `magpie-stress crash --rebuild N` (ANU-72 change 3a-2): the stores of the parent and of the children mark trace hours dirty (`testing::DIRTY`: 1 with every span, another number a seed; by the variable `STRESS_REBUILD`), so commits and replays rebuild hours. Two kills in three are kill points inside a rebuild: the child gets `STRESS_ABORT_REBUILD=<place>:<n>` and aborts by itself (`testing::ABORT_IN_REBUILD`: after the delete of a rebuild, or between two adds); a child that does not come to its place in 4 s is killed as always. A run of 9 kills or more fails when no child stopped at one of the two places. The counts in the result (`forced_rebuilds`) are of the stores that the PARENT opened after each kill (the replays), not of the children; with `--durability none` they are 0 (no replay: the spool is thrown away).
- `magpie-stress bigtrace-work --tag T --rebuild` is another run than `bigtrace-work --tag T`: one rebuild of one hour of 10,000 and 100,000 spans, counted (`a_trace_of_100000_spans_work_count`). Its `rebuild_commit_rough_ms` is one reading of a clock on a machine that is not kept quiet: never a result.
- Since ANU-72 change 3b-2 `bigtrace-work --rebuild` has three more cases of 100,000 spans with `Options::pieces` (pointers), with the rebuild's cache of pieces at 32 MB, 64 KB and 1 GB (`testing::REBUILD_CACHE`, set in the child), and checks the rules of 5.1 on the owner counts (`owners_in_the_rebuild`). `bigtrace-work` refuses `--pieces`; `bigtrace` takes it since gate 6 (below).
- `magpie-stress bigtrace` overwrites `results/stress-bigtrace.json` (tracked): copy it to a name of your own, then `git checkout` the file.
- Gate 6 (`bench/gate6`, docs/gate6/acceptance.md): `--workload plain|long-texts|repeated-history` picks the texts apart from `--pieces` (the engine option), so off and on write the same bytes. Without `--workload` an old command makes its old data (`long-texts` with `--pieces` for `crash`/`updates`/`soak`, `plain` otherwise). `bigtrace --pieces` is allowed (not with `long-texts`: a 240 MB span); its children get `--pieces` and the workload from the parent; with `repeated-history` and pieces a trace with no pointer fails the run. `--work-dir <new folder>` (the run makes it, refuses one that exists, deletes only it) and `--out <file>` (in place of `results/`) are for the parent commands; `bigtrace --sizes a,b --span-mb m` only for dry runs.
- `--pieces` is for `crash`, `updates`, `soak` and `bigtrace` (gate 3c, D245; bigtrace since gate 6): `soak` counts `marker`, one in each span with pieces too; `updates` leaves out its count of the word `result` with pieces (the long texts are made of `VOCAB`, which has it; the first run failed on it) and still compares every span (`verify`). Both write the writer's counts (`writer_counts`). `soak` always writes `results/stress-soak.json` (tracked; `updates` takes `--tag`): run it in a scratch copy of the checkout (`results/anu72-step3/counts-3c.sh` does).

## Memory readings

- The memory reading at the end of a `magpie-stress` run (`footprint_mb`) moved from 53 to 79 MB for the same run. Do not compare runs with it: the peak follows the pace of the run (merges).
