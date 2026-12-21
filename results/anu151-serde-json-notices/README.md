# ANU-151: can the three `serde_json` notices reach a Magpie server?

Date: 2026-12-21. One Mac (arm64), other work running. No time was measured. All data is made up (`testdata/query-examples.json` and the bodies in `probe.py`).

The notices are for `serde_json` before 1.0.157: RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659. The release 0.2.1 and `main` up to `78c069d4` have 1.0.154.

| File | What | Result |
|---|---|---|
| `control.txt` | the input of RUSTSEC-2026-0650 on the reader of `serde_json::Value` alone (1.0.154, `raw_value` on, a thread with a 2 MiB stack; `control/`) | 2 to 60 layers: read. 80, 100 and 400 layers: stack overflow, exit 134 |
| `report-0.2.1-release-all.json` | `probe.py` on the server of the GitHub release v0.2.1 (SHA-256 of the tar file `5cc6a9ae…20c9`), no keys | 2,477 requests, the server ended 0 times |
| `report-0.2.1-release-keys.json` | the same server with `--auth keys --public-url`: `/mcp` and `/oauth/register`, inputs under their body limits | 248 requests, ended 0 times |
| `report-main-03f546f2-all.json`, `report-main-03f546f2-keys.json` | the same two runs on the release build of commit `03f546f2` | 2,477 and 248 requests, ended 0 times |

How to run it again: `python3 probe.py <magpie-server binary> <repo root> <an empty work folder>`. The second run of each pair sets `PROBE_KEY`, `PROBE_LAYERS=2,100,200,300`, `PROBE_ALL_SIZES=1` and `PROBE_ROUTES=/mcp,/oauth/register`.

The control: copy `control/Cargo.toml.txt` to `Cargo.toml` and `control/main.rs` to `src/main.rs` in an empty folder, then `cargo run --release -- 100`. The file is not named `Cargo.toml` here, so that no scanner reads the old version in it as a part of Magpie.

The limits are in `docs/FINDINGS.md`, F186.
