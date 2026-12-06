# Launch proof campaign: answers-d40cea4

Rows of window `any` run on a busy machine: their answers count, their times are not results.

Commit `d40cea47574c` (t3/launch-proof-campaign); machine Apple M5, 10 cores, 24 GiB; written 2026-12-05T23:52:14+05:30.
PASS 12, LOSS 0, FAIL 0, NOT RUN 58.

A FAIL or NOT RUN row never shows a number. LOSS: every answer checked, a target missed (the numbers are shown).

| window | row | what it proves | status | numbers (only PASS / LOSS) | source |
|---|---|---|---|---|---|
| setup | B0-build: build the binaries of the commit | every row runs the binaries of this one commit | **PASS** | magpie-server sha256 b4c12efc88a89a24; magpie-bench sha256 9f8d8c60a9ab40f1; magpie-scale sha256 c0373d8a3a77aae9; magpie-proof sha256 3b695b5a7fe57f34 | rows/B0-build/binaries.json |
| setup | B0b-stress-tree: magpie-stress in a scratch copy of HEAD | the library stress tool writes its results into its own tree, never into this checkout's results/ | **NOT RUN** |  |  |
| setup | B1-data: data sets of the selected rows (made or cloned; hashed) | every row reads the same hashed data | **NOT RUN** |  |  |
| setup | B2-race-setup: race packages and the race's self-tests | the fair race's own rules hold on this checkout before it runs | **NOT RUN** |  |  |
| 0 | G6-pieces: gate 6: memory pieces on vs off | the pieces claim (disk saved, speed kept) on every data set; it sets the default the race measures | **NOT RUN** |  |  |
| 1 | R1-race-nodocker: the fair race, in-process engines (Docker off) | search, whole-trace and sum speed, load time and disk against the in-process rivals; every answer checked | **NOT RUN** |  |  |
| 1 | C1-trace-queries: claim: whole-trace queries are fast (Q4, Q5, Q7) | Magpie's warm median against the best rival product on each table profile | **NOT RUN** |  |  |
| 1 | C2-sums: claim: sums are fast (Q6) | Magpie's warm median of the sum query against the best rival | **NOT RUN** |  |  |
| 1 | C3-search: claim: full-text search is fast (Q1, Q2, Q3, Q8) | Magpie's warm median of each text query against the best rival | **NOT RUN** |  |  |
| 1 | C4-disk: claim: disk close to Quickwit (L at rest, bar race.disk_bar) | the launch disk bar (docs/LAUNCH.md 15a) on each table profile | **NOT RUN** |  |  |
| 1 | C5-load: load time against the rivals (information; no public claim yet) | Magpie's load time against the fastest rival | **NOT RUN** |  |  |
| 1 | L1-ingest-http-1k: highest sustained ingest, OTLP/HTTP protobuf, 1 KB spans | where the server slows or refuses (clients step up until > stop-share refusals); every accepted span read back | **NOT RUN** |  |  |
| 1 | L1b-ingest-http-50k: highest sustained ingest, OTLP/HTTP, 50 KB spans | the same with the research's typical span size (disk guard per step) | **NOT RUN** |  |  |
| 1 | L1c-sdk-batch-http: an OTel SDK's default export: 512 spans of 50K B in one OTLP/HTTP request, default limits | the default --max-body-bytes takes the default batch of a real SDK with typical LLM spans (ANU-87, D341); every accepted span read back | **NOT RUN** |  |  |
| 1 | L1c-sdk-batch-grpc: the same through OTLP/gRPC (512 spans of 50K B, default limits) | the gRPC door with the same batch | **NOT RUN** |  |  |
| 1 | L2-ingest-grpc-1k: highest sustained ingest, OTLP/gRPC, 1 KB spans | the gRPC door's limit | **NOT RUN** |  |  |
| 1 | L3-ingest-json-messages: ingest, OTLP/HTTP JSON with gen_ai message lists | the JSON door and the message mapping under load (stored text 'user: ...' read back exactly) | **NOT RUN** |  |  |
| 1 | L4-sustained: sustained 1,000 spans/s of 50K B spans for 600 s, durability disk | the edge row: the large tier's rate, every accepted span read back; a shortfall is a LOSS with its numbers | **NOT RUN** |  |  |
| 1 | L4b-peaks: the tier peaks above the sustained rate | each asked rate held for peak_secs, or the shortfall | **NOT RUN** |  |  |
| 1 | L5-under-load-q1: query p50/p99 of the 8 checked queries under ingest (1 query thread) | query latency idle and at each tier peak of ingest; every answer checked in every phase | **NOT RUN** |  |  |
| 1 | L5-under-load-q8: query p50/p99 of the 8 checked queries under ingest (8 query threads) | query latency idle and at each tier peak of ingest; every answer checked in every phase | **NOT RUN** |  |  |
| 1 | L6-lib-ingest-max: the library's highest ingest (magpie-stress ingest-max) | the library door's ceiling | **NOT RUN** |  |  |
| 1 | L10-mask-lib: masking cost in the library (load time, mask off vs on, back to back) | the 'masked on write' claim's price; every answer checked in both | **NOT RUN** |  |  |
| 1 | L10b-mask-server: masking cost through the server (best ingest, mask off vs on) | the same through OTLP: the best step with and without the policy; every span read back | **NOT RUN** |  |  |
| any | L7-bigspan-default: the largest span, default server limits (must accept 30M: the edge row) | sizes up to the body limit accepted, read back byte for byte and found by a word at the end; larger ones refused with a 413 that reaches the client (D341: the rest of the body is read and dropped), nothing stored | **PASS** | largest_accepted_text_bytes 59,999,994; store_bytes_after 51,123,465 | rows/L7-bigspan-default/result.json |
| any | L7g-bigspan-grpc: the largest span through OTLP/gRPC, default limits | the same through gRPC: sizes over the limit refused with RESOURCE_EXHAUSTED, nothing stored | **PASS** | largest_accepted_text_bytes 59,999,994; store_bytes_after 51,123,465 | rows/L7g-bigspan-grpc/result.json |
| any | L7c-lib-bigspan: big spans in the library (magpie-stress bigspan) | the library's own limit | **NOT RUN** (needs the results of B0b-stress-tree (not run)) |  |  |
| any | L8-bigtrace: the largest trace through the server (up to 100,000 spans, the edge row) | every span of the trace written, counted, listed page by page, read back; GET of the whole trace recorded | **PASS** | store_bytes_after 88,141,271 | rows/L8-bigtrace/result.json |
| any | L8b-lib-bigtrace: big traces in the library (magpie-stress bigtrace) | the library's own limit | **NOT RUN** (needs the results of B0b-stress-tree (not run)) |  |  |
| any | L9-tenants: many tenants, --max-open-tenants 100 | tenants step up until refusals or a crash; every tenant's spans read back in its own store only | **PASS** | tenants_dir_bytes_after_stop 269,799,850 | rows/L9-tenants/result.json |
| any | L9b-tenants-high: many tenants, --max-open-tenants 1000 | past the thread room (ANU-88, D342..D346): every acked span visible, no folder left, stop exit 0, every refusal clear with Retry-After; a burst of reads at once past the room may get 503 THREADS (allowed, not required: the server closes the store used longest ago; the 503 itself is F100's Linux run) | **PASS** | tenants_dir_bytes_after_stop 175,151,257 | rows/L9b-tenants-high/result.json |
| any | K1-killsoak-disk: hours of load with kill -9 of the server, durability disk | 0 accepted writes lost over many crashes; restart times | **PASS** | cycles 89; kills 88; kills_with_requests_in_flight 88; restart_ms_after_the_clean_stop 21.5; server_peak_footprint_mb_max_of_cycles 722.7; soak_s 7,200; store_bytes_at_the_end 42,809,692,503 | rows/K1-killsoak-disk/result.json |
| any | K1-killsoak-os: hours of load with kill -9 of the server, durability os | 0 accepted writes lost over many crashes; restart times | **PASS** | cycles 46; kills 45; kills_with_requests_in_flight 45; restart_ms_after_the_clean_stop 13.7; server_peak_footprint_mb_max_of_cycles 613.4; soak_s 3,600; store_bytes_at_the_end 21,668,693,141 | rows/K1-killsoak-os/result.json |
| any | K2-lib-crash: library crash test: kill -9 at random points (disk, os, pieces) | 0 accepted writes lost in the library at every kill point | **NOT RUN** (needs the results of B0b-stress-tree (not run)) |  |  |
| any | K3-lib-soak: library soak (magpie-stress soak) | hours of writes and reads with every count checked | **NOT RUN** (needs the results of B0b-stress-tree (not run)) |  |  |
| any | D1-diskfull: the disk fills up under load (a small disk image) | clear refusals, the server stays up, 0 accepted writes lost, writes accepted again after space is freed (expected to FAIL until branch t3/disk-full-recovery merges) | **PASS** | refused_spans 13,000; refused_traces 1,300; unknown_traces 0 | rows/D1-diskfull/result.json |
| any | S6-bindings: the Node and Python packages answer the 8 queries right | the library doors (Node, Python) on the same data | **PASS** | steps passed 4 | rows/S6-bindings/log.txt |
| any | S7-otel-e2e: OpenTelemetry SDKs end to end (crates/server/e2e) | real OTel SDK exporters into the server | **PASS** | steps passed 1 | rows/S7-otel-e2e/log.txt |
| any | S8-import: magpie-server import: shuffle, import, 8 checks, every span equal | the import door (F40) | **PASS** | checks 8; peak memory MB 256 | rows/S8-import/results/import-small.json |
| 1 | R2-race-docker: the fair race, server engines (Docker on, one container at a time) | the same against the server rivals (ClickHouse, Quickwit, Elasticsearch, GreptimeDB, Postgres, ParadeDB, OpenObserve) | **NOT RUN** |  |  |
| 2 | SC-1M-1K: scale 1M spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-3M-1K: scale 3M spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-1M-5K: scale 1M spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-10M-1K: scale 10M spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-3M-5K: scale 3M spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-1M-25K: scale 1M spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-30M-1K: scale 30M spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-1M-50K: scale 1M spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-10M-5K: scale 10M spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-3M-25K: scale 3M spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-100M-1K: scale 100M spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-3M-50K: scale 3M spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-30M-5K: scale 30M spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-10M-25K: scale 10M spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-10M-50K: scale 10M spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-100M-5K: scale 100M spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-30M-25K: scale 30M spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| aws | SC-1G-1K: scale 1G spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-30M-50K: scale 30M spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-100M-25K: scale 100M spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-100M-50K: scale 100M spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| aws | SC-1G-5K: scale 1G spans x 5K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| aws | SC-1G-25K: scale 1G spans x 25K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| aws | SC-1G-50K: scale 1G spans x 50K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | SC-fit-1K: scale largest that fits spans x 1K B | the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size | **NOT RUN** |  |  |
| 2 | L8c-bigtrace-50k: one trace of 100,000 spans of 50 KB | the edge trace at the research's typical span size | **NOT RUN** |  |  |
| 2 | S3-minio: S3 mode on a local MinIO: writer, read-only reader, requests counted | every accepted span read back from the reader; S3 requests per hour and per GB (the cost table's input) | **NOT RUN** |  |  |
| 2 | R4-race-heavy: the fair race on heavy, in-process engines (Docker off) | the race at the largest generated profile | **NOT RUN** |  |  |
| 2 | R4b-race-heavy-docker: the fair race on heavy, server engines (Docker on, one container at a time) | the same against the server rivals | **NOT RUN** |  |  |
| last | Z-cost: the cost table per company tier (measured inputs + public prices) | what Magpie costs to run per tier, next to each vendor's list price; FAILS if any input is missing | **NOT RUN** |  |  |
