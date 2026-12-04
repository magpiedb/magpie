# Failing first: the new tests on the code of main (bd153b3), 2026-12-04

Each block is the output of the command named, run on the code (or the binary) of main before the fix. Paths of temporary folders are written <tmp>.

## core: cargo test --release -p magpiedb --lib a_lone_surrogate

```
failures:

---- json::tests::a_lone_surrogate_is_read_as_the_replacement_character stdout ----

thread 'json::tests::a_lone_surrogate_is_read_as_the_replacement_character' (<thread>) panicked at crates/core/src/json.rs:364:83:
"cut \ud83d": unexpected end of hex escape at line 1 column 12
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    json::tests::a_lone_surrogate_is_read_as_the_replacement_character

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.02s

error: test failed, to rerun pass `-p magpiedb --lib`
```

## server: cargo test --release -p magpie-server --test server one_odd_value

```
---- one_odd_value_in_otlp_json_touches_only_its_span stdout ----

thread 'one_odd_value_in_otlp_json_touches_only_its_span' (<thread>) panicked at crates/server/tests/server.rs:572:5:
assertion `left == right` failed: {"code":3,"message":"bad OTLP/JSON body: unexpected end of hex escape at line 1 column 2011"}
  left: 400
 right: 200
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    one_odd_value_in_otlp_json_touches_only_its_span

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.70s

error: test failed, to rerun pass `-p magpie-server --test server`
```

## server: OTLP/JSON requests of 21 spans with one odd value, sent to the binary of main

```
old binary (main bd153b3), 21 spans per request, odd span at index 7:
nan -> 400 a value of the wrong type, expected f64
infinity -> 400 a value of the wrong type, expected f64
nonhex_id -> 400 a value that does not fit the request
time_above_2_64 -> 400 a value that does not fit the request
count of 'oldcase' -> {"count":0}  (all 84 spans lost)
```

## import: cargo test --release -p magpie-server --test import an_odd_value

```
assertion `left == right` failed: Report { format: "otlp", files: 1, lines: 1, bytes: 827, spans: 0, scores: 0, skipped_lines: 1, refused: 0, first_problems: [Problem { file: "in.ndjson", line: 1, reason: "not an OTLP/JSON trace request: unexpected end of hex escape at line 1 column 337" }], from: None, to: None, runs: 0, temp_bytes: 0, commits: 0 }
  left: (1, 0, 1, 0)
 right: (1, 2, 0, 1)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    an_odd_value_in_an_otlp_line_touches_only_its_span

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 10 filtered out; finished in 0.93s

error: test failed, to rerun pass `-p magpie-server --test import`
```

## e2e: the real OpenTelemetry JS SDK against the binary of main (MAGPIE_SERVER=<main binary> node crates/server/e2e/run.mjs)

```
e2e: proto: found trace b1b9ee7e8301fae6f7c3a98ac3d9956e by "kumquat", 4 spans, 320+40 tokens
e2e: json: found trace ec73a93c3b5353bba38b9ce916d6811c by "persimmon", 4 spans, 320+40 tokens
e2e: grpc: found trace 91d6b6e01545b7a6f92a6cfb7dd19723 by "rambutan", 4 spans, 320+40 tokens
e2e: span list (4 rows in 2 pages), one span, export (12 lines, chunked) through TLS with the key
e2e: keys: 401 without a key or with an unknown one; a new key works after a reload; 403 for another tenant and for a write
e2e: json: the export of the batch with a cut emoji failed: Bad Request {"code":3,"message":"bad OTLP/JSON body: unexpected end of hex escape at line 1 column 9890"}
e2e: FAIL: json: 0 of the 21 spans of the batch with a cut emoji were stored
```

## auth: cargo test --release -p magpie-server --test auth a_wrong_method

```
assertion `left == right` failed: keys, no key: GET /v1/count: {"error":"server bug: GET /v1/count has no right in auth.rs ROUTES"}
  left: 500
 right: 405
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    a_wrong_method_is_405_with_keys_too

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.65s

error: test failed, to rerun pass `-p magpie-server --test auth`
```

## TLS: cargo test --release -p magpie-server --test tls, with the binary of main

```
test a_certificate_that_ends_soon_is_a_warning ... FAILED
test failed_handshakes_are_logged_once_a_minute ... FAILED
test the_dates_of_a_certificate_are_read ... ok
test a_certificate_that_is_not_valid_now_stops_the_start ... FAILED

failures:
--
thread 'a_certificate_that_ends_soon_is_a_warning' (<thread>) panicked at crates/server/tests/tls.rs:122:9:
soon: magpie-server: store <tmp>/magpie-server-tls-soon-89133/store-soon, 0 spans; no API keys; no price table; no mask policy. OTLP/HTTP and query API on https://127.0.0.1:53844, OTLP/gRPC on 127.0.0.1:53845 (TLS). GenAI mapping v2 (semantic-conventions-ge
magpie-server: stopping
--
thread 'failed_handshakes_are_logged_once_a_minute' (<thread>) panicked at crates/server/tests/tls.rs:167:5:
assertion `left == right` failed: one line in the first minute: magpie-server: store <tmp>/magpie-server-tls-handshakes-89133/store, 0 spans; no API keys; no price table; no mask policy. OTLP/HTTP and query API on https://127.0.0.1:53846, OTLP/gRPC on 127.0
magpie-server: stopping
magpie-server: store closed
--
thread 'a_certificate_that_is_not_valid_now_stops_the_start' (<thread>) panicked at crates/server/tests/tls.rs:101:9:
assertion `left == right` failed: expired: the server must not start: magpie-server: store <tmp>/magpie-server-tls-refused-89133/store-expired, 0 spans; no API keys; no price table; no mask policy. OTLP/HTTP and query API on https://127.0.0.1:53842, OTLP/gR

  left: None
--
test result: FAILED. 1 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.27s

error: test failed, to rerun pass `-p magpie-server --test tls`
```

## command line: cargo test --release -p magpie-server --test cli, with the binary of main

```
test a_wrong_flag_gives_the_reason_and_a_hint ... FAILED
test the_help_says_what_the_server_does ... FAILED
test version ... FAILED
test an_import_into_a_store_it_cannot_open_says_why ... FAILED

failures:
--
thread 'a_wrong_flag_gives_the_reason_and_a_hint' (<thread>) panicked at crates/server/tests/cli.rs:56:9:
assertion `left == right` failed: ["--dir", "<tmp>/magpie-server-cli-flags-11480/x", "--http-addr", "localhost:4318"]: the reason and one hint: magpie-server: --http-addr "localhost:4318": invalid socket address syntax
usage: magpie-server --dir <store directory> | --tenants-dir <directory>
--
thread 'the_help_says_what_the_server_does' (<thread>) panicked at crates/server/tests/cli.rs:80:5:
[--body-timeout 60s] a request body must arrive in this time after its headers (HTTP: 408; gRPC: the whole export, CANCELLED)

--
thread 'version' (<thread>) panicked at crates/server/tests/cli.rs:31:9:
assertion `left == right` failed: --version: magpie-server: --version needs a value
usage: magpie-server --dir <store directory> | --tenants-dir <directory>
--
thread 'an_import_into_a_store_it_cannot_open_says_why' (<thread>) panicked at crates/server/tests/cli.rs:97:5:
magpie-server import: cannot open store <tmp>/magpie-server-cli-import-open-11480/newer: io: <tmp>/magpie-server-cli-import-open-11480/newer/store.json: format version 4294967295, and this build of magpiedb reads format version 13 only. A later build of Magpie wrote it: open it with that build, or a later one. Nothing was changed.. (A server on the same store must be stopped for an import.)

--
test result: FAILED. 0 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.65s

error: test failed, to rerun pass `-p magpie-server --test cli`
```
