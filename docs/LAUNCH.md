# Launch checklist

The list of what must be true before Magpie goes public (repo public, packages published, landing page live). Started 2026-12-04, when Anurag asked to launch as soon as possible. **Decision (Anurag, 2026-12-04): launch only when Magpie wins; no compromise on quality.** **Disk bar (Anurag, 2026-12-04 evening): close to Quickwit is enough, a small gap is OK** ("a little bit diff is cool ... we will fix that for sure, but our launch is necessary"); the main session uses "within about 5% on both data sets, measured on a real store". More parallel agents make it faster; no step is cut. The launch bar and the comparison table are ticket ANU-54. Update a row in the same change that moves it.

Rule 1 holds for the launch too: the landing page, the README and the comparison table show only numbers with a source in `results/` or a test, and they say where Magpie loses.

## The list is frozen (2026-12-04)

Anurag asked if this is a game without an end. So the list below is FROZEN on 2026-12-04: the launch happens when every row is done (or blocked by something only Anurag can give). A new item gets in ONLY if it is a blocker on a path a normal user takes: an accepted write lost, a wrong answer, a store damaged or not opening, a security hole, or a documented step that fails. Everything else (rare cases, hardening, nice ideas, more speed) goes to ANU-81 or after the launch, with a limit line in `docs/FINDINGS.md`. Each new blocker is added here with its date and the reason.

## Must be done

| # | Item | Status (2026-12-04) | Owner |
|---|---|---|---|
| 1 | Gate 4: the fast search with pieces | DONE (merged 2026-12-04, `8a3bd10`): the fast search with pieces; the trace-id column reservation limit is written in D198/F77, its fix goes with gate 6 | builder, then a review |
| 2 | Gate 4c: fast phrase with a long key list | DONE (merged 2026-12-05, F92, F93, D300 bounded, D301, D302): the word check and the trace-id column kept per segment; reviews: Codex (2 major fixed: S3 owned column reserved; no build after a fuel stop) and a Fable re-check (test fix); core 466/0 plain and pieces-default with gate 5; limits: one real-swe-smith query falls back exactly; a long phrase next to a trace id about 2x pieces off (quiet window) | builder, then a review |
| 3 | Gate 5: `contains` and `prefix` with pieces | DONE (merged 2026-12-05, F81, D320-D325): `contains` and `prefix` with pieces; Fable final review: 62,596 queries pieces on vs off, 0 different; limits: long lists on store 14 held unreserved (same as pieces off), the new path pays no fuel, pieces-off cost not measured (quiet window) | builder, then a review |
| 4 | D322: a refused delete by filter must not stop a store from opening | being fixed | builder (Fable), then a review |
| 5 | Gate 6: memory budgets, timed pieces on vs off, then the default of `pieces` | design running (Codex) | design, then builders |
| 6 | Disk stage 2 (compressed `.idx`/`.pos`) and the allocation fix (F83) | DONE (merged 2026-12-05): packed `.idx`/`.pos` blocks + the allocation fix, store number 14 (F87): live store `small` 463,699,265 bytes (Quickwit 472,542,441: 1.9% smaller), `real-wildchat` 525,237,580 (Quickwit 491,523,679: 6.9% bigger); every checked answer the same; query speed NOT measured yet (quiet window, D-s2-8) | a review, then the main session |
| 7 | Stored documents at a higher zstd level | being measured | builder, then a review |
| 8 | Viewer v2 in the server; v1 deleted; the landing page shows the real viewer | DONE (merged 2026-12-04): viewer v2 in the server, v1 deleted; the landing page repo shows the real viewer | builder, then a review |
| 9 | Stale and dead code deleted | round 1 merged (`67bb968`); round 2 (engine, bindings, bench programs) after items 1 to 3 merge | audit (Codex), then a builder |
| 10 | The fair race: Magpie against the other engines on the same data, quiet machine, every answer checked (`bench/run-fair.sh`) | the harness is on main; the race is not run | main session, on a quiet machine |
| 11 | The comparison table on the landing page and in the README, from item 10 | not started | main session |
| 12 | Real Amazon S3 run (ANU-24) | BLOCKED: needs an AWS (or other S3) account; none is available today | main session, when an account exists |
| 13 | A review "as a user" of what breaks, security included (server, bindings, inputs) | DONE: the review is delivered; its fixes merged 2026-12-05: F1 (one odd OTLP/JSON value refuses only its span) and F4 (TLS expiry) with the minors (F90); F2/F3 (full disk) and D322 are on `t3/disk-full-recovery` | Claude Fable (security wording: Codex refuses it) |
| 14 | Release dry runs: crate `magpiedb`, npm `magpiedb` + platform packages, PyPI `magpiedb`; CI green | DONE (merged 2026-12-04): all pack and install on macOS arm64 (`docs/RELEASE.md`); npm publish stops at the first failure; PyPI publishes only from `v<version>` tags and only after the repo is public with a required reviewer; every Action pinned to a commit. The two release workflows have never run on GitHub (Linux builds unproven): first run with `publish=false` before release day | builder |
| 14a | How users get `magpie-server`: binaries on GitHub Releases (macOS arm64/x64, Linux x64/arm64) and a Docker image (GHCR); no workflow exists yet | decided by default 2026-12-04 (main session): both; not started | builder |
| 14b | The test-only cargo features (`pieces-default`, `test-record-blocks`, `test-pieces-by-hand`) must not be visible in the published crate | DONE (merged 2026-12-05, D340, F89): the published crate refuses each test feature with a compile error (`build.rs` sets `magpiedb_repo` and is not packaged); `.github/package-check.sh` in CI proves it on the packed crate | builder |
| 15 | Docs: quick start, the API, OpenTelemetry setup, S3, limits | merged (`docs/guide/`, every example run); update when items 1 to 8 land | builder |
| 15a | Disk close to Quickwit on both data sets (F82): stage 2 (item 6) + C (index blocks at zstd 19) + D (item 7), then the real size of one store measured on both data sets; the launch does not wait for T, I, S unless they are needed to be within the bar; they stay a live track to beat Quickwit (the loss keeps an owner): their part 2 starts as soon as gates 4, 4c and 5 merge (it touches the same reading code) and ships when it is ready, before or after the launch | changed 2026-12-04 evening (disk bar above); T, I, S part 1 (standalone files) pushed on their branches, part 2 waits for the gates; C measured with stage 2 (D-s2-11): level 19 saves 0.8% / 0.6% for +65% / +43% load CPU, not the default; with stage 2, `small` is 1.9% under Quickwit and `real-wildchat` 6.9% over | builders, then the main session measures |
| 16 | Publish, repo public, landing page live | waits for "go, publish" from Anurag; the landing page is already deployed on Vercel (https://magpie-site.vercel.app, Anurag 2026-12-05) from the private repo `intojhanurag/magpie-site` | Anurag |
| 16a | The public repo is clean and launchable: what a launch does not need moves to a separate private repo (Anurag, 2026-12-05: "make that repo clean, launchable ... it is the last step"), modelled on the 14 studied OSS repos; plan `~/magpie-work-notes/2026-12-05/public-private-manifest.md` | added 2026-12-05 on Anurag's request; the LAST step, after every branch is merged | main session |

## Can wait until after the launch

- ANU-81 (rare cases and hardening with no known way to fail).
- The full 5% disk win on both data sets (F82 steps T, I, S, item 15a): work continues after the gates merge; the launch does not wait for it.
