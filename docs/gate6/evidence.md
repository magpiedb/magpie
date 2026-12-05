# Gate 6: the evidence

What a gate 6 verdict rests on, where each piece is, and what is known before the window. The rules are in `docs/gate6/acceptance.md`. Nothing in this file is a new measurement: the "before" column quotes the gate 6 design of 2026-12-04 (section 3), which cites `docs/FINDINGS.md` and the gate branches; those numbers are older, mostly from busy machines and older schemas, and are scheduling hints, not results.

## 1. The packet of one window

A window is one work folder (`G6_RUN`, outside the checkout). Everything of a verdict is in it:

| File | What | Private? |
|---|---|---|
| `manifest.json` + `manifest.json.sha256` | the frozen plan: every exact command, the protocol (acceptance or diagnostic), the sha256 of the binaries, inputs, case files, rules and every script the window runs; git commit, tools, host | no (paths and hashes) |
| `private/cases-<profile>.json` | the query strings and ids of each data set | **yes**: never copied out |
| `oracles/{kinds,reads,walk}-<profile>.json`, `oracles/verify.json` | the answers of the off store (sha256 of rows and cursors, counts, the export digest, every page of every case), checked against the truth where it exists; the on store's comparison | no (hashes and counts; the case ids only) |
| `trials/<pair>/a<N>/<side>/` | every step's stdout, stderr and `/usr/bin/time` record (also the import's timer logs in `import-logs/`), the result files the commands wrote; `stores/` only until the pair ends (kept loads of B: until `run.py cleanup`) | the stdout/stderr of `real-*` steps may quote data: they stay here |
| `results/<pair>/a<N>/<side>/` | copies of the result files of the attempt (JSON, `hours.out`) | no |
| `checkpoints/<pair>/a<N>.json`, `checkpoints/<pair>.json` | the record of each attempt (both sides' steps, exit codes, wall time, peak footprint, max RSS, what the machine monitor saw, the problems, the source attempt, the sha256 of every result file) and the pointer to the last complete attempt (with the record's sha256) | no |
| `checkpoints/sentinel.json`, `checkpoints/override.json` | the sentinel decision; a measure after a sentinel loss | no |
| `extensions/NNN.json`, `extensions/log.txt` | rounds added to OPEN rows, append-only, each with its sha256 | no |
| `logs/preflight-*.json`, `logs/machine-stop-*.json`, `logs/run.log` | each pre-flight record (power, disk, load, other processes, memory pressure, thermal), a stop for a busy machine, the order of events | no |
| `report.md`, `report.md.json` | `run.py report`: every rule with its rounds, verdict and evidence folder, every other row, the blocked rows, every pair and its attempt | no |

To publish a result: copy `manifest.json` (+ `.sha256`), `checkpoints/`, `results/` and the report into `results/gate6-<date>/`, after a check by hand that no file holds text of a real data set (root `AGENTS.md`). Never copy `private/` or the `.out`/`.err` files of `real-*` steps.

## 2. Status per rule before the window

"Before" = what the design says the older evidence shows. OPEN = no valid current number.

| Rule | Before (design 3) | Status | What must happen first |
|---|---|---|---|
| G6-CORRECT | Gate 4 reported equal answers on six sets with capped walks; full history not completed; a refused-delete/reopen issue named on gate 5 (D322) | prerequisite | integrate D322 and the gates; full parity outside quiet time (`verify`) |
| G6-WILDCHAT-LOAD | no current number | OPEN | none (measured in B) |
| G6-LOAD-PEAK | older RSS ratios on small, heavy, LMCache under 1.25; not current, not `phys_footprint` | OPEN | W admission (design step 2) |
| G6-WORD | older word ratios 1.73 to 3.89 on six sets (gate 4 branch) | likely FAIL | a no-key word path (design: "gate 4e" if quiet timing confirms) |
| G6-KIND3 | older multiword `contains` 15 to 747; long phrase over a cut on SWE 5.56 | likely FAIL | gate 5 fast multiword paths; gate 4c remedies |
| G6-TRACE-PHRASE | older 2.02 (SWE) and 1.56 (LMCache-new) | likely FAIL | gate 4c part 2 |
| G6-USER-PHRASE | older 4.30 (SWE) | likely FAIL | gate 4c part 2 |
| G6-DEPTH | not measured at 10 M with the current layout | OPEN | none (measured in H) |
| G6-BYTES | older byte results predate the current schema | recheck | none (measured in B) |
| G6-3D-WHOLE | 0% before (count passed) | recheck | byte-cache changes need a new count |
| G6-3D-TIME | no usable quiet seconds | OPEN | none (measured in G) |
| G6-GETSPAN | not measured | OPEN | none (measured in D) |
| G6-BUDGET | no allocator ledger | BLOCKED | design steps 1-4 |
| G6-LOST-SHARING | restart: measurable now; small cache and over-cache trace: no option | partly BLOCKED | the writer cache byte limit (design step 2) |
| G6-SCAN | multiword kinds scan by design today | measured | gate 5 |
| G6-COVERAGE | 6 rows blocked (acceptance 3) | BLOCKED | their blockers |

The likely failures are inferences of the design from older evidence, not verdicts. The sentinel (row A) exists to see them quickly before a long window: if they persist, stop and fix, then book the window.

## 3. Harness evidence

The harness is proved with tests, planted bugs and dry runs (untimed, tiny inputs, a busy machine). A dry run proves that every command runs, every check reads its files and the report renders; it proves no time. Every heavy command ran inside `~/magpie-work-notes/slot.sh`; logs and exit codes: `~/magpie-work-notes/2026-12-05/g6h/status3.txt`.

- `python3 -I bench/gate6/test_run.py`: 80 tests, exit 0. Path safety; the machine before a step (fake process lists for builds, tests, benchmarks, data tools, the wrapper, Docker, a process over 30% CPU, an agent session that runs a job; a real process named `cargo`; ps that fails; battery, disk, load; `stage_start` and `preflight` exit 4), around and during a step (looks before, during and after, also of a step shorter than the interval; a process started during the step, fake and real; many busy processes do not hide it in the record; the findings invalidate the pair); the heavy-job slots (all held, a live or a dead holder refuses and is left alone, a slot that appears during the start, a slot lost or made during the window, only its own released, a window without slots or with a long interval is diagnostic); step supervision; attempts and resume (an interruption between sides, an interruption before the pointer, a stale reader after its source changed, a complete pair not run again, a changed result file or record invalid, only stores deleted); frozen scripts, cases and inputs (a same-size same-time change is caught by the full hash); the report reads the manifest's rules, refuses a changed manifest unless `--diagnostic`; every concurrent call checked; the digest of a measured load and of each reimport pass; off/on parity after a refresh; the sentinel decision and `measure` without it, a saved PASS over changed evidence not trusted; the protocol and the diagnostic labels; `extend` (only an OPEN row, rounds and order continue, append-only); a failed pair makes its data set's rules INVALID, absolute G rules too; a harness or input change between sides; an input changed during a stage; `verify` checks the inputs first; the aggregate kind asks for sums; every session family checked and covered by its own cases; a failed import keeps its timer logs; every required kind a row or BLOCKED; the kinds of the runner are the kinds of the case generator; the plan (every stage, alternation, one switch, paths, a logical check of every measured store, readers bound to their source, no Q1-Q8 without truth and its blocked row).
- `python3 -I bench/gate6/planted.py`: 64 planted bugs of `run.py` and `bench/import/run.sh`, 64 caught (each makes `test_run.py` fail): the 13 of the first round, 31 for the review of a028a3a and 20 for its re-check (listed in the file by finding).
- `cargo build --release -p magpie-stress -p magpie-scale -p magpie-bench -p magpie-server`: exit 0, no warning. `cargo test --release` of the same four, `--bins`: exit 0 (`magpie-bench`: 15 passed). `cargo check --workspace --all-targets`: exit 0. `python3 docs/agents/check-split.py`: exit 0.
- `~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh <bin>` on copies of `dev` under the seven names (the full-history copy without a truth, as on disk), 2 rounds: `prepare` (cases of every kind but the 4 session kinds, which `dev` cannot have; every phrase "over a cut" crosses 1 cut, "over two cuts" 2), `verify` 7 of 7 (Q1-Q8 where a truth exists; every page of every case walked, 62 cases on `real-wildchat`, rows equal to the count), `sentinel` (on the busy machine it found losses and exited 5, as designed), `measure --after-sentinel-loss` (99 of 99 pairs complete and valid, exit 0), `report` (DRY and DIAGNOSTIC on top, NOT PASS: the run is dry and 6 rows are blocked). In it: 12 concurrent-call records of a reader pair with 30 calls, all checked; the export digest of every measured load and of both reimport passes equal to the oracle; per side and round 45 synthetic session answers (word 18, phrase 2-6 9, phrase 10-20 9, contains 9; every phrase over at least 1 cut) equal to the brute force of the model; 226 timed steps watched before, during and after, all 226 recorded the busy machine (other helpers' builds; 144 of them a new process during the step), which a dry run records and does not enforce. Run of 2026-12-05 11:05-11:43 IST on the tree of this commit, logs `~/magpie-work-notes/2026-12-05/g6h/*5.*`.

What the dry runs and the reviews found and fixed (each seen failing first):

1. First dry run: `g6-readers` looked its answers up with the state in front of the oracle key (`fresh_open/word-0/count`): every reader call failed with NOT_IN_ORACLE. Fixed.
2. First dry run: the group cleanup deleted the result files: 101 of 101 pairs completed, most rules said NOT RUN. Fixed (results kept per attempt).
3. `real-swe-smith-full-history` has no `truth.json`: its Q1-Q8 row is BLOCKED (G6-D13).
4. Second dry run: the report took the rounds of another row by a prefix of pair ids (`D-real-swe-smith-` took `D-real-swe-smith-full-history-r1`). Fixed: exact `<stem>r<N>`.
5. The note of G6-BUDGET came from a position in a list; it showed another row's blocker. Fixed: by name.
6. The review of a028a3a (Codex, 2026-12-05; report `~/magpie-work-notes/2026-12-05/review-g6-harness.md`): 6 high, 3 medium. Each is fixed with tests and planted bugs (the commit message and the report of this change name them one by one): concurrent answers checked (1); a digest of every measured load and each reimport pass, INVALID rules of a data set with a failed pair (2); the machine watched during each step, the slots held, more busy patterns and CPU, ps failure fails closed, `preflight` exit 4 (3); attempts with records and pointers, readers bound to their source (4); scripts, cases and inputs checked at every stage, evidence hashes in the report, rules from the manifest (5); the 27 inherited kinds from the real cut, joins, sums, synthetic sessions, every page of every case walked, missing kinds BLOCKED (6); stores apart from evidence, import timer logs kept, attempts never deleted (7); the sentinel decision that `measure` needs (8); a diagnostic protocol and append-only round extensions in place of `--redo` (9).
7. The re-check of 74856ba (Codex, 2026-12-05; report `~/magpie-work-notes/2026-12-05/recheck-g6-harness.md`): 4 high, 3 medium. Each is fixed with a test that failed on 74856ba and planted bugs: the machine is looked at before and after every step and the process lists compared, slots are claimed atomically, never taken over and checked at every look, an agent session that runs a job is busy (1); the sentinel decision is computed again from row A's verified attempts in `measure` and `report` (2); each session family of `real_search.rs` has its own synthetic cases over a proved cut and its own coverage (3); every rule of a data set, absolute G rules included, is INVALID when a pair of the data set fails (4); the harness and the inputs are checked before each side and before publication, the inputs' full hash at the end of each stage (5); `agg_model` asks for and returns its sums (6); `bench/import/run.sh` keeps its timer logs on a failure (7).

Dry observations, not results (a busy machine, `dev` copies): before the fast search was on main, the 20,000-span scale run with pieces took 610 s with 8 indexing threads against 3.9 s off (the time was in the tool's text queries, the scan search). After the merge of the fast search the same row took 11.4 s against 11.9 s.

## 4. What a window report must show

From the design, section 6: one row per data set, workload, kind and reader mode, with raw-result paths, code, input and binary hashes, on/off absolute numbers, paired ratios, the correctness result, the scope of each memory number, fallback counts, the store's lifecycle and an explicit verdict. "Not run", "not measured" and "blocked" stay visible. A fix plan for every measured loss.
