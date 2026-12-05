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

## 3. Harness evidence (this change)

The harness was proved with dry runs (untimed, tiny inputs, a busy machine) and tests. A dry run proves that every command runs and the report renders; it proves no time. Commands, each heavy one inside `~/magpie-work-notes/slot.sh`:

- `python3 -I bench/gate6/test_run.py`: 31 tests: path safety (only owned folders inside the work folder, never a symlink out, never the work folder), the refusal of a busy machine (fake process lists, a real process named `cargo`, `stage_start` exit 4), step supervision (exit codes, the safety cap, a process left behind, the caller's environment does not leak, the slot wrapper outside the clock), the plan (every stage A-J, alternating order, one switch between off and on, paths, a data set with no truth), the verdicts, the frozen rules and the manifest schema, the kept result files.
- `python3 -I bench/gate6/planted.py`: 13 planted bugs of `run.py` (no token check, a path out of the work folder, a busy process not seen, battery accepted, load not checked, an exit code lost, the environment leaks, no alternation, the median decides, a left process accepted, the on side without the option, a row that takes another row's rounds, a changed manifest accepted): each makes `test_run.py` fail.
- `cargo test --release -p magpie-stress -p magpie-scale -p magpie-bench -p magpie-server --bins -- --test-threads=2`: exit 0 (`magpie-bench`: 15 passed; the other three binaries have no unit tests).
- `~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh <bin>`: prepare, verify, sentinel, measure, report on copies of `dev` under the seven names, 2 rounds.

What the dry runs found and fixed (each seen failing first):

1. `g6-readers` looked its answers up in the oracle with the state in front of the key (`fresh_open/word-0/count` against `word-0/count`): every reader-state call failed with NOT_IN_ORACLE (first full dry run, pair J-small-r1). Fixed: the oracle key is the call's; the state goes in front after.
2. The group cleanup deleted the trial folders with their result files: 101 of 101 pairs completed, yet most rules said NOT RUN. Fixed: each side's result files are kept in `results/<pair>/<side>/` before its stores go.
3. `real-swe-smith-full-history` has no `truth.json` on disk (found while preparing the window): it now runs on parity with its off store only, and the report says so (acceptance G6-D13).
4. The report took the rounds of a row by a prefix of pair ids: `D-real-swe-smith-` also took `D-real-swe-smith-full-history-r1`, `B-real-lmcache-` took `B-real-lmcache-new-r1` (a row showed 4 rounds where 2 ran). Fixed: exact `<stem>r<N>`; a test and a planted bug.
5. The note of G6-BUDGET came from a position in the list of blocked rows; after a row left the list it showed another row's blocker. Fixed: looked up by name.

The dry run after the merge of main (fast search 8a3bd10, disk stage 2, schema 14; branch head 024dc0d plus the runner fixes above): `prepare`, `verify` (7 of 7 data sets, on equals off), `sentinel`, `measure` (99 of 99 pairs complete, exit 0, 669 s on a busy machine), `report`. Its overall verdict is NOT PASS by design (dry, and 5 rows blocked). Work folder and logs: `~/magpie-work-notes/2026-12-05/g6h/` (`status.txt` has every exit code).

Dry observations, not results (a busy machine, `dev` copies): before the fast search was on main, the 20,000-span scale run with pieces took 610 s with 8 indexing threads against 3.9 s off (the load was 1.39 s against 1.51 s: the time was in the tool's text queries, the scan search). After the merge of the fast search the same row took 11.4 s against 11.9 s.

## 4. What a window report must show

From the design, section 6: one row per data set, workload, kind and reader mode, with raw-result paths, code, input and binary hashes, on/off absolute numbers, paired ratios, the correctness result, the scope of each memory number, fallback counts, the store's lifecycle and an explicit verdict. "Not run", "not measured" and "blocked" stay visible. A fix plan for every measured loss.
