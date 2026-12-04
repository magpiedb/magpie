# Launch checklist

The list of what must be true before Magpie goes public (repo public, packages published, landing page live). Started 2026-12-04, when Anurag asked to launch as soon as possible. The launch bar and the comparison table are ticket ANU-54. Update a row in the same change that moves it.

Rule 1 holds for the launch too: the landing page, the README and the comparison table show only numbers with a source in `results/` or a test, and they say where Magpie loses.

## Must be done

| # | Item | Status (2026-12-04) | Owner |
|---|---|---|---|
| 1 | Gate 4: the fast search with pieces | in the last fixes (review: 2 memory gaps) | builder, then a review |
| 2 | Gate 4c: fast phrase with a long key list | part 1 reviewed; part 2 in progress | builder, then a review |
| 3 | Gate 5: `contains` and `prefix` with pieces | step 1 reviewed (DO NOT MERGE: one refusal case); step 2 in progress | builder, then a review |
| 4 | D322: a refused delete by filter must not stop a store from opening | being fixed | builder (Fable), then a review |
| 5 | The default of `pieces` | OPEN: off by default unless gate 6 passes before the launch | main session |
| 6 | Disk stage 2 (compressed `.idx`/`.pos`) and the allocation fix (F83) | being built | builder, then a review |
| 7 | Stored documents at a higher zstd level | being measured | builder, then a review |
| 8 | Viewer v2 in the server; v1 deleted; the landing page shows the real viewer | being built | builder, then a review |
| 9 | Stale and dead code deleted | audit running; deletes after items 1 to 3 merge | audit (Codex), then a builder |
| 10 | The fair race: Magpie against the other engines on the same data, quiet machine, every answer checked (`bench/run-fair.sh`) | the harness is on main; the race is not run | main session, on a quiet machine |
| 11 | The comparison table on the landing page and in the README, from item 10 | not started | main session |
| 12 | Real Amazon S3 run (ANU-24) | not started: needs an AWS account | main session, after Anurag gives access |
| 13 | A review "as a user" of what breaks, security included (server, bindings, inputs) | not started | Claude Fable (security wording: Codex refuses it) |
| 14 | Release dry runs: crate `magpiedb`, npm `magpiedb` + platform packages, PyPI `magpiedb`; CI green | not started | builder |
| 15 | Docs: quick start, the API, OpenTelemetry setup, S3, limits | partly (README, `docs/DEMO.md`) | builder |
| 16 | Publish, repo public, landing page live | waits for "go, publish" from Anurag | Anurag |

## Can wait until after the launch

- Disk steps T, I, S, C of F82 (compressed term/fast files with a range cache, id lookup through columns, a shared word dictionary, zstd 19 on index blocks), unless Anurag decides to launch only after the disk win.
- Gate 6 (pieces on by default), if item 5 is "off".
- ANU-81 (rare cases and hardening with no known way to fail).
