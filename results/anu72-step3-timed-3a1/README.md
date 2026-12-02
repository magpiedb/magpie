# ANU-72 change 3a-1: the timed run (2026-12-02)

Made by `results/anu72-step3/timed-3a1.sh <new> <old>`: new = `5a67c03` (this branch), old = `4adb084` (`main`).
One machine (macOS, Apple silicon, AC power, nothing else running). `run.log` has every start and end; every `rc` is 0.

- `round<R>/<old|new>/<off|cut|cut-os>/magpie-*.json`: a load of `small` (rounds 1 to 5) and `heavy` (rounds 1 to 3) with its checked queries. `off`: the cut switch off. `cut`: on, no write log (so the new code writes the spool). `cut-os`: on, with a write log (`small` only).
- `round<R>/<old|new>/import-<off|cut>.txt`: the time of the import of the shuffled export of `small` (rounds 1 to 3).
- `mem-with-log/<old|new>/`: ONE load of `heavy` each with the cut on AND a write log (`MAGPIE_DURABILITY=os`), after the timed run, for the peak memory. Not a timed pair.

Compare only runs of one round. The numbers and what they say: `docs/FINDINGS.md`, F62, "the timed run".
