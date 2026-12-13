# A folder that follows the bucket, and the full local copy of a read-only server (ANU-145)

`docs/FINDINGS.md` F-LC-1. macOS, MinIO on localhost, the fault proxy of `crates/s3-fault`, small synthetic stores. The machine was shared with other work: counts only, no times.

- `first-questions.json`: GET requests and bytes of the first question of 8 kinds, with and without `--copy-dir`. Made with `S3_COPY_RESULT=<file>` by the test `copy_first_questions_with_and_without_a_copy`.
- `tests.txt`: the last lines of the tests of this change, with their counts.
- `planted.jsonl`: each planted bug, the test that had to see it, and what the test said. `plant.py` puts the bugs into the source, one at a time (`python3 results/anu145-local-copy/plant.py <out.jsonl> [names]`, from the root of a worktree where nothing else builds).
- `planted-servers.jsonl`: five bugs that a server process has by a switch, and the control with none (`ONLY="no-folder-check no-older-check restore-older sync-drops-local-writes copy-not-used" FILTER="a_folder_and second_writer copy_a_server" crates/server/tests/s3-planted.sh <out.jsonl>`).

Run the tests: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3 -- sync_ copy_`, and `cargo test --release -p magpiedb --test switch`.
