# The log in the bucket: rules for a change

`--s3-ack bucket` (F212): `row.rs`, `sink.rs`, `start.rs`, `wal.rs`, `lifecycle.rs`. Read `crates/s3/AGENTS.md` first.

- Read the rules at the top of `row.rs` before you change it: each one is a line of the argument "no answered write is lost". The design: `docs/S3.md`, "An answer after the bucket".
- **A fence is never deleted.** A create works again after a delete, and a paused old writer would answer again. Only `Row::cleanup` deletes, and only `records` objects below an object that covers the oldest kept manifest.
- **Only the close fence looks for its number.** The start fence and every records object go at exactly the last number plus 1. Another object there means "fenced", never "try the next one".
- **After anything but a plain success the object is read back** (`Row::put`), and a retry sends the same bytes to the same number.
- `Prepared::open` is the only way to open a store whose bucket has a log. `attach` refuses it. The order of its steps is in the head of `start.rs`; `testing::step` stops a start after each one (`ack_a_start_killed_at_each_step`).
- **`Store::open` can add a record itself** (the outcome of a delete that was cut, D699), and waits for the sink inside the open. So the sink takes records in its phase `Opening` before the start fence, and the start waits for a manifest that holds them. Hold the sink until after the open, and the start waits for itself for ever.
- A folder can have a commit that was cut between its two indexes. `internals::repair` runs before the start reads the commit number, or the engine finishes the commit in the open with a number that the sink does not know.
- The manifest has `LOG_FORMAT` (`magpie-s3-2`) while the log is in use: release 0.4.0 refuses it. A new thing in the bucket that an older build must not pass over needs a new manifest format too: an unknown FIELD of a manifest is ignored.
- The folder's note has `log: true` then. Every way to open the folder with no bucket asks `log_of_the_bucket` first (the server, `import`).
- An upgrade in place takes the log of the older format into the upgraded store: a new `SCHEMA_VERSION` must read the log records of the one before. Until the first manifest of the new format is up, records of the new build lie in the log over an older manifest, and an older build may start there: a changed record needs a field that the older build refuses.
- A planted bug of these files is caught by unit tests and by server tests: the lists `unit` and `ack` of `crates/server/tests/s3-planted.sh`.
- `row::tests::random_schedules_lose_no_answered_record`: writers that pause, crash and get no answer, in one thread, by a seed. `ROW_SCHEDULES=4000 ROW_SEED=<n>` for a long run after a change of `row.rs`.
