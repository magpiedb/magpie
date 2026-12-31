REVIEW IN WORK

Reviewed commit: cf857b6892fe22c03dd97390daecfaba5a41426d (origin/pack/times-on-step). Diff: origin/claude/pack-fixes-whole...origin/pack/times-on-step.

State: question 5 is done (below). Question 4 is in work: the code is read, a property test is written (`review/tests/anchor_property.rs`), 40 seeds pass, more seeds and the planted bugs run. Questions 1, 2, 3 are in work.

## Question 5: the surface for users (read, nothing run but check-walls.py)

No MUST found.

| id | kind | file:line | what happens | how I saw it |
|---|---|---|---|---|
| U1 | SHOULD | `docs-site/operations/tight-pack.mdx:74`; `crates/server/openapi.json` (`jobsFailed`: "the log of the server has the reason"); `crates/server/src/api.rs:426` (comment) | The page says the log has the reason of a failed pack job. No code writes it to a log. The reason is only in `PackStatus::last_error`, and the server does not read that field. Node and Python have no status call. A server user sees `jobsFailed` go up and has no way to the reason. | `grep last_error` over `crates` and `bindings`: set in `store/pack_job.rs:233,254,267` and `pack_again.rs:360`, read by nothing outside tests. `pack_job.rs` and `pack_again.rs` have no `eprintln` and no log sink. `packs_json` (`api.rs:427`) leaves the field out. |
| U2 | SHOULD | `crates/server/src/main.rs:836-837`, `:919-933`; `crates/core/src/store.rs:7198` (`open_on` takes `PACK_SCAN_BYTES`); `crates/s3/src/reader.rs:383` | On a read-only server (`--s3 --read-only`) `--pack-scan-mb` is taken and does nothing: the store is opened with `Store::open_on`, which always uses 2 GiB. `--pack-after` is taken and does nothing too. `--retention` is refused there ("is for the writer", `main.rs:925`). The page (`tight-pack.mdx:37`, `:123`) and `reference/server.mdx:61` say the flag changes the limit, with no exception. The 400 message of the engine also names `--pack-scan-mb` (`packs/ask.rs:1317`), so a reader's user is sent to a flag that cannot help. | Read `open_store` (`main.rs:1163-1175`): the reader path never sees `opts`. Not run against a bucket. |
| U3 | SHOULD | `crates/core/src/store.rs:7447-7454`; `tight-pack.mdx:71-72`; `openapi.json` `packs.rows` | A store with no writer (a read-only server, a read-only open) answers `rows`, `rowsLive`, `rowsDead`, `rowsEmptied` as 0 also when `count` is above 0. The page and openapi say `rows` is "packed spans". | Read `pack_status`: the branch `None` fills only `packs` and `bytes`. Not run. |
| U4 | SHOULD | `tight-pack.mdx:13` | The page says the pack files are in `traces/packs/`. For a store that came from 0.4.0 (every user of today) the live folder is `traces/gen-0000000002/`, and it stays so after finalize (DESIGN-UPGRADE U8). The packs are then in `traces/gen-0000000002/packs/`. | `store.rs:6636` (`path` = the live folder), `Ctx::new(.., path.clone(), ..)` (`store.rs:7126`), `pack_job.rs:878` and `publish.rs:437` (`dir.join(packs::DIR)`). Read, not run. |
| U5 | SHOULD | `bindings/node/test/store.test.mjs:165-178`; `bindings/python/tests/test_store.py:221-232` | The package tests do not show that the option reaches the engine. They check: a store opens with it, a store without it has no `packs` folder, `-1` is refused (serde does that for any `u64`). A binding that maps `packAfterMs` to `pack_after: None` passes both tests. No status call in the packages, so the test has nothing to ask. | Read the tests and `bindings/*/src/lib.rs`. I did not plant it (no build of the packages in this run). |
| U6 | SHOULD | `docs-site/operations/upgrade.mdx:62` | "The old copy uses about as much disk as the store." Not true for the step from 0.4.0: the sample output 23 lines above (`:39`) says it takes no room of its own. True only for a rebuild, or on a volume with no hard links. | Read the page against `crates/server/src/upgrade.rs:272`. |
| U7 | SHOULD (before the release, not before the merge) | `tight-pack.mdx:15,29,39` (hidden marks), and `:4`, `:21`, `:24`; `CHANGELOG.md` "much less disk"; `docs-site/limits.mdx:16` | Three marks NUMBER FROM THE MAIN SESSION are still in the page (MDX comments, not shown). The shown words "much less disk" and "slower" have no number and no source for the product build: F231 says "no times, no sizes". Rule 1 wants a source or "not measured". | `grep`, `docs/FINDINGS.md:13674`. |
| U8 | LATER | `tight-pack.mdx:33` | "packs a run only after an hour with no write to it": the hour is counted by this process (`publish.rs:235`, `:326`). After a restart of the server a run that got a write 5 minutes before is packed at the first look, if its spans are old enough. A later write to it is still right (it cancels or the span stays live). | Read. Not run. |
| U9 | LATER | `tight-pack.mdx:69-75` | The table of fields leaves out `rowsEmptied` and `lastPackMs`, which the example above it shows. `reference/api/storage-health.mdx:40` names them with no meaning. openapi.json has both. | Read. |
| U10 | LATER | `crates/server/src/main.rs:73` (help text) | The help says "(README: The tight pack)". No README has that section (`crates/server/README.md` has 6 headings, none of it). Other help lines have the same old pointer ("README: Masking"). | `grep` of the headings. |
| U11 | LATER | `upgrade.mdx:120`, `tight-pack.mdx:105` | "It needs 1 MB of free disk" and "it keeps every file": on a volume with no hard links the step copies every file and needs their room (`store/upgrade.rs:1009-1011`, `:1477`). The pages do not say it. `--check` there: not looked at. | Read. |
| U12 | LATER | `bindings/*/src/lib.rs` (`pack_after_ms: Option<u64>`) | `packAfterMs: 0` is taken by the packages (every run is a candidate). The server refuses `--pack-after 0d` (`lib.rs:160`). No page says what 0 means. | Read. |

## Checked and found true

- `--pack-after`: units s, m, h, d; no unit, 0 and overflow are refused (`crates/server/src/lib.rs:150-161`). `--pack-scan-mb`: 0, a word and an overflow are refused (`main.rs:837`). Both reach the three ways to open a store: tenants `:1681`, local `:1716`, S3 writer `:1734`.
- The thread is made only for a writer with the option (`store.rs:7127`). It looks every 60,000 ms (`store.rs:1616`). Quiet time one hour (`publish.rs:235`). 16 MiB (`pack_job.rs:43`). 30% (`merge.rs:47`). 2 GiB (`store.rs:337`). The room check keeps the reserve (`pack_job.rs:468`).
- `openapi.json` `packs`: the 11 keys are the 11 keys of `packs_json` (`api.rs:427-433`). The five purge fields are required now.
- `packAfterMs` is in `index.d.ts`, `pack_after_ms` in `_types.py`, both in `libraries/overview.mdx:126`. `Store.open(path, pack_after_ms=..)` is the real Python call.
- The Rust example of the page: `Options::pack_after`, `Store::pack_status` and `PackStatus` are public.
- The new page is in `docs-site/docs.json`.
- upgrade.mdx: the sample lines match the format strings (`server/src/upgrade.rs:221,272`, `upgrading.rs:110,247`). "A purge removes the old copy too": `store/delete.rs:299-301` does it first. The page does not promise more than the code does there. The warning of the tight-pack page about the way back is right.
- A purge of a store with an old copy: `undo` refuses after it with a clear message (`store/upgrade.rs:1946`).
- Retention lets a pack with no live row go: the test `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` (read, not run). Backup copies the named packs: `backup.rs:488` and `a_backup_has_the_packs_and_a_restore_of_it_gives_every_text` (read, not run).
- `docs/RELEASE.md` does not name the step.

## Not looked at

- Nothing was run but check-walls. No server was started, no flag typed, no package built.
- `mint validate`, `vale`, the links of the pages.
- The S3 sentences of both pages (the bucket, an older reader) against a bucket.
- The viewer (does it show `packs`?). The Helm chart and the Docker image (a value for the flag?). `skills/`.
- The words of `docs-site/operations/deletes.mdx` for packs (the page was not changed by the diff).
- One thing outside my part, for the parent: `pack_job.rs:163-167` keeps live-row counts by (segment id, delete opstamp). Look at it with the earlier fault M1.
