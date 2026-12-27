#!/bin/sh
# The fair re-run of the comparison (ANU-70), for the main session on a quiet machine. What each variant is, and the
# definitions of every field: bench/FAIR-RUN.md.
# usage: bench/run-fair.sh <profile> [all|nodocker|docker]
#   nodocker: Magpie and the engines that run in process (Docker must be off: its VM takes RAM and CPU).
#   docker:   the server engines, one container at a time (Docker must be on), all in one server lane (bench/lane.sh).
#   all:      nodocker, then starts Docker Desktop if it is off, then docker. Docker is never stopped by this runner: it
#             is shared with other sessions.
# Results: $RESULTS (default results/fair/, so the old files in results/ stay as they are). Log: $RESULTS/run-<profile>.log
# Manifest: $RESULTS/manifest-<profile>-<part>.json (bench/fair-manifest.mjs): input hashes, config hashes, every step's
# status and fixed failure codes; "publishable": false unless every planned step passed every check.
# Table: RESULTS=$PWD/results/fair node bench/report.mjs <profile>
# Exit 1 when a step fails: a wrong answer, an error, a time-out, a process left behind, a check of the manifest.
# Each step runs in its own process group (bench/fair-step.mjs) with a clean environment (ENV_ALLOW there): at
# STEP_SECONDS (default 4 h, a safety cap, not a planned time) the whole group is stopped and the group must be empty
# before the next step. Each harness makes its own run root (mktemp) and reports its path; after the step the runner
# removes the containers by the ids Docker wrote into that root's cidfiles, then the root (bench/lane.sh). Nothing is
# ever killed or removed by name, label or listing: several sessions share this Mac.
# A real data set (real-*) or PRIVATE=1: the output of a harness can quote private text (an engine error, a loader log),
# so it goes to data/<profile>/run-fair-raw.log (git-ignored, never results/); the log in $RESULTS gets only the step
# lines, and the sha256 and byte count of each step's output.
# ONLY="sqlite duckdb:fts-art": plan only these harnesses (or harness:variant); the manifest records ONLY.
# FAIR_UNTIMED=1: an untimed check of answers (the manifest records it; never publishable, code UNTIMED); the in-process
# part then runs with Docker on too.
# KEEP_STORES=1 keeps each step's run root (default: removed after its step, so disk use stays at one store); remove a kept
# one by hand (its path is in the log).
# LANE=latest: the "latest stable" lane of bench/lanes/latest.env (other images and packages, results in
# results/fair-latest/). Configured, NOT run yet (bench/FAIR-RUN.md).
set -u
P=${1:?profile}; PART=${2:-all}
case "$PART" in all|nodocker|docker) ;; *) echo "part must be all, nodocker or docker" >&2; exit 2 ;; esac
cd "$(dirname "$0")/.."
ROOT=$PWD
LANE=${LANE:-pinned}
# The versions come from the lane only (review TM2): an image or package folder of the calling shell never reaches a
# step. The gate checks each result's image and LanceDB package against the plan (fair-manifest.mjs plannedVersions).
unset POSTGRES_IMAGE GREPTIMEDB_IMAGE LANCEDB_LANE_DIR
case "$LANE" in
  pinned) DEFAULT_RESULTS=$ROOT/results/fair ;;
  latest) DEFAULT_RESULTS=$ROOT/results/fair-latest
          set -a; . "$ROOT/bench/lanes/latest.env"; set +a
          LANCEDB_LANE_DIR=$ROOT/$LANCEDB_LANE_DIR # absolute: each harness runs in its own folder
          [ -d "$LANCEDB_LANE_DIR/node_modules/@lancedb/lancedb" ] || { echo "LANE=latest: install its packages first: (cd $LANCEDB_LANE_DIR && pnpm install --frozen-lockfile)" >&2; exit 2; } ;;
  *) echo "LANE must be pinned or latest" >&2; exit 2 ;;
esac
export LANE
# FAIR_PIECES=1 (2026-12-05): Magpie's stores with pieces on (Options::pieces): the default of the product since
# D710, and not the default of this script, so that a race says its mode (0: pieces off). The Magpie steps get it
# (bench/magpie/run.sh), no other step does; the manifest records it and expects Magpie's -pieces result files
# (PIECES_MISMATCH otherwise). PIECES of the calling shell still never reaches a step.
FAIR_PIECES=${FAIR_PIECES:-0}
case "$FAIR_PIECES" in 0|1) ;; *) echo "FAIR_PIECES must be 0 or 1" >&2; exit 2 ;; esac
export FAIR_PIECES
# An untimed run (FAIR_UNTIMED=1) never writes into results/ (review F3 of 926e036): its result files would replace timed
# ones of the same name there, and bench/report.mjs reads no manifest. It needs its own RESULTS, outside results/ (the
# path resolved, links followed, so results/../results or a link into it is refused too).
if [ "${FAIR_UNTIMED:-0}" = 1 ]; then
  [ -n "${RESULTS:-}" ] || { echo "FAIR_UNTIMED=1 needs RESULTS=<an absolute folder outside results/>" >&2; exit 2; }
  node -e 'const p = require("path"), fs = require("fs");
    const real = x => { let a = p.resolve(x); const rest = []; while (!fs.existsSync(a)) { rest.unshift(p.basename(a)); a = p.dirname(a); } return p.join(fs.realpathSync(a), ...rest); };
    const r = real(process.argv[1]), res = real(process.argv[2]);
    process.exit(r === res || r.startsWith(res + p.sep) ? 1 : 0);' "$RESULTS" "$ROOT/results" \
    || { echo "FAIR_UNTIMED=1: RESULTS ($RESULTS) is under results/: use a folder outside it" >&2; exit 2; }
fi
export RESULTS=${RESULTS:-$DEFAULT_RESULTS}
case "$RESULTS" in /*) ;; *) echo "RESULTS must be an absolute path" >&2; exit 2 ;; esac
mkdir -p "$RESULTS"
LOG=$RESULTS/run-$P.log
case "$P" in real-*) PRIVATE=1 ;; esac
PRIVATE=${PRIVATE:-0}
export PRIVATE
RAW=$LOG
[ "$PRIVATE" = 1 ] && RAW=$ROOT/data/$P/run-fair-raw.log
ONLY=${ONLY:-}
STEP_SECONDS=${STEP_SECONDS:-14400} # one engine variant, load + queries: a safety cap; a step that reaches it is FAILED
FAIR_RUN_ID=fair-$P-$PART-$(date +%Y%m%dT%H%M%S)-$$-$(od -An -N4 -tx4 /dev/urandom | tr -d ' ') # always new, never the caller's
FAIR_PART=$PART
FAIR_RUNNER=1 # a harness never makes an input in a fair run
export FAIR_RUN_ID FAIR_PART FAIR_RUNNER
STEPS=$RESULTS/steps-$P-$PART.ndjson
MANIFEST=$RESULTS/manifest-$P-$PART.json

# Rule 2 of AGENTS.md: AC power (macOS: pmset; Linux: no battery at all, a server; bench/fair-host.mjs), nothing else running.
node bench/fair-host.mjs power || { echo "the power of this machine is not proven fit for a timed run: stop" >&2; exit 2; }
[ -f "data/$P/spans.ndjson" ] || { echo "no data/$P/spans.ndjson (node bench/gen.mjs $P)" >&2; exit 2; }
# The reference of the Q4 value check (bench/q4-ref.mjs), made once before any timed step.
[ -f "data/$P/q4-ref.ndjson" ] || node bench/q4-ref.mjs "$P" || { echo "bench/q4-ref.mjs $P failed: the data does not fit the truth" >&2; exit 2; }
echo "Check by hand that no build, test, benchmark or other agent runs now. Load now: $(node bench/fair-host.mjs load)"

SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"

# The plan: every step is "<harness>:<variant>" (bench/<harness>/run.sh <profile> <variant>), one at a time, in this order.
NATIVE="magpie:zstd9-b1048576
sqlite:fts5-disk sqlite:fts5-os sqlite:fts5c0-disk sqlite:fts5c0-os
duckdb:fts-art-full duckdb:fts-art duckdb:fts duckdb:scan-art duckdb:scan duckdb:mastratext
tantivy:fair-lz4 tantivy:fair-zstd tantivy:default tantivy:merged1 tantivy:shuffled tantivy:ordered
lancedb:default
chdb:textindex-fsync chdb:textindex chdb:textindex-zstd3 chdb:textindex-frozen"
SERVER="clickhouse:textindex-pos clickhouse:textindex clickhouse:mastra
quickwit:default
greptimedb:fulltext-sync greptimedb:fulltext
postgres:gin postgres:gin-stored
paradedb:bm25
elasticsearch:default elasticsearch:best_compression
doris:inverted
openobserve:fts"
NATIVE_W=$(echo $NATIVE); SERVER_W=$(echo $SERVER) # one line each, single spaces
wanted() { # $1 = harness:variant
  [ -z "$ONLY" ] && return 0
  for o in $ONLY; do [ "$o" = "${1%%:*}" ] || [ "$o" = "$1" ] && return 0; done
  return 1
}
plan() { for s in $*; do wanted "$s" && echo "$s"; done; }
case "$PART" in
  nodocker) PLANNED=$(plan $NATIVE) ;;
  docker) PLANNED=$(plan $SERVER) ;;
  all) PLANNED=$(plan $NATIVE $SERVER) ;;
esac
[ -n "$PLANNED" ] || { echo "nothing planned (ONLY=$ONLY)" >&2; exit 2; }
rm -f "$STEPS"
# Every input the plan reads is made BEFORE the manifest hashes it (review M4): the extra data of Magpie's Q12..Q23
# (bench/extra.mjs; it reads the base files and never changes them). A harness never makes an input in a fair run.
case " $(echo $PLANNED) " in *" magpie:"*)
  case "$P" in real-*) ;; *)
    if [ ! -f "data/$P/extra.ndjson" ] || ! grep -q '"q22_newest50"' "data/$P/truth-extra.json" 2>/dev/null; then
      node bench/extra.mjs "$P" "data/$P" || { echo "bench/extra.mjs $P failed" >&2; exit 2; }
    fi ;;
  esac ;;
esac
# The manifest: inputs and config hashed; its config hash goes into every result file of the run (review B4).
# shellcheck disable=SC2086
FAIR_CONFIG_SHA256=$(node bench/fair-manifest.mjs begin "$P" "$RESULTS" $PLANNED) || { echo "bench/fair-manifest.mjs begin failed" >&2; exit 2; }
export FAIR_CONFIG_SHA256
echo "=== run $FAIR_RUN_ID, lane $LANE, manifest $MANIFEST, planned: $(echo $PLANNED | wc -w | tr -d ' ') steps${ONLY:+ (ONLY=$ONLY)}" | tee -a "$LOG"

FAILED=""
# A check of the runner itself goes into the manifest as a record (review RB3). The manifest needs, for EVERY planned
# step, `containers:<step>` and `root:<step>` with code OK (root: KEPT with KEEP_STORES=1). A record that cannot be
# written stops the run (finish then finds it missing: not publishable).
stop_run() { echo "$1: the run stops" | tee -a "$LOG" >&2; finish; exit 1; }
runner_record() { node bench/fair-manifest.mjs record "$P" "$RESULTS" "$1" "$2" || stop_run "the record $1 $2 could not be written"; }
# After a step: its run root is the path the harness wrote into its report file when it made it (bench/lane.sh
# fair_root_start), never a path derived from a name. Its containers are removed by the ids Docker wrote into the
# cidfiles of that root (lane_rm), then the root is removed, if the harness's own EXIT trap did not do both already.
after_step() { # $1 = harness:variant, $2 = the report file
  root=$(cat "$2" 2>/dev/null)
  rm -f "$2"
  if [ -z "$root" ]; then runner_record "containers:$1" NO_ROOT; runner_record "root:$1" NO_ROOT; return; fi
  if [ ! -d "$root" ]; then runner_record "containers:$1" OK; runner_record "root:$1" OK; return; fi # the harness's trap cleaned up
  if bash -c '. "$1/bench/lane.sh" && lane_rm "$2"' _ "$ROOT" "$root"; then runner_record "containers:$1" OK
  else runner_record "containers:$1" CLEANUP_FAILED; stop_run "the containers of step $1 could not be shown gone (by their cidfile ids)"; fi
  if [ "$(cat "$root/.fair-run" 2>/dev/null)" != "$FAIR_RUN_ID" ]; then runner_record "root:$1" ROOT_NOT_OURS
  elif [ "${KEEP_STORES:-0}" = 1 ]; then runner_record "root:$1" KEPT
  else rm -rf "$root" && runner_record "root:$1" OK || runner_record "root:$1" ROOT_NOT_REMOVED; fi
}
step() { # $1 = harness:variant
  h=${1%%:*}; v=${1#*:}
  # The quiet gate (bench/fair-quiet.mjs): no engine start and no load while the 1-minute load is 12 or more or the
  # free memory 40% or less; it waits, one line per check in the log, and stops the run after FAIR_QUIET_MAX_WAIT.
  # It reads the load twice: here, before a heavy-job slot is asked for (no slot is held while it waits), and again
  # inside the slot, just before the step (below): a slot can come free minutes after this check.
  node bench/fair-quiet.mjs wait --log "$LOG" --step "$1" || stop_run "the machine was not quiet before step $1 (bench/fair-quiet.mjs)"
  echo "=== $1 | start $(date +%T) load $(node bench/fair-host.mjs load)" | tee -a "$LOG"
  OUT=$(mktemp)
  REPORT=$(mktemp)
  # A clean environment for the step (bench/fair-step.mjs ENV_ALLOW, review RB2): nothing else from this shell reaches it.
  # FAIR_HEAVY_WRAP (optional, recorded in the manifest): a command every heavy job of the runner (each build, each
  # step's supervisor) runs under, e.g. a shared heavy-job slot of this Mac ($HOME/magpie-work-notes/slot.sh,
  # 2026-12-04); it must run its arguments and pass their exit code on. Unset in a timed window: nothing else runs then.
  # `env PATH="$PATH"` after it: the wrapper's own shell must not change the tools a step runs (slot.sh is zsh, and
  # ~/.zshenv put Homebrew's Node 25 before the runner's Node 24 on 2026-12-04: another SQLite, and the manifest's
  # `tools` would name the runner's).
  # shellcheck disable=SC2086
  sp=0; [ "$h" = magpie ] && sp=$FAIR_PIECES   # pieces only for Magpie
  FAIR_ROOT_REPORT=$REPORT FAIR_PIECES=$sp ${FAIR_HEAVY_WRAP:-} env PATH="$PATH" node bench/fair-quiet.mjs wait --log "$LOG" --step "$1" -- \
    node bench/fair-step.mjs --seconds "$STEP_SECONDS" --out "$OUT" --record "$STEPS" --step "$1" -- "bench/$h/run.sh" "$P" "$v"
  s=$?
  # No record of the step: it never started (the second gate gave up, or the wrapper failed). Stop before the next.
  if ! grep -q "\"step\":\"$1\"" "$STEPS" 2>/dev/null; then
    rm -f "$OUT" "$REPORT"
    stop_run "step $1 did not start (exit $s: the machine was not quiet inside the heavy-job slot, or FAIR_HEAVY_WRAP failed)"
  fi
  if [ "$PRIVATE" = 1 ]; then
    { echo "=== $1"; cat "$OUT"; } >> "$RAW"
    echo "=== output: sha256 $(node -e 'process.stdout.write(require("crypto").createHash("sha256").update(require("fs").readFileSync(process.argv[1])).digest("hex").slice(0, 16))' "$OUT"), $(wc -c < "$OUT" | tr -d ' ') bytes; the text is in $RAW, not in results/" | tee -a "$LOG"
  else
    cat "$OUT" >> "$LOG"
  fi
  rm -f "$OUT"
  echo "=== exit $s end $(date +%T)" | tee -a "$LOG"
  [ $s = 0 ] || FAILED="$FAILED
  $1 (exit $s)"
  if [ $s = 126 ]; then runner_record "processes:$1" CLEANUP_FAILED; stop_run "processes of step $1 could not be stopped (check ps before any timed run)"; fi
  after_step "$1" "$REPORT"
}
docker_up() { docker info >/dev/null 2>&1; }
# One Docker for the whole docker part (review TM1): the endpoint is resolved once into DOCKER_HOST (DOCKER_CONTEXT
# unset), and the daemon's id into FAIR_DOCKER_ID; the preflight, every step (fair-step.mjs passes both), `rest` and the
# cleanup after a step use that one, and lane_record / lane_rm refuse another daemon. Both variables set: refused.
docker_freeze() {
  if [ -n "${DOCKER_HOST:-}" ] && [ -n "${DOCKER_CONTEXT:-}" ]; then echo "DOCKER_HOST and DOCKER_CONTEXT are both set: give one" >&2; exit 2; fi
  [ -n "${DOCKER_HOST:-}" ] || DOCKER_HOST=$(docker context inspect -f '{{.Endpoints.docker.Host}}') && [ -n "$DOCKER_HOST" ] || { echo "the Docker endpoint cannot be resolved" >&2; exit 2; }
  unset DOCKER_CONTEXT
  export DOCKER_HOST
  FAIR_DOCKER_ID=$(docker info -f '{{.ID}}') && [ -n "$FAIR_DOCKER_ID" ] || { echo "Docker is not running: start Docker Desktop" >&2; exit 2; }
  export FAIR_DOCKER_ID
}
finish() { # the status of the manifest check itself, not of a pipe (docs/agents/lessons.md)
  node bench/fair-manifest.mjs finish "$P" "$RESULTS" > "$RESULTS/.finish-$$" 2>&1
  r=$?
  tee -a "$LOG" < "$RESULTS/.finish-$$"
  rm -f "$RESULTS/.finish-$$"
  return $r
}

nodocker() {
  # FAIR_UNTIMED=1: a check of answers only (the manifest says so and is never publishable, code UNTIMED); then a Docker
  # that another session uses may stay on (2026-12-05: an image build ran during the untimed prep).
  # macOS: Docker Desktop must be off (its VM holds RAM and CPU). Linux: Docker runs natively and holds nothing while no
  # container runs; so no container may run, and a Docker that answers but cannot list its containers is refused.
  if docker_up; then
    if [ "${FAIR_UNTIMED:-0}" = 1 ]; then echo "Docker is running: allowed for an untimed run (FAIR_UNTIMED=1; never publishable)" | tee -a "$LOG"
    elif [ "$(uname -s)" = Linux ]; then
      running=$(docker ps -q) || { echo "docker ps failed: no proof that no container runs" >&2; exit 2; }
      [ -z "$running" ] || { echo "$(echo $running | wc -w | tr -d ' ') container(s) run: the in-process engines need the machine to themselves (Rule 2)" >&2; exit 2; }
      echo "Docker runs natively (Linux) with no container: allowed for the in-process engines" | tee -a "$LOG"
    else echo "Docker is running: quit Docker Desktop for the in-process engines (its VM takes RAM and CPU)" >&2; exit 2; fi
  fi
  # Builds and installs first, so no build runs between two timed steps (the harnesses skip theirs: FAIR_PREBUILT=1).
  # The release machine builds once, before dev. Check that very binary again before each data set.
  if [ -n "${FAIR_MAGPIE_SHA256:-}" ]; then
    [ "$PLANNED" = magpie:zstd9-b1048576 ] && [ "$PART" = nodocker ] && [ -n "${CARGO_TARGET_DIR:-}" ] &&
      printf '%s  %s\n' "$FAIR_MAGPIE_SHA256" "$CARGO_TARGET_DIR/release/magpie-bench" | shasum -a 256 -c - ||
      { echo 'expected the prebuilt release binary and only Magpie' >&2; exit 2; }
    export FAIR_PREBUILT=1
    step "$PLANNED"
    return
  fi
  echo "=== builds | $(date +%T)" | tee -a "$LOG"
  # shellcheck disable=SC2086
  (CARGO_BUILD_JOBS=4 ${FAIR_HEAVY_WRAP:-} env PATH="$PATH" cargo build --release -p magpie-bench) >> "$RAW" 2>&1 || { echo "build of bench/magpie failed, see $RAW" >&2; exit 2; }
  # shellcheck disable=SC2086
  (cd bench/tantivy && ${FAIR_HEAVY_WRAP:-} env PATH="$PATH" cargo build --release) >> "$RAW" 2>&1 || { echo "build of bench/tantivy failed, see $RAW" >&2; exit 2; }
  # shellcheck disable=SC2086
  (cd bench/chdb && { [ -x .venv/bin/python ] || { uv venv .venv && ${FAIR_HEAVY_WRAP:-} env PATH="$PATH" uv pip install --python .venv/bin/python -r requirements.txt; }; }) >> "$RAW" 2>&1 || { echo "chdb venv failed, see $RAW" >&2; exit 2; }
  [ -d node_modules/@duckdb/node-api ] || { echo "pnpm install --frozen-lockfile first (root package.json, pnpm-lock.yaml)" >&2; exit 2; }
  export FAIR_PREBUILT=1
  for s in $PLANNED; do case " $NATIVE_W " in *" $s "*) step "$s" ;; esac; done
}

docker_part() {
  docker_freeze
  # A timed run needs Docker to itself (review F1 of 926e036): another session's container takes CPU and memory from a
  # rival's timed step. Its own containers are gone after each step (after_step), so none may run at the start. A Docker
  # that cannot be asked is refused too. An untimed check of answers may share Docker.
  if [ "${FAIR_UNTIMED:-0}" != 1 ]; then
    others=$(docker ps -q) || { echo "docker ps failed: no proof that no other container runs" >&2; exit 2; }
    [ -z "$others" ] || { echo "$(echo $others | wc -w | tr -d ' ') other container(s) run on this Docker: a timed run needs Docker to itself (Rule 2)" | tee -a "$LOG" >&2; exit 2; }
  fi
  # The lane must fit the Docker VM (bench/lane.sh): a limit above the VM is refused by Docker, so check it here first.
  vm=$(docker info -f '{{.NCPU}} {{.MemTotal}}')
  set -- $vm
  cpus=${SERVER_CPUS:-8}; mem=${SERVER_MEM:-6g}
  memb=$(node -e 'const m=/^(\d+)([gm])$/.exec(process.argv[1]); console.log(Number(m[1]) * (m[2] === "g" ? 1024 : 1) * 1048576)' "$mem")
  node -e 'process.exit(Number(process.argv[1]) >= Number(process.argv[2]) ? 0 : 1)' "$1" "$cpus" || { echo "the Docker VM has $1 CPUs, the lane asks $cpus" >&2; exit 2; }
  node -e 'process.exit(Number(process.argv[1]) > Number(process.argv[2]) ? 0 : 1)' "$2" "$memb" || { echo "the Docker VM has $2 bytes, the lane asks $mem per container" >&2; exit 2; }
  # Every image of the plan (the lane's pins, bench/fair-manifest.mjs images) is on this Docker before the first step: a
  # step never pulls. A pull is network time in a step, and on this Mac it once hung on Docker's credential helper
  # (`docker-credential-desktop get`, 2026-12-04). The pull commands: bench/FAIR-RUN.md "Before the timed window".
  # shellcheck disable=SC2086
  imgs=$(node bench/fair-manifest.mjs images $PLANNED) || { echo "the images of the plan cannot be listed" >&2; exit 2; }
  for i in $imgs; do
    docker image inspect "$i" >/dev/null 2>&1 || { echo "image $i is not on this Docker: pull it first (bench/FAIR-RUN.md \"Before the timed window\")" | tee -a "$LOG" >&2; exit 2; }
  done
  for s in $PLANNED; do
    case " $SERVER_W " in *" $s "*) step "$s" ;; esac
  done
}

case "$PART" in
  nodocker) nodocker ;;
  docker) docker_part ;;
  all)
    nodocker
    if [ "$(uname -s)" = Darwin ]; then open -a Docker; fi   # Linux: Docker is a service; the loop below waits for it
    i=0; until docker_up; do i=$((i + 1)); [ $i -gt 60 ] && { echo "Docker did not start in 5 min" >&2; exit 2; }; perl -e 'select(undef,undef,undef,5)'; done
    docker_part
    # Docker Desktop stays on: it is shared with other sessions and their containers; never stopped by this runner.
    echo "Docker Desktop stays running: quit it yourself when no other session needs it" | tee -a "$LOG" ;;
esac

finish
mrc=$?
if [ -n "$FAILED" ] || [ $mrc != 0 ]; then
  echo "FAILED (a wrong answer, an error, the time limit, a left process or a manifest check; see $RAW and $MANIFEST):$FAILED" | tee -a "$LOG"
  exit 1
fi
echo "ALL-DONE: every planned step passed every check${ONLY:+ (ONLY=$ONLY)}; manifest $MANIFEST" | tee -a "$LOG"
