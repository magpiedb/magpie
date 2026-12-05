# Launch checklist

The list of what must be true before Magpie goes public (repo public, packages published, landing page live). Started 2026-12-04, when Anurag asked to launch as soon as possible. **Decision (Anurag, 2026-12-04): launch only when Magpie wins, disk on both data sets included; no compromise on quality.** More parallel agents make it faster; no step is cut. The launch bar and the comparison table are ticket ANU-54. Update a row in the same change that moves it.

Rule 1 holds for the launch too: the landing page, the README and the comparison table show only numbers with a source in `results/` or a test, and they say where Magpie loses.

## The list is frozen (2026-12-04)

Anurag asked if this is a game without an end. So the list below is FROZEN on 2026-12-04: the launch happens when every row is done (or blocked by something only Anurag can give). A new item gets in ONLY if it is a blocker on a path a normal user takes: an accepted write lost, a wrong answer, a store damaged or not opening, a security hole, or a documented step that fails. Everything else (rare cases, hardening, nice ideas, more speed) goes to ANU-81 or after the launch, with a limit line in `docs/FINDINGS.md`. Each new blocker is added here with its date and the reason.

## Must be done

| # | Item | Status (2026-12-04) | Owner |
|---|---|---|---|
| 1 | Gate 4: the fast search with pieces | in the last fixes (review: 2 memory gaps) | builder, then a review |
| 2 | Gate 4c: fast phrase with a long key list | part 1 reviewed; part 2 in progress | builder, then a review |
| 3 | Gate 5: `contains` and `prefix` with pieces | step 1 reviewed (DO NOT MERGE: one refusal case); step 2 in progress | builder, then a review |
| 4 | D322: a refused delete by filter must not stop a store from opening | being fixed | builder (Fable), then a review |
| 5 | Gate 6: memory budgets, timed pieces on vs off, then the default of `pieces` | design running (Codex) | design, then builders |
| 6 | Disk stage 2 (compressed `.idx`/`.pos`) and the allocation fix (F83) | being built | builder, then a review |
| 7 | Stored documents at a higher zstd level | being measured | builder, then a review |
| 8 | Viewer v2 in the server; v1 deleted; the landing page shows the real viewer | being built | builder, then a review |
| 9 | Stale and dead code deleted | round 1 merged (`67bb968`); round 2 (engine, bindings, bench programs) after items 1 to 3 merge | audit (Codex), then a builder |
| 10 | The fair race: Magpie against the other engines on the same data, quiet machine, every answer checked (`bench/run-fair.sh`) | the harness is on main; the race is not run | main session, on a quiet machine |
| 11 | The comparison table on the landing page and in the README, from item 10 | not started | main session |
| 12 | Real Amazon S3 run (ANU-24) | BLOCKED: needs an AWS (or other S3) account; none is available today | main session, when an account exists |
| 13 | A review "as a user" of what breaks, security included (server, bindings, inputs) | running | Claude Fable (security wording: Codex refuses it) |
| 14 | Release dry runs: crate `magpiedb`, npm `magpiedb` + platform packages, PyPI `magpiedb`; CI green | DONE (merged 2026-12-04): all pack and install on macOS arm64 (`docs/RELEASE.md`); npm publish stops at the first failure; PyPI publishes only from `v<version>` tags and only after the repo is public with a required reviewer; every Action pinned to a commit. The two release workflows have never run on GitHub (Linux builds unproven): first run with `publish=false` before release day | builder |
| 14a | How users get `magpie-server`: binaries on GitHub Releases (macOS arm64/x64, Linux x64/arm64) and a Docker image (GHCR) | built, not merged (branch `t3/server-release-downloads`, 2026-12-05): workflow `server-release` (manual; uploads to a DRAFT release and pushes to `ghcr.io/intojhanurag/magpie-server` only with `publish=true` from the tag `v<version>`); Linux builds for glibc 2.17 (zig). Proved on this Mac: the macOS arm64 archive runs from a new folder; the Linux arm64 one runs in CentOS 7; the arm64 image passes its test (`docs/RELEASE.md`, "What was checked for magpie-server"). Not proved yet: Linux x64, macOS x64 and the amd64 image: a dry run of the workflow on GitHub before release day. Release day: `docs/RELEASE.md` steps 5 and 6 | builder, then a review |
| 14b | The test-only cargo features (`pieces-default`, `test-record-blocks`, `test-pieces-by-hand`) must not be visible in the published crate | not started (engine change, after items 1 to 3) | builder |
| 15 | Docs: quick start, the API, OpenTelemetry setup, S3, limits | merged (`docs/guide/`, every example run); update when items 1 to 8 land | builder |
| 15a | Disk steps T, I, S, C of F82 (the disk win on both data sets) | design running (Codex); builds start as the gates merge | design, then builders |
| 16 | Publish, repo public, landing page live | waits for "go, publish" from Anurag | Anurag |

## Can wait until after the launch

- ANU-81 (rare cases and hardening with no known way to fail).
