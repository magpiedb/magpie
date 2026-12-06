# The fair re-run (ANU-70)

The old table (now `results/TABLES-old-laptop.md`; the tables of the fair race on AWS are `results/TABLES.md`) gave some rivals settings their own docs do not recommend. The harnesses below were changed so that each rival runs with its best documented settings for the version it pins. Each change has its doc link next to it in the harness and in the `settings` text of the result. The research that started it: `docs/market/9-rival-settings.md`; the preparation of the run (versions, caches, disk boundaries, the checklist): the ANU-70 research report of 2026-12-03 (sections 2 to 6). Nothing here is a result: the only times and sizes in this file are the ESTIMATES of "Before the timed window" (from untimed runs, to plan a window).

The first fair harness wrote two disk numbers, `disk_live_bytes` and `disk_store_bytes`. They mixed allocated blocks, relation sizes, used pages and parts of folders, so they do not compare between engines: no disk ranking may be made from them. The harnesses now write the three sizes of "Disk" below; files that have only the old fields keep their old labels in the tables (`bench/report.mjs`).

## What to run

On a quiet machine (AGENTS.md Rule 2): AC power, no build, no test, no other agent.

```sh
pnpm install --frozen-lockfile      # root package.json + pnpm-lock.yaml: DuckDB 2.0.1 (@duckdb/node-api 2.0.1-r.1), LanceDB 0.41.0
bench/run-fair.sh dev all           # first: every answer must be correct and the manifest publishable (exit 0)
bench/run-fair.sh small all
bench/run-fair.sh heavy all
RESULTS=$PWD/results/fair node bench/report.mjs small
```

The full timed race (every data set of the plan, both lanes), the checks before it and how to resume after a stop: "Before the timed window" below.

- Results go to `results/fair/` (not `results/`): the old files stay as they are, and one table holds only runs made back to back in one session (F21).
- `all` runs Magpie and the in-process engines with Docker off, then starts Docker Desktop if it is off and runs the server engines one container at a time. The runner never stops Docker: it is shared with other sessions and their containers (quit it yourself when no one needs it). `nodocker` and `docker` run one half.
- Order: Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB; then ClickHouse, Quickwit, GreptimeDB, Postgres, ParadeDB, Elasticsearch, Doris, OpenObserve. `ONLY="sqlite duckdb:fts-art"` plans only those steps (the manifest records it).
- **A clean environment per step** (`bench/fair-step.mjs` `ENV_ALLOW`): each step starts with `env -i` and an explicit list (`PATH`, `HOME`, the toolchain the runner built with: `CARGO_HOME`, `RUSTUP_HOME`, `RUSTUP_TOOLCHAIN`; the frozen Docker: `DOCKER_HOST`, `DOCKER_CONFIG`, `DOCKER_CERT_PATH`, `DOCKER_TLS_VERIFY`, `FAIR_DOCKER_ID`; the run's own settings, the lane, the latest-lane images). A setting of the shell that started the run (`MAGPIE_MASK`, `CH_URL`, `PIECES`, `MAGPIE_BENCH_RUNS`, ...) cannot reach a harness. The manifest also checks that each result's engine, profile and variant are the planned step's (`IDENTITY`). The ClickHouse harness takes no endpoint from the environment (`CH_URL` is refused) and, before any statement, checks that the server is the container its run.sh started (`hostName()` = the first 12 characters of the container id).
- Old stores and containers: nothing that existed before a run is touched. Old stopped containers (`tracestore-<engine>`) and old store folders (`bench/<engine>/.data/<profile>-<variant>`, `index/...`) stay as they are; remove yours by hand.
- A real data set (`real-*`) or `PRIVATE=1`: the harness output goes to `data/<profile>/run-fair-raw.log`, not to `results/`; the results log has the step lines with the sha256 and size of each step's output.

## Before the timed window

Written 2026-12-04/05 from the untimed runs of those days (`FAIR_UNTIMED=1`, result files in `/tmp`, never in `results/`). Every length here is an ESTIMATE, not a result: the untimed runs ran on a shared machine (other sessions built and tested Rust; each step started only under a 1-minute load of 12), with the Docker VM at 4 CPUs and 6 GB and the lane at `SERVER_MEM=5g SERVER_CPUS=4`. Magpie was built from `main` at `ed36fa5` (store format 14, packed files).

### Once, before the window (a busy machine is fine; each heavy line through `$HOME/magpie-work-notes/slot.sh` while other sessions run)

```sh
pnpm install --frozen-lockfile                                  # DuckDB 2.0.1, LanceDB 0.41.0
(cd bench/lanes/latest && pnpm install --frozen-lockfile)       # the latest lane: LanceDB 0.42.1
for p in dev small heavy; do node bench/gen.mjs $p; done        # 0 s, 13 s, 39 s on 2026-12-04; the same bytes every time on this Mac
# real-wildchat (real text, git-ignored): bench/real/convert.mjs (bench/real/README.md), or an APFS clone of a copy
# another checkout has (no space used):
#   mkdir -p data/real-wildchat && cp -c -p <checkout>/data/real-wildchat/{spans.ndjson,truth.json} data/real-wildchat/
for p in dev small heavy real-wildchat; do node bench/q4-ref.mjs $p; done   # the Q4 reference (run-fair.sh makes it when missing)
for p in dev small heavy; do node bench/extra.mjs $p data/$p; done          # Magpie's Q12..Q23 (run-fair.sh makes it when missing)
# Every image of both lanes, by digest. An EMPTY Docker config: on 2026-12-04 every `docker pull` hung on Docker's
# credential helper (`docker-credential-desktop get`); public images need no login.
mkdir -p /tmp/dockercfg && echo '{}' > /tmp/dockercfg/config.json
for i in $(node bench/fair-manifest.mjs images clickhouse: quickwit: greptimedb: postgres: paradedb: elasticsearch: doris: openobserve:) \
         $(LANE=latest node bench/fair-manifest.mjs images postgres: greptimedb:); do
  DOCKER_CONFIG=/tmp/dockercfg DOCKER_HOST=unix://$HOME/.docker/run/docker.sock docker pull "$i"; done
node bench/fair-test.mjs && python3 -I bench/fair_test.py      # self-tests (no data needed)
```

The data files of 2026-12-04 (sha256 of `spans.ndjson`): dev `0acdb033...d05d0a4`, small `52685f77...abaf2d9`, heavy `0ded955c...a740ad28c`; `bench/gen.mjs` made the same bytes as the copy in another checkout (all three compared). Each manifest hashes every input again.

### Right before the window: the checks

1. Power: `pmset -g batt` says `AC Power` (the runner refuses otherwise).
2. Nothing else runs: no other session, build, test or agent (Rule 2). `ls ~/magpie-work-notes/slots/` is empty, `docker ps` shows no container, and `sysctl -n vm.loadavg` stays under 2 for a few minutes. The runner checks a part of it itself (review F1): each timed step starts only under a load of 2 (its reading is in the step record, and the manifest refuses one at 2 or more), and the Docker part refuses to start while any container runs.
3. Free disk: `df -h /` shows at least 50 GB free. Estimate: the largest store of one step was 6.3 GB on `small` (Postgres `gin-stored`, allocated bytes); scaled to `heavy` by its bytes, about 27 GB; the data of `heavy` is 5.2 GB; each step's store is deleted after its step.
4. Memory: `memory_pressure | tail -1` over 70% free before the Docker part.
5. Docker Desktop: OFF for the in-process part (`nodocker` refuses a running Docker), then ON for the server part with the default lane (decision of 2026-12-05: nothing else runs in the window, and it is the fair setting for the rivals): `SERVER_MEM=6g SERVER_CPUS=8`, so the Docker VM is set to 8 CPUs and 8 GB (Settings > Resources); the runner checks that the VM has at least the CPUs and more memory (`docker info -f '{{.NCPU}} {{.MemTotal}}'`). The untimed runs used `SERVER_MEM=5g SERVER_CPUS=4` (the no-hang limit of that day): the step times below come from that lane.
6. Every image of the plan is on Docker: the runner checks it (`node bench/fair-manifest.mjs images ...`, "Once, before the window").
7. `FAIR_HEAVY_WRAP`, `FAIR_UNTIMED` and the gate's limits (`FAIR_TIMED_MAX_LOAD`, `FAIR_MIN_FREE`) are NOT set: a timed run with a wrapper or other limits is not publishable (`HEAVY_WRAP`, `QUIET_GATE_CHANGED`). The shell's `node -v` is the Node of the untimed runs (v24.11.0: its SQLite is 3.50.4; under `slot.sh`, zsh put Homebrew's Node 25 first).

### How long (ESTIMATES from the untimed runs, not results)

Wall time of each step (load, the at-rest stop and measure, the restart, the 8 runs of each query) on the shared machine of 2026-12-05. `dev` and `small` ran; `heavy` did NOT run: its column is the `small` time times 4.20 (its bytes over small's), a guess for planning only (OpenObserve's wait for its statistics, up to 21 min, does not scale). `real-wildchat` ran for every engine (Postgres and ParadeDB stop at once on it: see the command).

| step | dev | small | heavy (scaled, NOT run) | real-wildchat |
|---|---:|---:|---:|---:|
| magpie:zstd9-b1048576 | 6 s | 2.1 min | ~8.8 min | 2.4 min |
| sqlite:fts5-disk | 3 s | 81 s | ~5.7 min | 3.5 min |
| sqlite:fts5-os | 2 s | 1.6 min | ~6.5 min | 2.3 min |
| sqlite:fts5c0-disk | 3 s | 86 s | ~6.0 min | 90 s |
| sqlite:fts5c0-os | 2 s | 3.5 min | ~14.6 min | 78 s |
| duckdb:fts-art-full | 5 s | 23 s | ~1.6 min | 18 s |
| duckdb:fts-art | 2 s | 20 s | ~86 s | 14 s |
| duckdb:fts | 2 s | 24 s | ~1.7 min | 17 s |
| duckdb:scan-art | 1 s | 28 s | ~1.9 min | 21 s |
| duckdb:scan | 1 s | 31 s | ~2.1 min | 17 s |
| duckdb:mastratext | 1 s | 74 s | ~5.1 min | 2.2 min |
| tantivy:fair-lz4 | 9 s | 3.5 min | ~14.7 min | 36 s |
| tantivy:fair-zstd | 4 s | 2.7 min | ~11.3 min | 38 s |
| tantivy:default | 4 s | 3.1 min | ~13.1 min | 45 s |
| tantivy:merged1 | 3 s | 3.8 min | ~15.8 min | 2.2 min |
| tantivy:shuffled | 4 s | 2.9 min | ~12.3 min | 1.8 min |
| tantivy:ordered | 2 s | 4.8 min | ~20.1 min | 2.9 min |
| lancedb:default | 7 s | 39 s | ~2.7 min | 34 s |
| chdb:textindex-fsync | 41 s | 22 s | ~1.6 min | 17 s |
| chdb:textindex | 2 s | 23 s | ~1.6 min | 15 s |
| chdb:textindex-zstd3 | 2 s | 24 s | ~1.7 min | 16 s |
| chdb:textindex-frozen | 2 s | 33 s | ~2.3 min | 24 s |
| clickhouse:textindex-pos | 25 s | 9.8 min | ~41.1 min | 46 s |
| clickhouse:textindex | 23 s | 5.1 min | ~21.3 min | 1.8 min |
| clickhouse:mastra | 18 s | 8.6 min | ~36.1 min | 3.6 min |
| quickwit:default | 26 s | 4.7 min | ~19.8 min | 1.7 min |
| greptimedb:fulltext-sync | 22 s | 7.0 min | ~29.3 min | 4.7 min |
| greptimedb:fulltext | 17 s | 3.4 min | ~14.1 min | 7.5 min |
| postgres:gin | 15 s | 3.9 min | ~16.5 min | 23 s |
| postgres:gin-stored | 14 s | 5.5 min | ~23.0 min | 23 s |
| paradedb:bm25 | 15 s | 2.5 min | ~10.7 min | 41 s |
| elasticsearch:default | 66 s | 11.9 min | ~50.1 min | 8.2 min |
| elasticsearch:best_compression | 41 s | 3.4 min | ~14.1 min | 18.2 min |
| doris:inverted | 59 s | 76 s | ~5.3 min | 1.7 min |
| openobserve:fts | 1.6 min | 5.3 min | ~22.2 min | 5.1 min |
| latest: lancedb:default | 11 s | 34 s | ~2.4 min | 29 s |
| latest: greptimedb:fulltext-sync | 25 s | 48 s | ~3.4 min | 5.8 min |
| latest: greptimedb:fulltext | 25 s | 2.2 min | ~9.1 min | 2.5 min |
| latest: postgres:gin | 23 s | 4.2 min | ~17.8 min | 8 s |
| latest: postgres:gin-stored | 24 s | 4.1 min | ~17.4 min | 5 s |

Sums of the steps (estimates; add a few minutes per invocation for the builds and the gate): pinned in-process: dev 2 min, small 36 min, heavy about 2.5 h (scaled), real-wildchat 25 min; pinned servers (Doris included; Postgres and ParadeDB stop at once on real-wildchat): dev 7 min, small 72 min, heavy about 5 h (scaled), real-wildchat 55 min; the latest lane: 20 min without heavy, about 50 min more with it. The whole plan is about 12 hours with `heavy`, about 3.5 to 4 hours without it, on this lane. `STEP_SECONDS` (4 h per step) is far above every step.

### The command (both lanes, every data set of the plan)

The plan (decision of 2026-12-05): the first window runs `dev` (a correctness gate: every answer right, manifest publishable), `small` (the table) and `real-wildchat` (the second data set of the launch's disk comparison; a real data set: its harness output goes to `data/real-wildchat/run-fair-raw.log`, never to `results/`). Doris runs apart, in its own results folder: its image stops FE and BE with SIGKILL (`entry_point.sh` at `4.1.5-release`: `stop_be.sh` and `stop_fe.sh` without `--grace`), so its step can never pass `UNCLEAN_SHUTDOWN` and would make every manifest it is in NOT publishable. The latest lane runs only the engines whose version it changes (Postgres 19.0, GreptimeDB v1.3.2, LanceDB 0.42.1): every other engine is the same version as in the pinned lane.

```sh
# Window 1 (about 3.5 to 4 h on the untimed lane). Docker Desktop OFF. All in-process parts first, so Docker starts once.
for p in dev small real-wildchat; do bench/run-fair.sh $p nodocker || break; done
for p in dev small real-wildchat; do LANE=latest ONLY=lancedb bench/run-fair.sh $p nodocker || break; done
# Docker Desktop ON: 8 CPUs, 8 GB (check 5); no container may run (the runner refuses).
S="clickhouse quickwit greptimedb postgres paradedb elasticsearch openobserve"
for p in dev small; do ONLY="$S" bench/run-fair.sh $p docker || break; done
ONLY="clickhouse quickwit greptimedb elasticsearch openobserve" bench/run-fair.sh real-wildchat docker   # no Postgres, no ParadeDB: below
for p in dev small; do LANE=latest ONLY="postgres greptimedb" bench/run-fair.sh $p docker || break; done
LANE=latest ONLY=greptimedb bench/run-fair.sh real-wildchat docker
for p in dev small real-wildchat; do RESULTS=$PWD/results/fair-doris ONLY=doris bench/run-fair.sh $p docker; done   # never publishable today
# Quit Docker Desktop at the end. Tables: RESULTS=$PWD/results/fair node bench/report.mjs small

# Window 2 (heavy, about 8 h scaled): the same checks, then
bench/run-fair.sh heavy nodocker && LANE=latest ONLY=lancedb bench/run-fair.sh heavy nodocker
ONLY="clickhouse quickwit greptimedb postgres paradedb elasticsearch openobserve" bench/run-fair.sh heavy docker
LANE=latest ONLY="postgres greptimedb" bench/run-fair.sh heavy docker
RESULTS=$PWD/results/fair-doris ONLY=doris bench/run-fair.sh heavy docker
```

Postgres and ParadeDB cannot load `real-wildchat`: 4 of its 454,445 spans hold the character U+0000 (`grep -c '\\u0000' data/real-wildchat/spans.ndjson`), which a Postgres text value cannot hold (error 22021, "invalid byte sequence for encoding UTF8: 0x00"; seen in the untimed run of 2026-12-05). Changing the text for one engine would break "the same data", so they are left out of that data set (`small` and `heavy` have no such character; `real-swe-smith` has 260 spans with it).

`|| break`: a profile that fails stops the larger ones after it (read its manifest first). Each invocation writes `$RESULTS/manifest-<profile>-<part>.json` and `steps-<profile>-<part>.ndjson`; a second invocation of the same profile and part in the same folder overwrites them.

### After a stop: clean up and resume

- What ran: `$RESULTS/steps-<profile>-<part>.ndjson`, one line per step (`code` OK or a failure code), and the runner's `containers:` / `root:` records.
- Leftovers: an interrupted step stops its whole process group (`bench/fair-step.mjs`), and each harness's EXIT trap removes its containers (by their cidfile ids) and its run root. If the runner itself was killed, check by hand: `docker ps -a --filter label=magpie.fair.run=<run id>` must be empty (a check only: never remove by label), and no `bench/*/.data/run-*` folder may hold a `.fair-run` file with the run id. For a root that is left: `bash -c '. bench/lane.sh && lane_rm <root>'` (its containers, by their cidfile ids), then `rm -rf <root>`.
- Resume: run only the steps that did not pass, into a NEW results folder: `RESULTS=$PWD/results/fair-resume-<date> ONLY="<harness:variant> ..." bench/run-fair.sh <profile> <part>`. The stopped part's manifest stays NOT publishable (its `NOT_RUN` steps). A table may join the two folders only when both ran back to back in one quiet session (F21); otherwise run the whole part again.
- The gate stopped the run (`NOT QUIET` in the log): something else runs. Find it, stop it, and start the part again.

## On one EC2 machine (Linux), 2026-12-05

The race can run on a dedicated cloud machine instead of the laptop (Anurag's yes of 2026-12-05): `bench/ec2/fair.sh` (the safe setup of `bench/ec2/aws.sh`, F95): us-east-1, ONE on-demand m7gd.4xlarge (16 vCPU Graviton3, 64 GiB, 950 GB local NVMe), no inbound port (Systems Manager only), a role that reads `fair-aws/<run>/in/` and writes `fair-aws/<run>/out/` of the test bucket and nothing else, terminate on shutdown and a 10-hour dead-man switch, `down` deletes everything and writes its proof. `bench/ec2/fair-user-data.sh` gives the machine the laptop's tools (Node 24.11.0 with SQLite 3.50.4, pnpm 10.33.0, uv 0.11.29, Python 3.12 for chDB, rustc 1.99.1), Docker (native, its data on the NVMe disk, `vm.max_map_count` 2000000 for Elasticsearch and Doris), the code as a git bundle (no GitHub token on the machine), the data sets (`bench/gen.mjs` with the macOS word list: the same bytes as the laptop's, checked by sha256; real-wildchat through the private bucket, deleted at the end) and every pinned image by digest (the same linux/arm64 images as on the Mac).

What changes on Linux (`bench/fair-host.mjs`, fail closed; tests LX in `bench/fair-test.mjs`):

- The power check: no battery at all (`/sys/class/power_supply` must be readable and hold no supply of type Battery): a server. A Linux laptop is refused.
- The gate reads `/proc/loadavg` and `MemAvailable` of `/proc/meminfo`; the rule is the same (a timed step starts under a 1-minute load of 2).
- Docker is a service there, not a VM: the in-process part needs no container running (`docker ps -q` empty, and a `docker ps` that fails is refused) instead of Docker off. The docker part needs the same, as on the Mac.
- The manifest names the machine: `host.machine` (the EC2 instance type, the Mac model), `host.platform`, `host.power`.
- The result notes say what is true where the run was: a Docker engine's fsync is the host kernel's on a bind mount of the local disk (no VM, no virtiofs); SQLite's `fullfsync`, DuckDB's `fsync_mode=FULL`, Rust's `sync_data` and Magpie's syncs are `fsync`/`fdatasync` on Linux (`F_FULLFSYNC` exists only on macOS).
- The server lane is the harness default, `SERVER_MEM=6g SERVER_CPUS=8` per container, on a machine of 16 vCPU and 64 GiB: no VM sits between Docker and the machine. The in-process engines run with no cap, as on the laptop. Embedded and server engines stay two groups.
- Results: `results/fair/<machine>-<date>/` (pinned lane), `results/fair-latest/<machine>-<date>/`, `results/fair-doris/<machine>-<date>/`. A run on one machine type compares only with runs on the same type, back to back (F21).
- **Magpie alone again later** (when gate 6 decides the default of `pieces`), on the same machine type, with the rivals' files of the race kept: `BRANCH=<the branch with the new Magpie> bench/ec2/fair.sh up`, `wait-ssm`, then on the machine, in `/mnt/nvme/magpie`, for each profile: `ONLY=magpie RESULTS=$PWD/results/fair/m7gd.4xlarge-<date> bench/run-fair.sh <profile> nodocker` (dev first, then small, real-wildchat, heavy), `fetch`, `down`. The new Magpie files and the old rival files are then two sessions on two machines of one type: a table that joins them says so (F21: runs back to back in one session compare best).
- **Pieces on** (before gate 6, not the default): `run-fair.sh` keeps `PIECES` out of a step's environment, so a pieces-on Magpie run is the harness alone, behind the gate by hand: `node bench/fair-quiet.mjs wait && PIECES=1 FAIR_PREBUILT=1 RESULTS=<dir>/extra-pieces-on bench/magpie/run.sh <profile> zstd9-b1048576` (no fair manifest; the folder says so).

## How a run is kept clean (`bench/run-fair.sh`)

- **Builds first.** Magpie, Tantivy and the chDB venv are built before the first step; the harnesses then skip their own build (`FAIR_PREBUILT=1`). DuckDB's `INSTALL fts` runs before its load timer; `LOAD fts` is timed.
- **One step, one process group** (`bench/fair-step.mjs`). Each step leads a new process group. At `STEP_SECONDS` (default 4 h: a safety cap, not a planned time) the whole group gets SIGTERM, then SIGKILL after the grace time (20 s); exit 124. An interrupt of the supervisor (SIGINT, SIGTERM) starts the same stop at once (exit 130/143, code `INTERRUPTED`): a leader that ignores the signal cannot hold the step. A process still in the group after the harness ended is a failure (exit 125) and is stopped; if it cannot be stopped (exit 126) the run stops. Before this, the time limit reached the harness's shell only: a child that ignores SIGTERM lived on into the next step (shown with the old `perl alarm` line on 2026-12-03). Nothing is killed by name or pattern: several sessions share this Mac.
- **Containers: by the id of their own `docker run` only** (`bench/lane.sh`). Every `docker run` writes its container id into a cidfile of the run root (`--cidfile`). A container is removed only by such an id: never by a name, a label or a listing; containers have no fixed name. Removal is checked per id (`docker ps --filter id=...` must succeed and be empty); a failed check is a failed cleanup, never "clean": the harness exits 97 and keeps its run root (a container may still use it). The Docker daemon is never stopped.
- **One Docker for the run** (review TM1; `bench/run-fair.sh` `docker_freeze`). Before the first server step the runner resolves the Docker endpoint once (`docker context inspect`) into `DOCKER_HOST`, unsets `DOCKER_CONTEXT`, and keeps the daemon's id (`docker info`) in `FAIR_DOCKER_ID`. The preflight, every step, `rest` and the cleanup after a step all use that one endpoint; `lane_record` and `lane_rm` refuse another daemon (a container id that is not on another daemon proves nothing), and each container record has the daemon's id and endpoint (`runtime.container.docker_vm`). `DOCKER_HOST` and `DOCKER_CONTEXT` both set: the run is refused.
- **One run root per invocation** (`bench/lane.sh` `fair_root_start`). Every harness invocation, by hand or in a fair run, makes its own fresh folder with `mktemp` (`bench/<engine>/.data/run-XXXXXXXX`) and keeps its path in memory; the store, the state files, the logs and a run token are inside it. Its EXIT trap (`fair_exit`, the harness's status passed in) removes the containers of its cidfiles, then deletes that root and only it (`KEEP_STORES=1` keeps it; then remove it by hand). Nothing that existed before is reused, taken over or deleted. The Rust binaries refuse a store folder that exists (they never delete one). In a fair run the harness writes its root's path into a report file; after the step the runner removes the containers of that root's cidfiles and the root itself if the harness's trap did not (a step killed at its time limit), and records both (`containers:<step>`, `root:<step>`).
- **The quiet gate** (`bench/fair-quiet.mjs`, 2026-12-04: the laptop has hung hard under load). Before each step (an engine start and a load) the runner waits while the 1-minute load (`sysctl -n vm.loadavg`) is 12 or more or the free memory of `memory_pressure` is 40% or less; it checks every `FAIR_QUIET_POLL` s (30) and writes one `waiting before <step>` line per check into the log. After `FAIR_QUIET_MAX_WAIT` s (1800) it stops the run (`NOT QUIET`; then quit Docker Desktop by hand: the runner never stops it). A value it cannot read counts as busy. It reads the load twice: before the step asks for a heavy-job slot (no slot held while it waits), and again inside the slot just before the step (`fair-quiet.mjs wait ... -- <step>`): a slot can come free minutes after the first check. A step the second gate never started has no step record, and the run stops. The wait is between steps, outside every timer. The limits (review F1 of 926e036): a TIMED run waits for a load under `FAIR_TIMED_MAX_LOAD` (2, Rule 2); the reading that let each step start is in its step record (`gate`), and the manifest refuses a timed step that started at 2 or more (`BUSY_AT_START`) or has no reading (`NO_GATE_RECORD`), and a timed run whose limits are not the defaults (`QUIET_GATE_CHANGED`). An untimed run (`FAIR_UNTIMED=1`) waits for a load under `FAIR_MAX_LOAD` (12, the no-hang limit). The Docker part of a timed run refuses to start while any container runs (`docker ps -q` not empty, or `docker ps` failing).
- **A shared heavy-job slot** (optional, 2026-12-04). `FAIR_HEAVY_WRAP=<command>` runs each build and each step's supervisor under that command, after the quiet gate: on this Mac `FAIR_HEAVY_WRAP=$HOME/magpie-work-notes/slot.sh` (at most 4 heavy jobs of all sessions at once, each started only under a load of 24). The manifest records it (`heavy_wrap`) with the gate's limits (`quiet_gate`), and a timed run with it is not publishable (`HEAVY_WRAP`: it means other sessions run). Unset in a timed window: nothing else runs then.
- **An untimed check of answers** (`FAIR_UNTIMED=1`, 2026-12-05). The in-process part may then run while another session uses Docker, and the gate's limit is the no-hang one (12). The manifest records `untimed` and is never publishable (`UNTIMED`). It needs its own `RESULTS`, outside `results/` (review F3 of 926e036: its files would replace timed ones of the same name, and `bench/report.mjs` reads no manifest); the runner refuses no `RESULTS` or one under `results/` (the path resolved, links followed).
- **No pull inside a step.** The docker part lists the images of the plan (`node bench/fair-manifest.mjs images <steps>`, from the lane) and refuses to start when one is not on the run's Docker (exit 2). A pull is network time, and on this Mac `docker pull` hung on Docker's credential helper (`docker-credential-desktop get`, 2026-12-04).
- **Exit 1** when an answer is wrong, a query fails or is missing, a step fails, times out or leaves a process, or a check of the manifest fails.

### The manifest (`bench/fair-manifest.mjs`)

`$RESULTS/manifest-<profile>-<part>.json`, written before the first step and completed after the last. Hashes, counts and fixed codes only: never a text of a data set.

- Inputs first: the runner makes every input the plan reads (the extra data of Magpie's Q12..Q23, `bench/extra.mjs`) BEFORE `begin`; `begin` refuses to start when one is missing, and a harness never makes an input in a fair run.
- `begin`: run id, git commit (and whether the tree had changes), host (OS, CPUs, memory, power line of `pmset`), tools (Node and the SQLite it bundles, pnpm, rustc, the chDB venv's Python, Docker), the server lane, the required inputs and every input (`spans.ndjson`, `truth.json`, `q4-ref.ndjson`, `extra.ndjson`, `truth-extra.json`: sha256, bytes, lines), the sha256 of every harness and config file of `bench/` and of the lock files (`config_sha256` over all), and the planned steps. The runner exports the run id and `config_sha256`; every result file carries them (`fair_run`).
- `finish`, fail-closed: for each planned step, its exit code and fixed failure codes, the sha256 of its result file and the status of each query. `publishable: true` only when every planned step exited 0 and its result file passes `checkResult`:
  - the result belongs to THIS run and step: `fair_run.run_id` and `fair_run.config_sha256` are the manifest's (an old file of the same name is refused), and its engine, profile and variant are the planned ones;
  - the load: an ingest time, and the raw bytes of the hashed `spans.ndjson`;
  - every expected query is there: Q1..Q8, and Magpie's Q12..Q23 (not on a real data set); `ok`, or `unsupported` only where `ALLOWED_UNSUPPORTED` says (LanceDB Q6), or `ALLOWED_UNSUPPORTED_IF` on a data set where its condition holds (OpenObserve Q7 where the truth's Q7 count is 0: no span has an error, so its schema has no `error` field and its SQL refuses the filter); each ok query has a cold time and exactly 7 warm times, finite and not negative; Magpie ran 8 repetitions (`runs_per_query`, `runs_per_query_extra`);
  - the disk contract: the first snapshot at rest with its lifecycle record (load process exited; a server's container stopped, the container of this result, and its shutdown clean: `UNCLEAN_SHUTDOWN` otherwise, see "Disk"), an `after-queries` snapshot, every snapshot complete with its real sizes, L either a size with its exact flag and method or null with a reason; the sizes only in the snapshot (top-level copies, where a file has them, must be equal: `HEADLINE_MISMATCH`);
  - `durability` with its note; the cache evidence of its engine (`CACHE_EVIDENCE`: every named key, each value read back as asked, a hit counter that did not move; an empty object is no evidence); the runtime record (a server: the container id, image id, repo digests, the Docker daemon's id, and the memory, swap and CPU limits of the lane as Docker applied them; an engine in process: the peak RSS); the version of the plan (review TM2: a server's `image_ref` and LanceDB's package version must be the ones `plannedVersions` built from the lane; else `VERSION_NOT_PLANNED`);
  - for a real data set or `PRIVATE=1`, no needle of the truth in a result file (a common word can give a false alarm: then check the file by hand);
  - and for the run: the runner checks the plan needs, each recorded and passed (`containers:<step>` OK and `root:<step>` OK, or KEPT with `KEEP_STORES=1`; a missing record counts as a failure, and a record that cannot be written stops the run), every required input hashed at `begin` and unchanged (size and time), and the harness and config files still the hashed ones.
- Codes: `OK`, `EXIT_<n>` (97 = a failed cleanup), `TIMEOUT`, `INTERRUPTED`, `LEFTOVER_PROCESSES`, `CLEANUP_FAILED`, `MISSING_RUNNER_CHECK`, `NO_ROOT`, `ROOT_NOT_OURS`, `ROOT_NOT_REMOVED`, `KEPT`, `NOT_RUN`, `MISSING_RESULT`, `BAD_RESULT_JSON`, `STALE_RESULT`, `IDENTITY`, `QUERY_<id>_MISSING`, `QUERY_<id>_FAIL`, `QUERY_<id>_TIMES`, `REDUCED_RUNS`, `UNSUPPORTED_NOT_ALLOWED_<id>`, `NO_INGEST_TIME`, `RAW_BYTES`, `NO_DISK_CONTRACT`, `DISK_PHASES`, `DISK_INCOMPLETE`, `UNCLEAN_SHUTDOWN`, `HEADLINE_MISMATCH`, `NO_DURABILITY`, `NO_CACHES_CHECKED`, `NO_CACHE_EVIDENCE`, `NO_RUNTIME`, `VERSION_NOT_PLANNED`, `PRIVATE_TEXT`; for a timed run `BUSY_AT_START`, `NO_GATE_RECORD`, `HEAVY_WRAP`, `QUIET_GATE_CHANGED`; `UNTIMED` for a run with `FAIR_UNTIMED=1`.

## Disk: three sizes (`bench/fair-disk.mjs`, contract `fair-disk-4`)

Every result file (Magpie's too) has three sizes, each on its own, never folded into one number:

| field | name | what it counts |
|---|---|---|
| `folder_file_bytes` | W | the lengths (`st_size`) of every regular file under the store's roots: data, WAL, metadata, caches, logs, old files, leftovers. Each inode once; symlinks not followed. |
| `folder_allocated_bytes` | A | what the host file system allocated for the same roots: one `du -sk` over all roots (macOS host, APFS; for a server: the host side of the bind mount, not the Docker VM disk). |
| `published_file_bytes` | L | the engine's live data: the files its manifest or catalog names now. `published_exact: true` = file lengths of named files; `false` = a figure of the engine's API (a proxy). `null` with a reason when not established. |

- **Roots.** One folder per variant, and every folder the engine writes to is under it (a server: every bind mount, also log folders where the image writes logs to files). Nothing of the benchmark is inside: state files (`<store>.ingest.json`), lane records (`<store>.lane.json`), logs and results are next to it. Binaries, images, dependencies and input data are outside for every engine. What stays outside on purpose (a log to stdout) is in the snapshot's `boundary`.
- **One state for every engine (the rule): at rest after a clean shutdown.** The headline snapshot is `at-rest`: the load is done (indexes, compaction, checkpoint, publication; chDB also waits for its background merges, inside the load time), the load process has EXITED (a native engine: every writer and connection closed with it), and a server's container is STOPPED cleanly. Only then is the folder measured, by a separate process: `node bench/fair-disk.mjs rest` (run.sh `fair_rest`), which refuses while the load process (its pid in the state file) still runs. A server's container `rest` stops itself (`docker stop -t 300`: the image's stop signal, SIGKILL at the end of the 300 s) and records the real outcome (review TB3): `lifecycle: {load_process: exited, server: stopped|none, shutdown: {running_before_stop, exit_code, oom_killed, error, stop_ms, stop_timeout_s}}`; a container that still runs, or a Docker that cannot be asked, is refused. The gate accepts only a clean shutdown (`cleanStop`): the server ran until the stop, stopped before the SIGKILL, was not OOM-killed, Docker gave no error, and the exit code is 0, or 143 for Elasticsearch (its JVM exits 128+15 after its shutdown hooks). Doris has no clean stop (its image's `entry_point.sh` stops FE and BE with SIGKILL), so no Doris result is publishable until it gets one. A harness cannot write an at-rest snapshot itself. Then the queries start fresh: a new process, a server started again (this is the process-cold first query). The load writes only a rest plan (what to measure and how). `after-queries` (server running) is an extra, labelled observation; no open-state snapshot is kept. `diskFields` refuses another headline; the manifest checks the lifecycle record (`DISK_PHASES`); `bench/report.mjs` shows W, A and L only for this state (`-` for any other), read from the snapshot.
- **Breakdown.** W by kind: `data`, `wal`, `metadata`, `cache`, `logs`, `temp`, `trash`, `other`, with bytes and files each (`by_kind`). The rules are per engine (`RULES` in `bench/fair-disk.mjs` for the engines in process; in each server harness for the others).
- **A folder that holds still, and L in the same walk.** Each attempt walks the roots, runs `du`, measures L, and walks again; the two walks must have seen the same folder (every path, device and inode, size and modification time). A change means a new attempt, 1 s later, at most 5; a folder that never holds still is `UNSTABLE`. - **L from the stopped store** (review TB2). A list of live files read from a running server before its stop is not used: a merge can publish new files during the stop and keep the old ones on disk, and then every old file still exists and the folder holds still. A rest plan gives either `named_files` (the files a load named after it had closed its store: nothing writes it later) or where the STOPPED store's own metadata lists its live files, read by `rest` inside the same attempt as W and A: `mergetree` (the table folders of ClickHouse and chDB: a part folder is live unless another part folder contains it, the rule ClickHouse applies when it loads a table) or `quickwit` (the Published splits of the index's `metastore.json`). A named file that is gone or metadata that cannot be read gives L null with the reason. At rest the folder does not change; the stability check stays as a guard.
- **Fail closed.** A missing root is an error. A symlink whose target is outside the roots or missing, a file that cannot be read, a folder that keeps changing, a failed `du`, or an L above W make the snapshot incomplete: W and A are then `null` with problem codes, never a smaller number. A named file of L that is missing is an error, never 0. Named files count once per device and inode in every harness (also the Rust ones).
- **Legacy.** `disk_bytes` stays, computed as before, only as a labelled legacy field (`disk_bytes_legacy` says what it counted). It differs by engine: never compare it between engines.
- **One implementation.** The JS harnesses import `bench/fair-disk.mjs`; the Rust (Magpie, Tantivy) and Python (chDB) harnesses call its CLI (`snapshot`, `fields`).

| engine | L method | exact | phase |
|---|---|---|---|
| Magpie | the segment files that `meta.json` and `traces/meta.json` name (`CommitPoint::files`) | yes | at rest: writer closed, load process exited |
| SQLite | `st_size` of the db file after `wal_checkpoint(TRUNCATE)` (busy 0, every frame); used pages are a cross-check | yes | at rest: connection closed, load process exited |
| DuckDB | `st_size` of the db file after `CHECKPOINT`, WAL checked empty; used blocks are a cross-check | yes | at rest: connection closed, load process exited |
| Tantivy | the segment files `meta.json` names (`list_segment_files`, the delete file only for a segment with deletes), not a file-name prefix | yes | at rest: writer closed (after its merges), load process exited |
| LanceDB | `table.stats().totalBytes` (manifest sizes; not deletion files: their count is a cross-check), read before the close | no | at rest: table and connection closed, load process exited |
| chDB | every file under the active part folders of `b.spans`, decided at rest from the part folder names (`mergetree`; the table folder from `system.tables.data_paths`); the merges end inside the load time | yes, or null | at rest: session closed, load process exited |
| ClickHouse | the same for every table of the database (container paths mapped to the host) | yes, or null | at rest: container stopped |
| Quickwit | the `.split` files of the Published splits in `indexes/spans/metastore.json` of the stopped store (`quickwit`); `describe` before the stop as cross-check | yes, or null | at rest: query server stopped (then started again for the queries) |
| GreptimeDB | `null`: its live files are in the region manifest, which is not read at rest yet; a list read before the stop can be stale (TB2) | null | at rest: container stopped |
| OpenObserve | the stream statistics `compressed_size + index_size + mindex_size` (MiB x 1048576): the file-list sizes, not stat'ed files. They refresh every 600 s: the load waits up to 21 min, outside every timer, for statistics that count every span, else `null` | no | at rest: container stopped |
| Postgres | `pg_total_relation_size('spans')`, read before the stop: the server stats every file of every fork of the table, TOAST and indexes | yes | at rest: container stopped |
| ParadeDB | the same, with the bm25 index; a PROXY until it is verified that pg_search 0.27.1 keeps all of its index in its relation files (the bm25 relation size is a cross-check) | no | at rest: container stopped |
| Elasticsearch | `_stats` `primaries.store.size_in_bytes`, read before the stop (not reconciled with the files of the last Lucene commit: OPEN) | no | at rest: container stopped |
| Doris | sum of `TABLET_LOCAL_SIZE` of the table's tablets (`information_schema.backend_tablets`), read before the stop | no | at rest: container stopped |

A table of disk compares engines at ONE of the three sizes and says which. An L with `exact: false` is marked `~` in `bench/report.mjs`.

## Caches

Answer caches and intermediate-result caches are off; ordinary data caches (pages, blocks, decoded columns, index readers, the OS file cache) stay on for the warm runs. The query process reads the settings back in its own session before the first timed query (`checkSettings` in `bench/fair.mjs`, `check_settings` in `bench/fair.py`): a value that is not the one asked for stops the harness before any time. What was read is in `caches_checked`; an engine with no such cache says so there.

| engine | off, and read back |
|---|---|
| ClickHouse, chDB | `use_query_cache=0`, `use_query_condition_cache=0` (`system.settings` / `getSetting` in the query session); ClickHouse: the four query-cache and condition-cache events must stay 0 after the queries |
| Quickwit | `searcher.partial_request_cache_capacity` AND `searcher.predicate_cache_capacity` = 0 (`node.yaml`; the predicate cache keeps the matching documents per split and query: an intermediate-result cache, on before this round), read from `searcher_config` of `GET /api/v1/config` (the old harness read a key v0.9.3 does not have, so it checked nothing); after the queries the hit counters of both caches in `/metrics` (`bench/quickwit/metrics.mjs`): a hit fails the run, and a failed answer or a missing counter is `unknown`, never 0 hits, and fails it too |
| GreptimeDB | the four result caches at 0 (`standalone.toml`) and `wal.sync_write` of the variant, read from `GET /config` |
| OpenObserve | `ZO_RESULT_CACHE_ENABLED=false`, `ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false`, `ZO_FEATURE_QUERY_STREAMING_AGGS=false`. v1.2.0 has no endpoint that returns the two cache switches: `streaming_aggregation_enabled` of `/api/default/config` must be false, the result-cache counters of `/node/status` must stay 0, and the container env is recorded as labelled evidence |
| Elasticsearch | `index.requests.cache.enable=false`, `index.queries.cache.enabled=false` (`_settings`), `request_cache=false` on each search; the hit counters before and after the queries must not move |
| Doris | `enable_sql_cache`, `enable_query_cache`, `enable_condition_cache`, `enable_inverted_index_query_cache` = false (`SHOW VARIABLES` in the query connection). Known gap: the NULL-bitmap read (Limits) |
| Postgres, ParadeDB | no answer cache exists; `pg_settings` of the session recorded (ParadeDB: every `paradedb.%` setting too) |
| SQLite, DuckDB, LanceDB, Tantivy, Magpie | no answer cache exists; SQLite and DuckDB record the page/memory settings of the query connection |

## Resources: one server lane, native engines measured

- **Server lane** (`bench/lane.sh`): every server container has the same limit, `SERVER_MEM` (default 6g) and `SERVER_CPUS` (default 8), swap off (`--memory-swap` = `--memory`). Quickwit had no limit before. Each engine's own budgets are sized in the lane with the same ratios as before: Elasticsearch heap 1/2, Doris FE heap 1/4 and BE `mem_limit` 65%, Postgres and ParadeDB `shared_buffers` 1/4 and `effective_cache_size` 3/4. `bench/run-fair.sh` checks that the Docker VM has at least these CPUs and more memory. `runtime.container` of each result: image reference, image id and repo digests, platform, and the limits as Docker applied them (`lane_record` fails when they are not the lane's).
- **Native engines** run in the harness process with no memory cap (macOS has none per process). `runtime.memory`: the peak RSS (`ru_maxrss`) of the load process and of the query process. It counts mapped file pages, so it is not the engine's own heap (docs/agents/lessons.md). Embedded and server engines are two groups: their times include different work (a network protocol for the servers).

### Version lanes

- **pinned** (default, the reproducible lane): the versions in the table of "The variants". Results in `results/fair/`.
- **latest** (`LANE=latest bench/run-fair.sh ...`; `bench/lanes/latest.env`): only the versions change, so a version change is never read as a tuning change: PostgreSQL 19.0, GreptimeDB v1.3.2 (images, tags checked on Docker Hub on 2026-12-03), LanceDB 0.42.1 (its own `bench/lanes/latest/package.json` and lock). Results in `results/fair-latest/`. CONFIGURED, NOT RUN. Install its packages first: `(cd bench/lanes/latest && pnpm install --frozen-lockfile)`.
- **Pinned by digest** (2026-12-04). Each image is `<repo>:<tag>@sha256:<digest>` in its `run.sh` (the pinned lane) and in `bench/lanes/latest.env`: a tag can be pushed again, a digest cannot, and Docker refuses an image whose content is not the digest. The digest is the linux/arm64 image Docker pulled for the tag on 2026-12-04 (its image id, and its repo digest). The gate refuses a result whose `runtime.container.repo_digests` do not hold the pinned digest (`VERSION_NOT_PLANNED`). Quickwit's is the one F82 measured.

| engine | pin | digest (sha256) |
|---|---|---|
| ClickHouse | `clickhouse/clickhouse-server:26.10.3.7` | `739e099abd1157390960a59e4532d21781d8fde57e6e4151cb920ea02c30b1ce` |
| Quickwit | `quickwit/quickwit:v0.9.3` | `7c3f5061ea7c00921205c295833f152871d057ec1a9e4c9b1d36131dacc420bd` |
| GreptimeDB | `greptime/greptimedb:v1.3.1` | `a10181273b9400a30fbad6f5043b3d08e388c7d4ee30a7570e5f0241496e9ee1` |
| Postgres | `postgres:18.7` | `64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328` |
| ParadeDB | `paradedb/paradedb:0.27.1-pg18` | `5b4acb9de782433c2c990d2285dcc66db7bf85a1f3b2bc2025ac4660408193e3` |
| Elasticsearch | `docker.elastic.co/elasticsearch/elasticsearch:9.5.7` | `8aa3b18f6a26880f4c2fa1ffb37a48213e201b0b6a1a47412c66b1f5d533de91` |
| Doris | `apache/doris:all-in-one-4.1.5` | `7c9c0348659d3229c667246926bb8cc72d0593cef9945126c5cf8fda92fcebab` |
| OpenObserve | `public.ecr.aws/zinclabs/openobserve:v1.2.0` | `896361d533cac56ef346d940b1ddd6664e04d5f9606bd80b4a2e28069a33020e` |
| Postgres (latest lane) | `postgres:19.0` | `4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e` |
| GreptimeDB (latest lane) | `greptime/greptimedb:v1.3.2` | `088c75184a30e2d544352f1a6a21115b40ab8600a28476d210d1bbd68f273b62` |

- Each server harness takes its image from `<ENGINE>_IMAGE` (default: the pin). In a fair run only the lane sets them (review TM2): `bench/run-fair.sh` clears `POSTGRES_IMAGE`, `GREPTIMEDB_IMAGE` and `LANCEDB_LANE_DIR` of the calling shell (the other `<ENGINE>_IMAGE` never reach a step), the manifest records the plan's versions (`versions`, `plannedVersions`: the pin of each run.sh, or `bench/lanes/latest.env`; LanceDB: the exact version the lane's checked-in `package.json` pins, never the installed package, review FM1; a pin that is a range makes `begin` refuse a plan with LanceDB), and a result of another image or LanceDB package is refused (`VERSION_NOT_PLANNED`): a stale install is refused, not taken as the plan. The digest of what ran is in the result file.

## The timed part

One runner for the 8 runs of each query (`runQueries` in `bench/fair.mjs`, `run_queries` in `bench/fair.py`; Magpie, Tantivy, ClickHouse and Quickwit stop the clock the same way in their own loops). Inside the timer: every engine call and every piece of client work an answer needs: joins, sets, sorts, tie fetches, pagination, decoding, field mapping, building the answer. Outside: only the comparison with the truth. A timeout or an error is a FAIL (status `fail`), never `unsupported`. Fixed in this round:

- LanceDB Q4: `toArray()` gives lazy Arrow row proxies; the check decoded most fields. Now `toJSON()` decodes every field inside the timer.
- Postgres and ParadeDB Q4: the mapping of the lowercased column names to the 14 fields ran in the check; now inside the timer.
- Elasticsearch: a Q4 trace larger than the result window, or a Q6 terms aggregation that would cut models, fails inside the timer (before: the window was checked in the check).
- Tantivy: the diagnostic run of Q4 with a 1-block doc store cache ran between Q4 and Q5 and could change the warmth of Q5; it now runs after Q8 (`q4_doc_cache_1_block`).
- Probe: `node --import ./bench/fair-slow-truth.mjs bench/<engine>/run.mjs query ...` makes every read of a truth answer wait 200 ms; no query time may show it. Its Python twin for the chDB harness: `(cd bench/chdb && .venv/bin/python ../fair_slow_truth.py run.py query <profile> <variant>)`.

## What every harness does (`bench/fair.mjs`)

- Writes to `$RESULTS` when it is set.
- Q4: the timed part is as before; then each trace is checked outside the timer, value by value: every span of the trace comes back once, and its 14 fields are equal to the data's line (`data/<profile>/q4-ref.ndjson`, made by `bench/q4-ref.mjs` from the data and checked against the truth's counts and bytes). The same check is in `bench/magpie`, `bench/node/run.mjs`, `bench/python/run.py` (`bench/fair.py`), `bench/tantivy` and `bench/chdb`.
- Result fields (`fairFields`): `durability` (the tier at the ack of a write: `RAM`, `OS-buffered`, `disk-synced`) and `durability_note`, `caches_off`, `caches_checked`, the disk contract (above), `runtime`. `fairFields` refuses the old `disk_live_bytes`, `disk_store_bytes` and `disk_note`.
- Each record has `status`: `ok`, `fail` or `unsupported` (Magpie and Tantivy too). Every Q1..Q8 must be there (a missing one is a FAIL), and an empty `q4_traces` is refused. In `bench/report.mjs` a record of a new file without a status is FAIL; only the 70 old files pinned by sha256 in `bench/report-legacy.json` are read by the old rule.
- Exit 1 on a wrong answer, an error or a missing query, after the result file is written. An error in a result file is a code, a sha256 and a length (`errorNote`): an engine message can quote the data. `node bench/fair-test.mjs` and `python3 -I bench/fair_test.py` test these rules, the disk contract, the step supervisor, the quiet gate and the manifest. Neither needs `data/`: each sandbox of `fair-test.mjs` makes its own `data/dev` with `bench/gen.mjs` (needs `/usr/share/dict/words`). Before 2026-12-04 the sandbox linked the checkout's `data/`, which a clean checkout does not have (it is not in git), and two RB5 checks failed there.
- Q4 integers are compared exactly: a boolean, an empty string, a fraction, NaN or Infinity is never a number of the data; a driver string of digits is.
- On macOS, plain `fsync()` does not empty the drive's cache; only `F_FULLFSYNC` does (Magpie's `Durability::Disk`). `disk-synced` covers both: the note of each engine says which call. In Docker the disk is the Linux VM's disk; whether its sync reaches the Mac disk as a full flush is not checked.

## The variants

Versions: the pin of the pinned lane; the version the engine reports at run time is in `version` of each result, the image digest in `runtime.container`, package versions in `runtime` or `packages`. Old result files in `results/` say DuckDB 1.5.2 because `pnpm-lock.yaml` still pinned `@duckdb/node-api` 1.5.2-r.2 while `package.json` asked 2.0.1-r.1 (lock fixed 2026-12-03): they are not results of the current pin. SQLite has no pin of its own: it is the one the running Node bundles (Node 24.11.0 bundles 3.50.4; old result files say 3.53.4 with Node 24.21.0).

| engine | variants (first = the fair default) | tier at ack | state |
|---|---|---|---|
| SQLite (node:sqlite, the running Node's) | `fts5-disk` (WAL, synchronous=FULL, fullfsync), `fts5-os` (WAL, NORMAL), `fts5c0-*` (FTS5 `columnsize=0`) | disk-synced (F_FULLFSYNC) / OS-buffered | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| DuckDB 2.0.1 + fts | `fts-art-full` (fsync_mode=FULL), `fts-art` (ART index on traceId), `fts`, `scan-art`, `scan`, `mastratext` | disk-synced: FULL = F_FULLFSYNC, the others plain fsync | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| Tantivy 0.27.0 | `fair-lz4` (norms off, positions kept, explicit tokenizer, 256-byte word limit), `fair-zstd` (zstd 8, 1 MB blocks), old `default`, `merged1`, `shuffled`, `ordered` | disk-synced (F_FULLFSYNC per file) | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| LanceDB 0.41.0 | `default` | OS-buffered (lance never fsyncs) | untimed on dev, small, real-wildchat (2026-12-05): 7 correct, Q6 `unsupported` (declared), every check passed; 0.42.1 of the latest lane too |
| chDB 4.5.1 (core 26.11.1) | `textindex-fsync`, `textindex`, `textindex-zstd3`, `textindex-frozen` (OPTIMIZE FINAL in the load) | disk-synced (fsync, not F_FULLFSYNC) / OS-buffered | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| ClickHouse 26.10.3.7 | `textindex-pos` (typed columns, raw text, index with positions per field, `hasPhrase`; EXPERIMENTAL in the docs), old `textindex`, `mastra`; query and condition caches off in all | OS-buffered | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| Quickwit 0.9.3 | `default` (partial request and predicate caches 0, `node.yaml`) | disk-synced (as read in source) | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| GreptimeDB 1.3.1 | `fulltext-sync` (wal sync_write), `fulltext`; `matches()` per field (the indexed function), UNION of the fields | disk-synced / OS-buffered | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed; the latest lane's image too |
| Postgres 18.7 | `gin` (one vector per field, by expression), `gin-stored` (stored vectors) | disk-synced | untimed on dev, small (2026-12-05): 8/8 correct, every check passed; the latest lane's image too; cannot load real-wildchat (U+0000 in 4 spans, error 22021) |
| ParadeDB 0.27.1 | `bm25` (all columns for sums and joins in the index, `pdb.simple`, `===` operators) | disk-synced | untimed on dev, small (2026-12-05): 8/8 correct, every check passed; cannot load real-wildchat (U+0000 in 4 spans, error 22021) |
| Elasticsearch 9.5.7 | `default`, `best_compression` (zstd codec, norms off) | disk-synced (translog request) | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct, every check passed |
| Doris 4.1.5 | `inverted` (stopwords none, all result caches off) | read at run time (OS-buffered with defaults) | untimed on dev, small, real-wildchat (2026-12-05): 8/8 correct; refused by the gate: `UNCLEAN_SHUTDOWN` (no clean stop) |
| OpenObserve 1.2.0 | `fts` (WAL fsync on, index result cache off) | disk-synced | untimed on dev, small (2026-12-05): 8/8 correct, every check passed on dev and small; real-wildchat: 7 correct, Q7 `unsupported` (no span has an error, so no `error` field in its schema) |

"untimed" above: `bench/run-fair.sh <profile> nodocker|docker` with `FAIR_UNTIMED=1` on a busy machine, the lane at `SERVER_MEM=5g SERVER_CPUS=4`, result files outside `results/`: a check of answers and of every rule of the manifest, not a result (2026-12-05, commit `d9e89ab` and after; "Before the timed window"). `mastra-duckdb` is not in the fair run: it measures Mastra's public API (another Q6, no text search), not an engine.

## Look at these first in the Docker runs

Seen in the untimed runs of 2026-12-05 ("Before the timed window" above): every server step but Doris passed every check of the manifest on `dev` and on `small`: the answers, the clean stop with its exit code, the complete at-rest snapshot, the lane limits Docker applied, the pinned digest, the cache evidence. Doris answered 8/8 right on both and is refused only for its stop. Three harness faults showed on dev and are fixed, each with its test in `bench/fair-test.mjs`:

- Quickwit: after the restart of `rest`, `readyz` (and `/api/v1/cluster`) said ready at once while every search failed for 0.8 s with "no available searcher nodes in the cluster": all 64 query runs of the step failed. `run.sh` now waits after both starts (`bench/quickwit/wait.mjs`): until a count of all spans answers the truth's count, and then until the same count with a start time after all data answers 0. The second one assigns jobs, so it needs a searcher in the pool, and opens no split (review F2 of 926e036: v0.9.3 answers a plain count of all spans from split metadata, so that count alone might not prove the pool). Probe on dev, 1 start and 10 restarts (`bench/quickwit/restart-probe.sh`; raw output `results/fair-prep/quickwit-restart-probe-dev.txt`; untimed, a check): the pool count failed with "no available searcher nodes" 11 to 18 times, then both counts first answered at the same poll, 0.7 to 1.0 s after the start; no cache or leaf-search counter moved during the waits; a real search right after answered every time. The test F2 in `bench/fair-test.mjs` (a fake Quickwit whose pool answers on the 4th try) fails when the second wait is taken out.
- GreptimeDB `fulltext-sync`: the legacy size walk crashed with ENOENT when the running server deleted a file during the walk (the shared `pathBytes` had the same race; a churn test made the old helper crash after 40 walks). Both count a file that is gone as 0 now.
- OpenObserve: the open-source v1.2.0 image has no `streaming_aggregation_enabled` in its config answer (the field is `#[cfg(feature = "enterprise")]`), so the cache check stopped the step. The harness records the build type and the key where present; for an open-source build the cache counters (0 before and after) and the container env are the evidence (`CACHE_EVIDENCE`).

On `real-wildchat` (2026-12-05) one more showed: OpenObserve refused Q7 ("unknown field 'error'"): no span of that data set has an error (all 454,445 null; the truth's Q7 count is 0), and OpenObserve keeps no field that only held nulls. Q7 is now `unsupported` on purpose there (read from the engine's schema before any timer), allowed by the gate only where the truth's Q7 count is 0.

The list as written before the runs:

- Every Docker harness: run its query phase once with the probe `bench/fair-slow-truth.mjs` (above): the 200 ms must not show in any time. Their split of answer and check was only read, not run.
- Every Docker harness: `rest` stops the server cleanly (`lifecycle.shutdown`: exit code 0, Elasticsearch 143, in well under 300 s; Doris will show `UNCLEAN_SHUTDOWN`), measures it stopped, `docker start` serves the queries again; the daemon id of each container record is the run's; the run root is gone after the step and no container of the run is left (`docker ps -a --filter label=magpie.fair.run=<run id>` empty, a check by hand only).
- ClickHouse: `hostName()` of the server is the first 12 characters of the container id (the harness refuses otherwise).
- Every Docker harness: the disk snapshot is complete (no `UNREADABLE`, `EXTERNAL_LINK`, `DANGLING_LINK`, `PUBLISHED_OVER_FOLDER`): the host can read every file the container wrote, and every folder the engine writes to is under the store root. `runtime.container` has the lane's limits.
- ClickHouse `textindex-pos`: the DDL is accepted (SETTINGS clause, `preprocessor`, `support_phrase_search`), and Q3 passes. The symlinks of `data/` resolve through the container-path map.
- GreptimeDB: the UNION queries are correct, and `EXPLAIN ANALYZE` shows the full-text index in each arm.
- ClickHouse and chDB: L at rest equals the catalog's `sum(bytes_on_disk)` of the active parts when no merge ran during the stop (chDB: `live` in the state file); the table folders of `system.tables.data_paths` are under the store.
- Quickwit: `indexes/spans/metastore.json` is in the store and its Published splits match `describe`'s `num_published_splits` (the cross-check in the plan).
- Postgres: Q3 on `heavy` (it failed before: the position limit); the plan uses the GIN indexes; PGDATA is under the mount.
- ParadeDB: the index DDL builds; the `plans` in the result show which queries run in the index; the bm25 index is in its relation's files (cross-check).
- Elasticsearch: Q7 on `heavy` pages over every trace (exhaustive, `client_side`); the `logs/` mount works; the cache hit counters stay at 0.
- Doris: `stopwords=none` in the DDL; `/api/show_config` answers; the compaction wait ends; the log folders get files.
- Quickwit: `node.yaml` is accepted, `searcher_config` shows both caches at 0, the splits API honours `split_states`, `offset`, `limit`, and the metric `quickwit_cache_cache_hits_total` exists.
- OpenObserve: the version comes from `/api/default/config`; the load with fsync on ends; `/node/status` and the `stats` of the stream schema have the fields the harness reads; how long the wait for the statistics takes (up to 21 min per step: if it is too long, the choice is `ZO_CALCULATE_STATS_INTERVAL` as a named variant, or L = null).
- GreptimeDB: `/config` has the `[region_engine.mito]` sections the harness reads.

## Limits (for Linear ANU-81)

Known, not fixed in this ticket; none of them changes an answer of a run on `dev`, `small` or `heavy` today.

- Postgres and ParadeDB refuse a span text with U+0000 (error 22021): they run on the generated data sets only, not on `real-wildchat` (4 spans) or `real-swe-smith` (260 spans).
- Doris: the `after-queries` snapshot (server running) can be `UNSTABLE` (seen once on dev, 2026-12-05): its FE and BE write their logs inside the store, so the folder may not hold still for 5 tries; the manifest then adds `DISK_INCOMPLETE` to its `UNCLEAN_SHUTDOWN`. Doris is not publishable either way until it has a clean stop.
- OpenObserve's cache evidence in an open-source build is the counters of `/node/status` and the env Docker gave the container, not a value the server reads back (its config answer has no such field outside the enterprise build).
- The Q4 reference (`data/<profile>/q4-ref.ndjson`) is tied to the truth by span counts and bytes per trace, not by a hash of the source. A data file changed with the same counts and lengths would keep an old reference. Delete the file after `bench/gen.mjs` runs again. (The manifest records the sha256 of both.)
- `bench/tantivy-deep` still checks Q4 by the span count of the first trace only (`src/main.rs`). It is an experiment, not a row of the table, and `run-fair.sh` does not run it: no claim of the value check holds for it.
- Q12..Q23 run for Magpie only; no rival harness has them. "Every answer correct" in `run-fair.sh` means Q1..Q8 for the rivals.
- A process that leaves its process group on purpose (`setsid`) is not seen by `bench/fair-step.mjs`; no harness of `bench/` does that.
- L is an API figure (`exact: false`) for LanceDB, ParadeDB, Elasticsearch, Doris and OpenObserve: the exact list of their live files is not built or not verified (report section 4, "implementation gates"). Compare engines at W or A, or at L only where it is exact.
- The dedup of hard-linked named files in Tantivy's L has no unit test (`bench/tantivy` has no test target); Magpie's has one (`cargo test -p magpie-bench`, `disk_tests`), and both use the same (device, inode) rule.
- An L that is an API figure (`exact: false`: LanceDB before its close, Postgres, ParadeDB, Elasticsearch, Doris, OpenObserve) is read before the stop; W and A after it. A list of live files is never taken before the stop (review TB2): a merge during the stop can keep the old files, so a pre-stop list can be stale while the folder holds still. Postgres's figure comes from the server's own stat of the relation files (relation files do not move without VACUUM FULL, CLUSTER, REINDEX or TRUNCATE).
- GreptimeDB has no L (null) until its region manifest is read at rest. Doris has no clean stop, so no publishable result (`UNCLEAN_SHUTDOWN`) until it gets one.
- The clean exit codes per engine (0; Elasticsearch 0 or 143; Doris none) come from the images' entrypoints and sources (clickhouse 26.10.3.7, quickwit v0.9.3, greptimedb v1.3.1, the postgres image's `STOPSIGNAL SIGINT`, elasticsearch 9.5.7 with tini, doris all-in-one 4.1.5, openobserve v1.2.0), read on 2026-12-04, not run.
- A run root kept with `KEEP_STORES=1`, or one kept after a failed container cleanup (exit 97), is removed only by hand.
- W and A of a server are measured on the macOS host side of a Docker Desktop bind mount (virtiofs); the Docker VM's own disk is not counted. Native and server engines are on the same host file system.
- Doris: the query cache of the NULL bitmap is not turned off by the session switches (`bench/doris/run.mjs`, settings note; `read_null_bitmap` in `inverted_index_reader.cpp` at 4.1.5-release); Q7 (`error is not null`) may read it. Not verified.
- Node 24 `fs.rmSync` on a dangling symlink returns and leaves the link (seen 2026-12-03): the disk tests remove links with `unlinkSync`.

## Next: named best-settings variants and the substring suite (planned, NOT built)

A plan, in order. Each new variant gets a name, its doc link for the pinned version, the same correctness checks, the disk contract, and a dev smoke before any timed run. A version change and a tuning change are never in one variant.

1. **Freeze the baseline.** Run the current variants on `dev`, `small`, `heavy` in the pinned lane (this round's harnesses). Every later variant is compared with these files, back to back in one session.
2. **Pairs that change ONE thing** (report section 2), each next to its engine in `bench/run-fair.sh`:
   1. ClickHouse: `typed-pos-zstd3` and `typed-pos-lz4` (explicit text codec; positions kept); the roots view on/off only after the plans are checked.
   2. Quickwit: `pos-zstd8-b1000000` (today's defaults, named) against `pos-smallblocks`, plus one higher-compression candidate; the same memory cap and merge policy.
   3. OpenObserve: `fts-zstd-bulk` and `fts-fastcodec-bulk` (normal flush batches; the codec strings checked in the v1.2.0 source); today's short-flush layout kept as a named ingest-latency variant.
   4. ParadeDB: `bm25-min-columns` against `bm25-pushdown`; EXPLAIN after each change.
   5. PostgreSQL: `gin` and `gin-stored`, each with one fixed TOAST compression (pglz or lz4), named.
   6. Elasticsearch: `lz4-nonorms` and `zstd-nonorms` (today's `best_compression` changes two things at once: codec and norms).
   7. GreptimeDB: `tantivy-sync` and `bloom-sync` (the two full-text backends of the docs); OS-buffered pairs only if needed.
   8. Doris: `inverted-zstd` and `inverted-lz4`.
   9. SQLite: the current `columnsize` pair, plus an optional `-vacuum` suffix (a charged VACUUM: a compact frozen layout).
   10. LanceDB: `fts-pos-retained` against `fts-pos-frozen` (version cleanup): a retention change, never called a codec win.
   11. chDB: `pos-zstd1-fsync`, `pos-zstd3-fsync`, `pos-lz4-fsync` (today's zstd3 variant is not paired with fsync).
   12. Tantivy: the fair schema crossed with ordered and merged layouts: `fair-lz4-ordered`, `fair-zstd-ordered`, and their `-merged1` forms.
3. **Ordinary against frozen.** A variant that force-merges, optimizes FINAL, vacuums or cleans versions is labelled frozen and reported apart from the ordinary-service baseline; its extra work stays in the load time.
4. **The substring suite**, a separate suite, never rows of the Q1..Q8 table:
   1. Truth by brute force (a full scan of the source text, like `bench/extra-verify.mjs`): exact counts and newest-50 lists for patterns of 1 to 3 characters, longer patterns, patterns inside words, across a space or punctuation, Unicode and case variants, and grams that occur only out of order (a gram index that only intersects grams must fail them).
   2. Per engine one candidate index plus an exact check of every candidate, both timed: ClickHouse/chDB ngram text index + `LIKE`; PostgreSQL `pg_trgm` GIN; SQLite a trigram FTS5 table; Elasticsearch a `wildcard` field; Doris `NGRAM_BF` + `LIKE`; ParadeDB ngram field (the 0.27.1 syntax checked first); LanceDB ngram index; Tantivy a raw/ngram field; DuckDB a plain scan (no index found). A word-token wildcard is not a substring search: it is refused.
   3. Each candidate index is a named variant with its own disk sizes (it adds bytes).
   4. Until this suite exists, substring speed is "not measured" for every rival; Magpie's Q12 is not compared with any rival.
5. **The latest lane**: run `LANE=latest` after the pinned lane, the same profiles, in its own results folder.
6. **Semantic fixtures** before any general text-search claim: token length limits (LanceDB 40, Tantivy default 40), punctuation inside phrases, field boundaries, repeated tokens past vector position caps (Postgres), tied timestamps, large traces.

## Not done in this ticket

- Q12..Q23 for the rivals (their harnesses run Q1..Q8 only).
- The six small trace stores (NightsWatchDB, IMBH, Zenith, WispTraceDB, Farfield, Pitot), the real data sets, runs with several queries at once.
- The variants and the substring suite of "Next" above.
- An exact L for LanceDB, Elasticsearch, Doris and OpenObserve; any L for GreptimeDB (its region manifest at rest).
- A clean stop for Doris (`stop_be.sh` / `stop_fe.sh` with `--grace` through `docker exec`, then the gate's exit code for it).
