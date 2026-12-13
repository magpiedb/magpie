# Pieces that pay (ANU-72): raw results

The finding is F-W-1 (bulk loads in groups) in `docs/FINDINGS.md`, the decisions are D-W-1 and on in `docs/PLAN.md`. One line of JSON per run: counts, bytes and CPU seconds only, never a text of a data set. NO time is in these files: the machine was shared.

| file | what | made by |
|---|---|---|
| `main.jsonl` | main `d9b3ac45`: a load, its merges and the digest of its export, for 7 data sets with pieces off and on | `scripts/pwm.py` |
| `step-a.jsonl` | the same with the groups for stores with pieces (F-W-1) | `scripts/pwm.py` |
| `crash-a.jsonl` | the crash test with pieces and groups. Two upgrade runs say `pass: false`: the tool asked for groups in the replays of an upgrade, which makes none. The last six lines are upgrade runs with the tool as it is now | `scripts/crash.sh` |
| `import-a.jsonl` | `magpie-server import` of two sets with pieces off and on, and two memory limits: the most memory of the process that is not a file, read from `/proc/<pid>/status` (`RssAnon`) | by hand |
| `plants-a.txt` | 18 planted bugs of F-W-1 and the tests that found each | `scripts/plants-a.py` |

| script | what |
|---|---|
| `scripts/pwm.py` | `DATA=<folder of the sets> OUT=<file> SIDES="<label>=<magpie-bench>=<0 or 1> ..." python3 pwm.py <set> ...`: each load on 8 CPUs, `LANES` of them side by side |
| `scripts/pwtab.py` | the tables: `python3 pwtab.py off/on step-a.jsonl` |
| `scripts/pwcg.sh`, `scripts/pwself.py` | the instructions by function (`callgrind`) of the first part of each set |
| `scripts/plants-a.py` | the planted bugs, in a COPY of the repository |
| `scripts/crash.sh` | the crash test with pieces |

The data sets: `bench/gen.mjs` (`small`, `heavy`) and `bench/real` (the others).
