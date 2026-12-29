# The format step of the packs (gate 10, ANU-157): result files

Made on 2026-12-29, on one Linux machine with 4 cores, as root. Counts and test names only. Made-up text.

| file | what | made by |
|---|---|---|
| `planted.json` | 19 bugs planted one at a time in the step, the upgrade and the rewrite after a swap, with the tests that failed | `plant.py`, in a scratch worktree with its own target folder, at commit `79a88ad3` |
| `planted-7-again.json` | bug 7 again, at a later commit that has a test for it | `plant.py out.json 7` |
| `from-release-0.4.0.txt` | the released server of 0.4.0 and the normal build, through the upgrade, with a kill after each of 12 steps | `scripts/upgrade-from-release.sh` |

Two things to know when you read `planted.json`:

- **Bug 7 was not caught in the first run.** Its only failing test there is `off_by_default_and_then_nothing_of_the_packs_is_there`, which failed for a reason of its own (below). The test `a_generation_that_is_not_its_source_stops_the_upgrade` was written for it, and `planted-7-again.json` is the run with that test.
- **Two tests of `pack_off.rs` failed in some runs for a reason of the test.** One read the name of a new thread before the thread had it; one read the count of a job before the job had counted itself. Both wait now. So `off_by_default..` in the rows of bugs 3, 6, 7, 8 and 16, and `on_packs_the_old_runs..` in the row of the second file, do not count. Each of those bugs but 7 has another test that caught it.
