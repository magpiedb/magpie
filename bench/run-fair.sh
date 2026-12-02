#!/bin/sh
# The fair re-run of the comparison (ANU-70), for the main session on a quiet machine. What each variant is: bench/FAIR-RUN.md.
# usage: bench/run-fair.sh <profile> [all|nodocker|docker]
#   nodocker: Magpie and the engines that run in process (Docker must be off: its VM takes RAM and CPU).
#   docker:   the server engines, one container at a time (Docker must be on).
#   all:      nodocker, then starts Docker Desktop, docker, then quits Docker Desktop.
# Results: $RESULTS (default results/fair/, so the old files in results/ stay as they are). Log: $RESULTS/run-<profile>.log
# Table: RESULTS=$PWD/results/fair node bench/report.mjs <profile>
# Exit 1 when an answer of any engine is wrong (every harness exits 1 then; the run goes on to the next engine).
# A real data set (real-*) or PRIVATE=1: the output of a harness can quote private text (an engine error, a loader log),
# so it goes to data/<profile>/run-fair-raw.log (git-ignored, never results/); the log in $RESULTS gets only the step
# lines, and the sha256 and byte count of each step's output.
# ONLY="sqlite duckdb:fts-art": run only these harnesses (or harness:variant); the others are skipped and said so.
set -u
P=${1:?profile}; PART=${2:-all}
case "$PART" in all|nodocker|docker) ;; *) echo "part must be all, nodocker or docker" >&2; exit 2 ;; esac
cd "$(dirname "$0")/.."
ROOT=$PWD
export RESULTS=${RESULTS:-$ROOT/results/fair}
case "$RESULTS" in /*) ;; *) echo "RESULTS must be an absolute path" >&2; exit 2 ;; esac
mkdir -p "$RESULTS"
LOG=$RESULTS/run-$P.log
case "$P" in real-*) PRIVATE=1 ;; esac
PRIVATE=${PRIVATE:-0}
RAW=$LOG
[ "$PRIVATE" = 1 ] && RAW=$ROOT/data/$P/run-fair-raw.log
ONLY=${ONLY:-}
STEP_SECONDS=${STEP_SECONDS:-14400} # one engine variant, load + queries; a step that hangs is stopped and counts as failed

# Rule 2 of AGENTS.md: AC power, nothing else running.
pmset -g batt | grep -q "AC Power" || { echo "not on AC power (pmset -g batt): stop" >&2; exit 2; }
[ -f "data/$P/spans.ndjson" ] || { echo "no data/$P/spans.ndjson (node bench/gen.mjs $P)" >&2; exit 2; }
# The reference of the Q4 value check (bench/q4-ref.mjs), made once before any timed step.
[ -f "data/$P/q4-ref.ndjson" ] || node bench/q4-ref.mjs "$P" || { echo "bench/q4-ref.mjs $P failed: the data does not fit the truth" >&2; exit 2; }
echo "Check by hand that no build, test, benchmark or other agent runs now. Load now: $(sysctl -n vm.loadavg)"

SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"

FAILED=""
wanted() { # $1 = bench/<harness>/run.sh, $3 = variant
  [ -z "$ONLY" ] && return 0
  h=$(basename "$(dirname "$1")")
  for o in $ONLY; do [ "$o" = "$h" ] || [ "$o" = "$h:$3" ] && return 0; done
  return 1
}
step() {
  if ! wanted "$@"; then echo "=== $* | skipped (ONLY=$ONLY)" | tee -a "$LOG"; return; fi
  echo "=== $* | start $(date +%T) load $(sysctl -n vm.loadavg)" | tee -a "$LOG"
  OUT=$(mktemp)
  perl -e 'alarm shift; exec @ARGV' "$STEP_SECONDS" "$@" > "$OUT" 2>&1
  s=$?
  if [ "$PRIVATE" = 1 ]; then
    { echo "=== $*"; cat "$OUT"; } >> "$RAW"
    echo "=== output: sha256 $(shasum -a 256 < "$OUT" | cut -c1-16), $(wc -c < "$OUT" | tr -d ' ') bytes; the text is in $RAW, not in results/" | tee -a "$LOG"
  else
    cat "$OUT" >> "$LOG"
  fi
  rm -f "$OUT"
  echo "=== exit $s end $(date +%T)" | tee -a "$LOG"
  [ $s = 0 ] || FAILED="$FAILED
  $* (exit $s)"
}
docker_up() { docker info >/dev/null 2>&1; }
# Only our own containers (tracestore-<engine>): a step that was stopped by the time limit leaves its container running.
docker_clean() { docker ps -aq --filter name=tracestore- | xargs docker rm -f >/dev/null 2>&1 || true; }

nodocker() {
  if docker_up; then echo "Docker is running: quit Docker Desktop for the in-process engines (its VM takes RAM and CPU)" >&2; exit 2; fi
  # Builds first, so no build runs between two timed steps.
  echo "=== builds | $(date +%T)" | tee -a "$LOG"
  (cd bench/magpie && CARGO_BUILD_JOBS=4 cargo build --release -p magpie-bench) >> "$RAW" 2>&1 || { echo "build of bench/magpie failed, see $RAW" >&2; exit 2; }
  (cd bench/tantivy && cargo build --release) >> "$RAW" 2>&1 || { echo "build of bench/tantivy failed, see $RAW" >&2; exit 2; }
  (cd bench/chdb && { [ -x .venv/bin/python ] || { uv venv .venv && uv pip install --python .venv/bin/python -r requirements.txt; }; }) >> "$RAW" 2>&1 || { echo "chdb venv failed, see $RAW" >&2; exit 2; }
  [ -d node_modules/@duckdb/node-api ] || { echo "npm install first (root package.json)" >&2; exit 2; }

  step bench/magpie/run.sh "$P" zstd9-b1048576
  for v in fts5-disk fts5-os fts5c0-disk fts5c0-os; do step bench/sqlite/run.sh "$P" $v; done
  for v in fts-art-full fts-art fts scan-art scan mastratext; do step bench/duckdb/run.sh "$P" $v; done
  for v in fair-lz4 fair-zstd default merged1 shuffled ordered; do step bench/tantivy/run.sh "$P" $v; done
  step bench/lancedb/run.sh "$P" default
  for v in textindex-fsync textindex textindex-zstd3 textindex-frozen; do step bench/chdb/run.sh "$P" $v; done
}

docker_part() {
  docker_up || { echo "Docker is not running: start Docker Desktop" >&2; exit 2; }
  for ev in "clickhouse textindex-pos" "clickhouse textindex" "clickhouse mastra" \
            "quickwit default" \
            "greptimedb fulltext-sync" "greptimedb fulltext" \
            "postgres gin" "postgres gin-stored" \
            "paradedb bm25" \
            "elasticsearch default" "elasticsearch best_compression" \
            "doris inverted" \
            "openobserve fts"; do
    set -- $ev
    docker_clean
    step "bench/$1/run.sh" "$P" "$2"
  done
  docker_clean
}

case "$PART" in
  nodocker) nodocker ;;
  docker) docker_part ;;
  all)
    nodocker
    open -a Docker
    i=0; until docker_up; do i=$((i + 1)); [ $i -gt 60 ] && { echo "Docker did not start in 5 min" >&2; exit 2; }; perl -e 'select(undef,undef,undef,5)'; done
    docker_part
    osascript -e 'quit app "Docker"' ;;
esac

if [ -n "$FAILED" ]; then
  echo "FAILED (a wrong answer, an error or the time limit; see $RAW):$FAILED" | tee -a "$LOG"
  exit 1
fi
echo "ALL-DONE: every answer correct${ONLY:+ in the steps of ONLY=$ONLY}" | tee -a "$LOG"
