#!/bin/sh
# Plants one bug at a time in the S3 code of the servers and runs the S3 tests: a test must fail for each bug.
# A bug that passes means the tests are too weak.
#
#   MINIO_BIN=<path to minio> crates/server/tests/s3-planted.sh <out.jsonl>     (from the repo root)
#
# Writes one JSON line per bug: the bug, the exit status of the tests, the tests that failed. The last line is the
# control: the same build with no bug planted, which must pass. The bugs are switches in crates/s3 (`plant("..")`),
# compiled only with the feature `planted-bugs`. At the end the normal server is built again.
#
#   ONLY="own-id-is-enough escaped-prefix" crates/server/tests/s3-planted.sh <out.jsonl>     only these bugs (and the control)
#   FILTER=lost ONLY=own-id-is-enough crates/server/tests/s3-planted.sh <out.jsonl>           only the tests with "lost" in the name
#
# A bug lives in the server processes only, so each bug needs a test that starts a server. The three bugs of the
# review of real S3 (F88) are found by a_lost_answer_is_not_an_upload (S01), a_prefix_with_special_characters
# (S02) and a_lost_answer_of_the_start_check (S08).
# The two of ANU-145: a_folder_and_its_bucket and copy_a_server_answers_from_its_copy. (Bugs of ANU-145 that only
# the library tests see: results/anu145-local-copy/plant.py puts them into the source.)
set -u
out=${1:?usage: s3-planted.sh <out.jsonl>}
: "${MINIO_BIN:?set MINIO_BIN to the minio binary}"
log=$(mktemp)
: > "$out"
run() { # name, what
  if [ -n "${ONLY:-}" ] && [ -n "$1" ]; then
    case " $ONLY " in *" $1 "*) ;; *) return ;; esac
  fi
  MAGPIE_S3_PLANT=$1 S3_CRASH_KILLS=${S3_CRASH_KILLS:-20} cargo test --release -p magpie-server --features planted-bugs --test s3 -- ${FILTER:-} > "$log" 2>&1
  status=$?
  failed=$(sed -n 's/^test \([a-z_]*\) \.\.\. FAILED$/"\1"/p' "$log" | paste -sd, -)
  passed=$(grep -c '^test [a-z_]* \.\.\. ok' "$log")
  printf '{"bug": "%s", "what": "%s", "tests": "%s", "exit": %s, "failed": [%s], "passed": %s}\n' "$1" "$2" "${FILTER:-all}" "$status" "$failed" "$passed" >> "$out"
  tail -n 1 "$out"
}
run manifest-first        "the manifest is written before its files"
run no-if-none-match      "a manifest is written with no If-None-Match: a writer overwrites the manifest of another"
run gc-no-grace           "the cleanup ignores the grace time: it keeps only the files of the newest manifest"
run restore-older         "an empty folder is filled from the manifest before the newest one"
run no-retry              "the reader does not load the newest manifest and run again after a 404"
run no-lease-check        "the lease is never checked: a second writer starts at once"
run skip-del              "the uploader skips the delete files (.del)"
run cache-no-evict        "the block cache never deletes a block"
run no-renew              "an idle writer does not renew its lease"
run fenced-accepts-writes "a fenced writer goes on accepting writes"
run no-folder-check       "a folder with a store is not checked against the bucket"
run no-older-check        "a folder that is older than the bucket becomes the writer"
run own-id-is-enough      "S01: a manifest number taken by this writer's own id counts as this upload, whatever is in it"
run escaped-prefix        "S02: the prefix is written in another way as a key (% as %25), and a listing cuts it off by its length"
run probe-no-read-back    "S08: a lost answer of the start-up check stops the start (the test object is not read back)"
run sync-drops-local-writes "ANU-145: a folder that is behind catches up although it holds writes of its own"
run manifest-any-name     "ANU-145: a manifest may name a file outside the folder of the store"
run copy-not-used         "ANU-145: the questions go to the bucket although the full copy is whole"
run ""                    "control: the same build with no bug planted (must pass: exit 0)"
rm -f "$log"
cargo build --release -p magpie-server > /dev/null 2>&1 # the normal build again
