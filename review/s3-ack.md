VERDICT: GO ON

# Review of `--s3-ack bucket` (ANU-119)

The change: `git diff origin/main...origin/t3/safe-cloud-saving-in-the-open-server-anu`, head `56c53dad`. Reviewed on 2026-12-28, on the branch `claude/review-s3-ack`. No product code is changed: only tests were added.

**In plain words.** I found no way to lose an answered write on a path that a normal user takes, and no change of `disk` mode. So nothing is MUST FIX. Five things should be fixed soon; finding 1 first, because it leaves the text of deleted data in the bucket.

**Where it ran.** One Linux machine (4 cores), with other work of this review at times. MinIO built from source (commit `7aac2a2c`, `go install`), because no binary could be downloaded. The fault proxy of `crates/s3-fault`. A `magpie-server` built from the tag `v0.4.0`. Not on Amazon S3. Counts only, no times.

## Findings

| # | class | what |
|---|---|---|
| 1 | SHOULD | Turning the option off does not empty a long log. |
| 2 | SHOULD | A log whose newest objects are gone does not stop the start. |
| 3 | SHOULD | One missing log object stops every start, and there is no way out. |
| 4 | SHOULD | The folder of a replaced server never starts again, and no page says so. |
| 5 | SHOULD | Four rules had no test that fails without them. |
| 6 | LATER | A folder of the option becomes a new store in another bucket. |
| 7 | LATER | The lifecycle check takes rules that it cannot read as "no rule". |
| 8 | LATER | The second claim of a start is not checked to be the newest. |
| 9 | LATER | Nothing bounds the log when manifests fail and log objects do not. |
| 10 | LATER | Each start that fails leaves a claim and a fence. |
| 11 | LATER | Four claims of the user pages are stronger than the code. |

### 1. SHOULD: turning the option off does not empty a long log

- **Where:** `crates/s3/src/start.rs:133` (one call of `Row::cleanup`), `crates/s3/src/row.rs:46` and `:355` (at most 4,000 unknown heads a call), `crates/s3/src/writer.rs:1529` (no log cleanup once `log_in_use` is false).
- **What happens:** the start with `--s3-ack disk` reads only the top of the row. Its one cleanup then deletes 4,000 objects at most. No later cleanup looks at the log.
- **How often:** the default grace time is 30 minutes. At 3.5 objects a second (F212) the row holds about 6,300. So a busy server leaves thousands of records objects.
- **Why it matters:** they hold span texts. A delete and a purge after that, with the option off, never reach them. D744 and the pages say "the log is emptied".
- **Nothing is lost:** the objects are below a start fence. A later start with the option on passes over them, and its cleanup deletes them (test `review_a_late_object_..`, passes).
- **See it:** `cargo test --release -p magpie-s3 --lib -- review_turning_the_option_off review_one_cleanup`. Both fail: 186 of 4,200 and 136 of 4,150 records objects are left.
- **Proposal:** in that start, call the cleanup until the list has no records object below the start fence. Do not answer "the log is empty" before.

Why not MUST FIX: no write is lost, no answer is wrong, `disk` mode of a store that never had the option is unchanged. But it touches the purge promise, so I would fix it before a release.

### 2. SHOULD: a log whose newest objects are gone does not stop the start

- **Where:** `crates/s3/src/row.rs:277` (`read_down` starts at the highest number that is there), `crates/s3/src/wal.rs:163`.
- **What happens:** a hole in the middle is found. A missing END is not: the start reads what is left and goes on. The writes in the missing objects were answered.
- **Claim:** `docs/S3.md` "Damage" and the page say that a missing object stops the start, and that it never goes on with a gap.
- **Who takes this path:** a person or a rule that deletes objects under `cluster/wal/`. Not a normal user. D749 guards one cause.
- **See it:** `cargo test --release -p magpie-s3 --lib -- review_a_log_whose_newest`. It fails: "the start went on with 3 of 5 answered writes, and said nothing".
- **Proposal:** each manifest of a writer with the log names the highest log object that this writer knows. A start refuses a row that ends below it. That finds a deleted folder, not the loss of the very last objects: say that limit on the pages.

### 3. SHOULD: one missing log object stops every start, and there is no way out

- **Where:** `crates/s3/src/start.rs:54` (the row is checked before the folder is looked at) and `:141` (the text).
- **What happens:** with a hole above the newest manifest, no start goes on: not with the option on, not with it off, not on an empty folder. Release 0.4.0 refuses the format. The folder of the writer cannot start either, though its own log holds every write.
- **Why it matters:** the store takes no write until a person changes objects by hand. The text asks a question and names no step. Deleting the whole log folder "works", and is then not noticed (finding 2).
- **See it:** `cargo test --release -p magpie-s3 --lib -- review_a_hole_in_the_log_stops_every_start`. It passes: it holds what is true today.
- **Proposal:** first, a page that says what to do. Then one explicit step (a flag or a command) that goes on from the newest manifest and the folder, and prints the range of records it gives up. A folder that holds the records itself should upload them and heal the log.

### 4. SHOULD: the folder of a replaced server never starts again

- **Where:** `crates/s3/src/writer.rs:462` to `:470` (the refusal), `docs-site/reference/server-s3.mdx:114` (the page).
- **What happens:** a replaced server ends with exit code 3. Its supervisor starts it again on the same folder. That start is refused with exit code 1, each time, until a person gives an empty `--dir`.
- **It is safe:** the refused start changes nothing in the bucket, and the text says what to do.
- **What is missing:** the page says "ends with exit code 3" and nothing about the folder. With `--s3-ack bucket` that folder holds nothing answered that the bucket lacks.
- **See it:** `ack_review_the_folder_of_a_replaced_server` (passes: exit code 1, the keys of the bucket unchanged).
- **Proposal:** one line on the page now. Later: with the log in use, move the old folder aside and start from the bucket, with no person.

### 5. SHOULD: four rules had no test that fails without them

Found with my planted bugs (the table below). My tests now fail for each.

- **D742, a read back that fails.** "The GET failed, so the object counts as there" passed all tests. The in-memory bucket of the unit tests has no fault for a GET.
- **D744, the wait for the manifest.** No unit test failed. One server test did (`ack_a_start_killed_at_each_step`).
- **D746, "when every kept manifest holds them".** A cleanup that goes by the newest kept manifest passed all tests.
- **D748, 250 ms.** With no pause at all, `ack_requests_per_second` passed here: 21 objects in 8 s. This MinIO took longer than 250 ms for one object under 64 clients. On a fast bucket: not known.

### 6. LATER: a folder of the option becomes a new store in another bucket

- **Where:** `crates/s3/src/writer.rs:420` to `:433`. A note of another URL is not "mine", so its `log: true` is not asked.
- **What happens:** `--s3 <another prefix with no store>` uploads the folder as a new store. D745 says such a folder does not open without its bucket.
- **Note:** `prepare` itself names this way to a person whose folder is behind ("upload it to a prefix with no store"). Then it is a choice.
- **See it:** `review_a_folder_of_the_option_is_not_uploaded_to_another_bucket_without_its_log` fails.
- **Proposal:** refuse it with the text of `lacks_writes`, or say in that text what the folder may lack.

### 7. LATER: the lifecycle check takes rules that it cannot read as "no rule"

- **Where:** `crates/s3/src/lifecycle.rs:38` to `:54`, `:73`; `crates/s3/src/writer.rs:629`.
- **A 200 in another form** (the rule form of Google Cloud Storage: delete after 30 days) is `Fine`. See it: `review_rules_in_a_form_that_is_not_known_are_not_fine` fails.
- **A 5xx for ever** (a service that answers 501 to the question) stops every start, also with `--s3-no-lifecycle-rule`. Read in the code, not run.
- **Proposal:** a 200 with a `Rule` that has no `Status` is "not told". The flag also passes a service that cannot answer.

### 8. LATER: the second claim of a start is not checked to be the newest

- **Where:** `crates/s3/src/writer.rs:609` to `:616` (`with_the_log`).
- **The rule of `crates/s3/AGENTS.md`:** "A create that worked is no proof that the store is ours. Look at the newest number AFTER the create." The first claim does. The one with the new format does not.
- **When it bites:** only if the process is paused between the two creates for longer than the grace time, while a writer without the log takes the store. Read in the code, not run.
- **Proposal:** the same check as after the first claim.

### 9. LATER: nothing bounds the log when manifests fail and log objects do not

- **Where:** `crates/s3/src/writer.rs:1199` to `:1211`: the cleanup runs only after an upload that worked.
- **What happens:** when the files of a commit do not get up (a slow line, a right that is missing on `seg/`) and the small log objects do, writes are answered and the log grows. The next start reads all of it. Not measured.
- **Proposal:** a limit on `notUploadedForMs` or on the records above the newest manifest, after which writes get the 503.

### 10. LATER: each start that fails leaves a claim and a fence

- **Where:** `crates/s3/src/row.rs:240` (the fence comes before the read), `prepare` (the claim).
- **What happens:** a start that stops for damage, for a manifest that does not come, or because it is killed, has made one manifest and one fence. A supervisor that starts again every 10 s makes 8,640 of each a day. Fences are never deleted, and each cleanup and each start lists the whole folder. Not measured.
- **One more cause, read and not run:** `end_when_failed` (`crates/server/src/main.rs:1191`) ends the process for every `Health::Failed` of the store, so also for a disk that is full. The next start claims, makes its fence, and fails at the open.
- **Proposal:** OPEN. A count in the status would at least show it.

### 11. LATER: claims of the user pages that are stronger than the code

- **"Then the log is emptied"** (`server-s3.mdx`, `reference.md`): finding 1.
- **"A missing or changed object stops the start"**: not for the end of the log, finding 2.
- **"At most about 4 log objects a second"**: one call with more than 8 MiB of records makes several objects with no pause (`crates/s3/src/sink.rs:217` to `:224`).
- **"Does not start without `--s3`"**: true for this build. Release 0.4.0 and the library open the folder. F212 says so; the page does not.
- **Missing on the pages:** what to watch (`log.state`, `waitingMs`); that `/healthz` stays 200 while every write gets 503 (only in F212); what to do after exit code 3; what to do with a damaged log.

Small things, no number: `GET /v1/storage` has the new fields `ack` and `log` also in `disk` mode (the changelog says it). `magpie_s3::restore` now takes `&Arc<Bucket>`, and `WriterOptions` has three new fields: a change for Rust callers that the changelog does not name.

## What I looked for and found held

Each by reading the code, and by the tests named.

| case | result | test |
|---|---|---|
| a crash, a timeout, a 5xx, a cut connection at a log object | held | `row::an_answer_that_is_not_a_plain_success_is_read_back`, `ack_lost_answers_of_the_log`, `ack_lost_disks_..` |
| a retry | same bytes, same number | `row::a_retry_sends_the_same_bytes_at_the_same_number` |
| the read back fails too | nothing is answered | mine: `ack_review_a_read_back_that_fails` |
| two servers that start at once | one goes on | `row::of_two_starts_..`, 4,000 random schedules with seed 977: 48,325 answered records, none lost |
| an old server that still runs | answers nothing after the close fence | `ack_servers_that_take_the_store_from_each_other`; with the option off: mine, `review_the_writer_before_answers_nothing_..` |
| the old folder comes back with a log of its own | refused | mine: `review_a_folder_whose_writer_was_replaced_..` |
| the old folder comes back with nothing of its own | catches up | mine: `review_a_folder_with_nothing_of_its_own_..` |
| a record in the local log and not in the bucket | below a manifest before the log goes on | mine: `review_a_record_that_only_the_local_log_has_..` |
| a restart in the middle of the drain (D744) | nothing deleted before the manifest | `ack_a_start_killed_at_each_step`; mine: `review_the_option_is_not_turned_off_before_..` |
| a disk put back to an older state | has every answered write | mine: `review_an_older_copy_of_the_folder_..` |
| a write stored twice after a replay | not seen | `ack_lost_disks_..` (written twice: 0) |
| a wrong order of records | not seen | the strict check of `wal::check_row`; the random schedules |
| a log that grows for ever | bounded by the grace time; but findings 1, 9, 10 | `start::the_cleanup_takes_the_records_..` |
| a start that hangs | it waits for ever for a manifest while the bucket takes none, and says so | read; `review_the_option_is_not_turned_off_before_..` |
| `disk` mode is 0.4.0 | held | `ack_off_is_as_the_release_before`, with a server built from `v0.4.0` |
| the upgrade from 0.4.0 and the way back | held | `ack_an_older_server_is_refused`, `ack_on_off_and_on_again` |

## D740 to D749

| rule | held on every path? | a test that fails without it |
|---|---|---|
| D740 | Yes. | `ack_off_is_as_the_release_before` (needs a 0.4.0 server; ran). |
| D741 | Yes for the log. The claim before it still reads the lease clock, as 0.4.0 does. | `row::*`, the random schedules. |
| D742 | Yes. | For a lost answer: yes. For a read back that fails: none before; now mine. |
| D743 | Yes, but finding 8. | `ack_on_off_and_on_again`, `ack_an_older_server_is_refused`. |
| D744 | "Waits for a manifest": yes. "Empties the log": no, finding 1. | Server test only; now also a unit test of mine. |
| D745 | Server and `import`: yes. Another bucket: no, finding 6. | `ack_on_off_and_on_again`. |
| D746 | Yes: both routes go through `blocking_delete`. | `ack_deletes_and_purges_..`. For the cleanup "every kept manifest": none before; now mine. |
| D747 | Yes. | `ack_servers_that_take_the_store_from_each_other`. |
| D748 | Yes. | `ack_requests_per_second` did not fail without it on this machine; now a unit test of mine. |
| D749 | For rules in the form of AWS: yes. Else finding 7. | `lifecycle::only_an_enabled_rule_..`, `ack_a_lifecycle_rule_stops_the_start`. |

## The planted bugs

Eight bugs of my own, as switches in a scratch copy (`review/s3-ack-planted.patch`, a build with `planted-bugs`). First the unit tests as they were. For a bug that passed them: the server tests with `ack_` in the name, with the 0.4.0 server (the 16 of the change, 2 that the filter also matches, my 2).

| # | bug | the old unit tests | the server tests | my tests |
|---|---|---|---|---|
| 1 | a read back counts as mine by the writer's id, not by the bytes | caught: `row::an_object_with_the_own_id_and_other_bytes_is_a_fence` | not run | |
| 2 | a read back that fails counts as "the object is there" | **not caught** | **not caught** | `ack_review_a_read_back_that_fails` |
| 3 | the start fence walks to the next free number | caught: 5 tests of `row` | not run | |
| 4 | the drain deletes the log before a manifest holds it | **not caught** | caught: `ack_a_start_killed_at_each_step` | `review_the_option_is_not_turned_off_before_a_manifest_holds_the_log` |
| 5 | the sink answers although its writer is fenced | caught: `start::a_new_folder_has_every_answered_write_..` | not run | |
| 6 | a first start is not told that it is the first | caught: `start::a_start_whose_manifest_does_not_get_into_the_bucket_..` | not run | |
| 7 | no pause between two log objects | **not caught** | **not caught** (21 objects in 8 s) | `review_one_log_object_for_each_linger_and_no_more` |
| 8 | the cleanup goes by the newest kept manifest | **not caught** | **not caught** | `review_the_cleanup_keeps_the_records_that_an_older_kept_manifest_lacks` |

Caught by no test of the change: 2, 7 and 8. The control (no bug) passed: 79 unit tests, 20 server tests.

A note on bug 2: the first form of my own server test did not catch it either. `object_store` reads again 10 times by itself, and my faults ended before that. The test now waits until the status says `retrying`.

## Test counts

| run | result |
|---|---|
| `cargo test --release -p magpie-s3`, before my tests | 72 passed, 0 failed |
| the same, with my 15 unit tests | 87 tests: 82 passed, 5 failed (findings 1, 1, 2, 6, 7) |
| `cargo test --release -p magpie-s3-fault` | 8 passed, 0 failed |
| `ROW_SCHEDULES=4000 ROW_SEED=977 .. random_schedules` | 4,000 schedules, 48,325 answered records, none lost |
| the server tests `ack_*`, with MinIO and a 0.4.0 server | 16 of 16 passed |
| my 2 server tests | 2 passed |
| the whole `--test s3` of the server, with MinIO and a 0.4.0 server | 96 passed (2 of them mine), 0 failed, 9 upgrade tests NOT RUN (they need `--features magpiedb/test-next-format`) |

The commands:

```sh
cargo test --release -p magpie-s3 --lib -- review_
MAGPIE_RELEASE_BIN=<magpie-server of 0.4.0> MINIO_BIN=<minio> S3_TESTS=require \
  cargo test --release -p magpie-server --test s3 -- ack_
```

My tests are in the branch and in `review/s3-ack-tests.patch` (it applies to `56c53dad`).

## What I did not check

- Amazon S3, or any service but this MinIO. No times.
- The published 0.4.0 binary: I built the tag `v0.4.0` instead.
- The upgrade tests of gate S (`--features magpiedb/test-next-format`), and the upgrade with a log in use.
- The tests of the core, Node and Python: the change has no file there.
- macOS, where the change was made.
- `magpie-server backup` and `--copy` on a folder that was used with the option.
- The 150 kills of F212 at their size: I ran the default (24 kills, seed 1, and 4 more runs of it with planted bugs).
- Findings 7 (the 5xx part), 8, 9 and 10 are read in the code, not run.
- The pages of `docs-site` were read, not built, and `check-walls.py` was not run.
