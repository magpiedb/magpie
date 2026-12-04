# Gate 6: the evidence

What a gate 6 verdict rests on, where each piece is, and what is known before the window. The rules are in `docs/gate6/acceptance.md`. Nothing in this file is a new measurement: the "before" column quotes the gate 6 design of 2026-12-04 (section 3), which cites `docs/FINDINGS.md` and the gate branches; those numbers are older, mostly from busy machines and older schemas, and are scheduling hints, not results.

## 1. The packet of one window

A window is one work folder (`G6_RUN`, outside the checkout). Everything of a verdict is in it:

| File | What | Private? |
|---|---|---|
| `manifest.json` + `manifest.json.sha256` | the frozen plan: every exact command, the binaries' and inputs' sha256, the rules' sha256, the runner's sha256, git commit, tools, host | no (paths and hashes) |
| `private/cases-<profile>.json` | the query strings and ids of each data set | **yes**: never copied out |
| `oracles/kinds-<profile>.json`, `oracles/reads-<profile>.json`, `oracles/verify.json` | the answers (sha256, counts) of the off store, checked against the truth | no (hashes and counts; the case ids only) |
| `checkpoints/<pair>.json` | per pair: both sides' steps, exit codes, wall time, peak footprint, max RSS, the problems found | no |
| `trials/<pair>/<side>/*.json` | the raw outputs: state files, result files of each command | the stdout/stderr files of `real-*` steps may quote data: they stay here |
| `logs/preflight-*.json`, `logs/run.log` | each pre-flight record (power, disk, load, other processes, memory pressure, thermal), the order of events | no |
| `report.md`, `report.md.json` | `run.py report`: every rule with its rounds and verdict, every other row, the blocked rows, every pair | no |

To publish a result: copy `manifest.json`, `checkpoints/`, the result JSON files of `trials/` and the report into `results/gate6-<date>/`, after a check by hand that no file holds text of a real data set (root `AGENTS.md`). Never copy `private/` or the `.out`/`.err` files of `real-*` steps.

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

The harness was proved with dry runs (untimed, tiny inputs, a busy machine) and tests. A dry run proves that every command runs and the report renders; it proves no time.

- `python3 -I bench/gate6/test_run.py`: path safety, the refusal of a busy machine (fake and real processes), step supervision (exit codes, caps, left processes, clean environment), the plan (every stage, alternating order, one switch, paths), the verdicts, the frozen rules and the manifest schema.
- `cargo test --release -p magpie-bench`, `cargo test --release -p magpie-scale`, `cargo test --release -p magpie-stress` (if any), `cargo check --workspace --all-targets`.
- A dry run of every row: `bench/gate6/dry-run.sh` (section 4 of `bench/gate6/README.md`).

## 4. What a window report must show

From the design, section 6: one row per data set, workload, kind and reader mode, with raw-result paths, code, input and binary hashes, on/off absolute numbers, paired ratios, the correctness result, the scope of each memory number, fallback counts, the store's lifecycle and an explicit verdict. "Not run", "not measured" and "blocked" stay visible. A fix plan for every measured loss.
