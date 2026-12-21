# ANU-153: the upgrade tests with the real 0.2.1 server

The S3 upgrade tests (`crates/server/tests/s3/upgrade.rs`) with the server of the GitHub release v0.2.1 as the older build. The tests use made-up data only. One Mac (arm64), MinIO RELEASE.2025-10-15T17-29-55Z.

The older server: `magpie-server-0.2.1-macos-arm64.tar.gz`, SHA-256 `5cc6a9ae527537e0f9ce7791ef6fac76f4daa63bf30e29ae873af5db77bb20c9`, the same as in the `SHA256SUMS` of the release.

| file | what | result |
|---|---|---|
| `before-70c2415a-old-0.2.1.txt` | the 8 tests with 0.2.1, before the fix | 2 passed, 6 failed (each waited for a log record that 0.2.1 never writes) |
| `upgrade-old-0.2.1-3a8f9e4d.txt` | the 8 tests with 0.2.1, after the fix | 8 passed; the older build takes 1 record for a delete |
| `upgrade-old-normal-build-3a8f9e4d.txt` | the 8 tests with the normal build of 3a8f9e4d as the older build | 8 passed; it takes 2 records for a delete |
| `s3-tests-3a8f9e4d.txt` | all S3 tests, normal build | 74 passed, 0 failed, 8 NOT RUN (the upgrade tests) |
| `check-workspace-3a8f9e4d.txt` | `cargo check --workspace --all-targets` | exit 0 |
| `repro-empty-delete-old-count.txt` | review point `sync.rs:97`, old count, with a temporary change of the test (not committed) | FAILED: the store is at record 74, the test counted 86 |
| `repro-empty-delete-new-count.txt` | the same, with the fixed count | passed |
| `first-run-old-0.2.1.txt`, `first-run-s3-tests.txt` | the first runs of the fix, before comment changes in the test files | 8 passed; 74 passed, 8 NOT RUN |

The temporary change of the repro: `sync_starts_again_after_a_cleanup` deletes until the list of traces is empty, then writes one trace and asks for the state at the newest log record.
