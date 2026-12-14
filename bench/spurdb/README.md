# bench/spurdb: SpurDB 0.1.0 next to Magpie (ANU-137)

One machine, the same request bytes to both, every answer checked. The results of 2026-12-12 are in
`results/spurdb-2026-12-12/` (`TABLES.md`, `QUESTIONS.md` with the SQL), the text in `docs/FINDINGS.md` (F145).

SpurDB (https://github.com/onehouseinc/SpurDB, Apache 2.0): OTLP/HTTP in, Iceberg or Parquet files on a disk or in S3,
SQL over Arrow Flight SQL. We run their published wheel (`spurdb==0.1.0` from PyPI) and read their public docs to run
it well. No code of theirs is here.

| file | what it is |
|---|---|
| `loadgen/` | `spurload` (Rust): makes the requests ahead of time, computes the truth by brute force, sends (closed loop), and a server that does nothing (to test the sender) |
| `bench.py` | one step: a load, the questions, time until found, SIGKILL, system calls of one request |
| `report.py` | the tables from the result files: `report.py results/spurdb-2026-12-12`; with `sql` after it: each question, its SQL and its time |
| `disk-parts.py` | what takes the place in the stores: Magpie's files by kind, SpurDB's Parquet columns |
| `compact.py` | compaction of the SpurDB table with Apache Spark (what SpurDB's README says to use) |
| `magpie-threads.patch` | one changed line of Magpie for the rows "N indexing threads" (the server has no flag for it) |
| `profile.sh` | a `perf` profile of the load of Magpie |
| `aws.sh`, `user-data.sh`, `queue.sh`, `steps.sh`, `spot-loop.sh`, `steps/` | the machines and the steps that ran on them |

## The rules

- The server under test is alone in a systemd unit: 4 CPUs (`AllowedCPUs=0-3`; `c8` in the name: 0-7), 16 GiB with its
  page cache (`MemoryMax`), no swap. The sender and the query client run on CPUs 8-15.
- Requests: OTLP/HTTP protobuf, not compressed, 226 spans each: the mean of SpurDB's own benchmark (343,145 spans/s in
  1,517 requests/s, `docs/benchmarks.md` of SpurDB).
- Data: `swe` (`real-swe-smith`, 341,370 spans), `heavy` (`bench/gen.mjs heavy`), and `long`: `real-swe-smith` 12 times,
  each time with other trace ids, span ids and times by a seeded rule (head of `loadgen/src/main.rs`), over 7 days.
- The truth is computed from the spans that are sent, by brute force, and checked against the `truth.json` of the data
  set. A wrong answer is a FAIL and has no time.
- SpurDB returns texts as they were sent; the check is the sha256 of each text. The GenAI mapping of Magpie writes a
  JSON text as plain lines; there the check is the sha256, or else the same words. The rule of the words is written
  a second time in `loadgen/src/main.rs` (`words_sha`, `data_words_sha`): a change of the mapping's text (D675) changes it too.
- Cold: the server starts again and the page cache of the OS is empty before every run (S3: the read cache is empty too).
- SpurDB needs the right number of connections, for each data set and each number of CPUs: too many make it slower (503 answers).
  `report.py` takes the best number that was tried.
- No text of a data set is in a result file.

## Run it

```sh
bench/spurdb/aws.sh up                                  # bucket, role, security group, inputs
M=c bench/spurdb/aws.sh launch
M=c bench/spurdb/aws.sh wait-ssm
M=c bench/spurdb/steps.sh bench/spurdb/steps/c1.txt     # puts steps into the queue of the machine
M=c bench/spurdb/aws.sh ssm 'cat /mnt/nvme/out/steps.txt'
M=c bench/spurdb/aws.sh fetch                           # -> $NOTES/out-c/
bench/spurdb/aws.sh down                                # ALWAYS: deletes everything and writes the proof
```

On one machine without AWS: set `W`, `OUT`, `SPURLOAD`, `SPURDB`, `MAGPIE` (head of `bench.py`), make the pools with
`spurload prep` and `spurload truth`, then run `bench.py`. `LOCAL_TEST=1` runs with no cgroup (a try, not a result).
The script uses port 24500 to 24504 and stops when one is in use. SpurDB has no login: every port is bound to 127.0.0.1.
