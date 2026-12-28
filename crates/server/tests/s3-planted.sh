#!/bin/sh
# Plants one bug at a time in the S3 code of the servers and runs the S3 tests: a test must fail for each bug.
# A bug that passes means the tests are too weak.
#
#   MINIO_BIN=<path to minio> crates/server/tests/s3-planted.sh <out.jsonl>     (from the repo root)
#
# Writes one JSON line per bug: the bug, the exit status of the tests, the tests that failed. The last line is the
# control: the same build with no bug planted, which must pass (else the exit code is 1). The bugs are switches in crates/s3 (`plant("..")`),
# compiled only with the feature `planted-bugs`. At the end the normal server is built again.
#
#   ONLY="own-id-is-enough escaped-prefix" crates/server/tests/s3-planted.sh <out.jsonl>     only these bugs (and the control)
#   FILTER=lost ONLY=own-id-is-enough crates/server/tests/s3-planted.sh <out.jsonl>           only the tests with "lost" in the name
#
# The bugs of the log of `--s3-ack bucket` are in two lists: `unit` runs the unit tests of crates/s3 (no server, no
# MinIO: the schedules of `row.rs` and the starts of `start.rs`), `ack` the server tests with "ack_" in the name.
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
bad=0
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
  [ -n "$1" ] || [ "$status" = 0 ] || { bad=1; cat "$log" >&2; } # a control that fails: say why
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
ack() { # name, what, the tests
  (FILTER=$3; run "$1" "$2")
}
ack ack-before-put          "ack: a write is answered 300 ms before its log object is sent" ack_
ack sink-gives-up           "ack: a log object that does not get into the bucket fails the store at once" ack_
ack no-fence                "ack: a start makes no close fence" ack_
ack wait-answers-at-once    "ack: a delete or a purge is answered before its manifest is in the bucket" ack_deletes
ack failure-is-silent       "ack: a server that lost the store lives on" ack_servers
ack cleanup-by-age          "ack: the cleanup deletes every log object but the newest, whatever a manifest holds" ack_
ack failed-read-back-is-mine "ack: a log object whose read back failed counts as there" ack_a_read_back
ack the-flag-needs-an-answer "ack: --s3-no-lifecycle-rule does not pass a service that never answers the question" ack_a_lifecycle
ack log-in-the-old-format   "ack: the manifest does not say that the log is in use" ack_
unit() { # name, what
  if [ -n "${ONLY:-}" ]; then
    case " $ONLY " in *" $1 "*) ;; *) [ -z "$1" ] || return ;; esac
  fi
  MAGPIE_S3_PLANT=$1 cargo test --release -p magpie-s3 --features planted-bugs --lib > "$log" 2>&1
  status=$?
  failed=$(sed -n 's/^test \([a-z_:]*\) \.\.\. FAILED$/"\1"/p' "$log" | sort | paste -sd, -)
  passed=$(grep -c '^test [a-z_:]* \.\.\. ok' "$log")
  printf '{"bug": "%s", "what": "%s", "tests": "unit", "exit": %s, "failed": [%s], "passed": %s}\n' "$1" "$2" "$status" "$failed" "$passed" >> "$out"
  tail -n 1 "$out"
  [ -n "$1" ] || [ "$status" = 0 ] || { bad=1; cat "$log" >&2; } # a control that fails: say why
}
unit taken-means-mine           "row: a number that is taken counts as this writer's object, and is not read"
unit trust-lost-answer          "row: a create with no answer counts as done, and is not read"
unit no-fence                   "row: a start makes no close fence"
unit skip-late-read             "row: a start reads the row up to its first list, not up to its fence"
unit no-row-check               "row: a hole in the row is passed over"
unit cleanup-by-age             "row: the cleanup deletes every records object but the newest"
unit cleanup-deletes-fences     "row: the cleanup deletes fences"
unit cleanup-never-again        "row: an object that lands again after the cleanup stays"
unit start-fence-at-list        "row: the start fence goes to the end of a new list"
unit no-start-fence             "row: a start makes no start fence"
unit skip-fence-check           "row: a writer passes over the object of another writer"
unit retry-takes-a-new-number   "row: a retry sends the records to the next number"
unit jump-not-below-manifest    "row: a start fence may jump over records that no manifest holds"
unit open-waits-for-the-fence   "start: a record that the open itself adds waits for the start fence"
unit ack-before-put             "sink: a write is answered before its log object is sent"
unit no-repair                  "start: a commit that was cut between the two indexes is not seen"
unit start-fence-before-manifest "start: the start fence does not wait for the manifest"
unit log-in-the-old-format      "start: the manifest does not say that the log is in use"
unit restore-without-log        "restore: the records of the log are left out"
unit cleanup-by-the-newest-commit "writer: the cleanup of the log goes by the newest commit, not by the kept manifests"
unit empty-in-one-run           "start: the start that turns the option off deletes only the first part of a long log"
unit another-bucket-without-the-log "start: a folder of the option becomes a new store in another bucket, without the log"
unit any-lifecycle-form         "lifecycle: rules in a form that is not known count as no rule"
unit no-linger                  "sink: no pause between two log objects"
unit cleanup-by-the-newest-manifest "writer: the cleanup of the log goes by the newest manifest, not by the oldest kept one"
unit off-before-the-manifest    "start: the option is turned off before a manifest holds the log"
unit second-claim-not-the-newest "start: the second claim is not checked to be the newest"
unit wait-answers-at-once       "writer: a wait for a manifest does not wait"
unit ""                         "control: the unit tests with no bug planted (must pass: exit 0)"
run ""                    "control: the same build with no bug planted (must pass: exit 0)"
rm -f "$log"
cargo build --release -p magpie-server > /dev/null 2>&1 # the normal build again
exit $bad
