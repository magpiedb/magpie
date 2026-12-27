#!/bin/sh
# usage: bench/import/run.sh <dev|small|heavy> [memory MB, default 256]
# The proof of `magpie-server import` (ANU-32) on the benchmark data. Counts, bytes and memory; no times.
#   1. A direct load of data/<profile> in file order (random time order, F28), as bench/magpie does it.
#   2. Its export (POST /v1/export), shuffled by line, imported into a second store with a memory limit.
#   3. The 8 benchmark checks on the imported store, and both exports compared line by line.
#   4. `magpie-scale segments` on both stores.
#   5. A store that already has data: the older half of the time range imported after the newer half, and one
#      random half of the lines imported after the other half (the same time range).
# PIECES=0 (the default here): the imports use `magpie-server import --pieces off`.
# PIECES=1 (ANU-72 gate 3d, F79): the imports use `--pieces on` (the direct load stays with pieces off:
# it is the control), the imported store is exported again after the second import of the same file and compared with
# the direct load, and `magpie-bench hours` counts its trace hours that end whole after each import. The result file is
# then import-pieces-<profile>.json.
# Writes $OUT/import-<profile>.json and the segments reports $OUT/segments-import-<profile>-*.json
# (OUT = results/, or RESULTS=<absolute dir>). Needs about 6 times the size of the data on disk; removes its
# stores and files at the end (KEEP=1 keeps them in bench/import/index/).
# Gate 6 (bench/gate6/run.py, docs/gate6/acceptance.md row G), each optional; without them the script runs as before:
#   FAIR_PREBUILT=1   no build and no data made here (the binaries and data/<profile> must exist)
#   GATE6_BIN=<dir>   the folder of the release binaries (default: cargo's target folder)
#   GATE6_DATA=<dir>  the folder of the data sets (default: data/ of the checkout)
#   GATE6_WORK=<dir>  the work folder: an absolute path that must NOT exist; it is made here and removed at the end
#                     (KEEP=1 keeps it). Never a fixed path: two runs cannot share or delete each other's folder.
#   GATE6_VARIANT=<v> the packing of the direct load and of the checks (default zstd: zstd 3, 16 KB blocks, as before;
#                     the imports always use the server's default, zstd9-b1048576)
#   GATE6_HTTP_PORT, GATE6_GRPC_PORT  the ports of the export server (default 43180, 43170)
#   GATE6_LOGS=<dir>  an existing folder: the /usr/bin/time logs and the JSON reports of the steps are copied there
#                     when the script ends, ALSO when it fails (an exit trap), before the work folder can go (the timer
#                     records stay; the exports and stores do not)
# The result has `timing`: the wall seconds of each process (/usr/bin/time). A time is a result only from a run of
# bench/gate6 in a quiet window (AGENTS.md rule 2).
set -eu
cd "$(dirname "$0")/../.."
P=${1:?profile}
MEM=${2:-256}
OUT=${RESULTS:-$PWD/results}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
DATA=${GATE6_DATA:-$PWD/data}
V=${GATE6_VARIANT:-zstd}
HTTP=${GATE6_HTTP_PORT:-43180}
GRPC=${GATE6_GRPC_PORT:-43170}
if [ "${FAIR_PREBUILT:-0}" = 1 ]; then
  [ -f "$DATA/$P/spans.ndjson" ] || { echo "no $DATA/$P/spans.ndjson (FAIR_PREBUILT=1 makes no data)" >&2; exit 2; }
else
  [ -f "$DATA/$P/spans.ndjson" ] || node bench/gen.mjs "$P" "$DATA/$P"
  cargo build --release -p magpie-bench -p magpie-server -p magpie-scale
fi
BIN=${GATE6_BIN:-$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release}
if [ -n "${GATE6_WORK:-}" ]; then
  case "$GATE6_WORK" in /*) ;; *) echo "GATE6_WORK must be an absolute path" >&2; exit 2 ;; esac
  # mkdir without -p: it fails when the folder exists, so this run never takes over or deletes a folder it did not make
  mkdir "$GATE6_WORK" || { echo "GATE6_WORK=$GATE6_WORK: must be a new folder in a folder that exists" >&2; exit 2; }
  W=$GATE6_WORK
else
  W=bench/import/index
  rm -rf "$W"
  mkdir -p "$W"
fi
mkdir -p "$OUT"
# The end of the script, success or failure (set -e): first the timer logs and reports to GATE6_LOGS, then the work
# folder goes on success only (KEEP=1 keeps it; a failure keeps it to look at).
copy_logs() {
  [ -n "${GATE6_LOGS:-}" ] || return 0
  for f in "$W"/*.log "$W"/*.json; do if [ -e "$f" ]; then cp "$f" "$GATE6_LOGS"/ || true; fi; done
}
finish() {
  rc=$?
  trap - EXIT
  copy_logs
  if [ "$rc" = 0 ] && [ -z "${KEEP:-}" ]; then rm -rf "$W"; fi
  exit "$rc"
}
trap finish EXIT

# The export of a store as one file of lines: the server on it, POST /v1/export, the server stopped again.
export_store() {
  "$BIN/magpie-server" --dir "$1" --http-addr "127.0.0.1:$HTTP" --grpc-addr "127.0.0.1:$GRPC" --durability none $PFLAG 2>>"$W/server.log" &
  pid=$!
  tries=0
  until curl -sf "127.0.0.1:$HTTP/healthz" >/dev/null; do
    # the server of THIS call (its pid), never one found by name or port
    kill -0 $pid 2>/dev/null || { echo "export: the server on $1 exited before it served (port $HTTP taken?): $W/server.log" >&2; exit 1; }
    tries=$((tries + 1))
    [ $tries -lt 1500 ] || { kill -TERM $pid; wait $pid || true; echo "export: no answer from the server in 300 s" >&2; exit 1; }
    sleep 0.2
  done
  curl -sfN "127.0.0.1:$HTTP/v1/export" -d '{}' >"$2"
  kill -TERM $pid
  wait $pid
}
segments() { "$BIN/magpie-scale" segments --store "$1" --out "$OUT/segments-import-$P-$2.json" >/dev/null; }
# import <store> <file> <name>: the report goes to <name>.json, the progress and the peak memory to <name>.log.
PIECES=${PIECES:-0}
# 0 or 1, nothing else: a typo must never run an "on" side with the option off (gate 6)
case "$PIECES" in 0|1) ;; *) echo "PIECES must be 0 or 1, not $PIECES" >&2; exit 2 ;; esac
# Always said: the default of the server is on since D710.
PFLAG="--pieces off"; [ "$PIECES" = 1 ] && PFLAG="--pieces on"
# No price table: since d817b8b6 an import prices a span with tokens and no cost as live ingest does (the table in the
# box), and the direct load has no prices. With it, 258 of the 1,331 spans of `dev` came back with `cost`,
# `inputCost`, `outputCost` and `costComputed` and "every span equal" failed (gate 6 dry run, 2026-12-11). This proof
# is of the import, not of the prices (crates/server tests have those).
FLAG="$PFLAG --no-builtin-prices"
import() { /usr/bin/time -l "$BIN/magpie-server" import --dir "$W/$1" --format magpie --memory-mb "$MEM" $FLAG "$W/$2" >"$W/$3.json" 2>"$W/$3.log"; }
hours() { if [ "$PIECES" = 1 ]; then "$BIN/magpie-bench" hours "$W/$1" >"$W/hours-$2.json"; else echo null >"$W/hours-$2.json"; fi; }

# 1. direct load, in file order
MAGPIE_BENCH_PIECES=0 /usr/bin/time -l "$BIN/magpie-bench" ingest "$DATA/$P" "$W/direct" "$V" >/dev/null 2>"$W/direct.log"
# the at-rest snapshot of the direct store (bench/fair-disk.mjs rest): `magpie-bench query` needs it in the state file
node bench/fair-disk.mjs rest "$W/direct.ingest.json" >/dev/null
segments "$W/direct" direct
export_store "$W/direct" "$W/direct.ndjson"

# 2. shuffled, then imported
python3 -I -c '
import random, sys
lines = open(sys.argv[1], "rb").readlines()
random.Random(1).shuffle(lines)
open(sys.argv[2], "wb").writelines(lines)
n = len(lines)
# for step 5: the older and the newer half by start time, and two random halves (the shuffled file cut in two)
import json
lines.sort(key=lambda l: json.loads(l)["startedAt"])
open(sys.argv[3] + "older.ndjson", "wb").writelines(lines[: n // 2])
open(sys.argv[3] + "newer.ndjson", "wb").writelines(lines[n // 2 :])
' "$W/direct.ndjson" "$W/shuffled.ndjson" "$W/"
import imported shuffled.ndjson import
# the memory of pass 1 alone: an import that aborts itself when its first spans go to the store
MAGPIE_IMPORT_ABORT_AFTER_SPANS=1 /usr/bin/time -l "$BIN/magpie-server" import --dir "$W/pass1" --format magpie --memory-mb "$MEM" $FLAG "$W/shuffled.ndjson" >/dev/null 2>"$W/pass1.log" || true
rm -rf "$W/pass1" "$W/pass1.import-tmp"

# 3. the 8 checks (the harness reads the load's facts from <store>.ingest.json), and every span. `magpie-bench query`
# refuses a state file with no at-rest snapshot (bench/fair-disk.mjs `rest`, since 5feeb1e): the snapshot is taken of
# the DIRECT store (its load process has exited) and the state copied, so the disk fields of checks.json are the direct
# store's; this harness reads only the 8 answers from it. (Without this step the query panicked: launch proof S8.)
node bench/fair-disk.mjs rest "$W/direct.ingest.json" >/dev/null
cp "$W/direct.ingest.json" "$W/imported.ingest.json"
case "$W" in /*) CHECKS=$W/checks.json ;; *) CHECKS=$PWD/$W/checks.json ;; esac
"$BIN/magpie-bench" query "$DATA/$P" "$W/imported" "$V" "$P" "$CHECKS" >/dev/null
segments "$W/imported" imported
hours imported import
export_store "$W/imported" "$W/imported.ndjson"
A=$(LC_ALL=C sort "$W/direct.ndjson" | shasum -a 256 | cut -d' ' -f1)
B=$(LC_ALL=C sort "$W/imported.ndjson" | shasum -a 256 | cut -d' ' -f1)

# 5. a store that already has data
import newer-then-older newer.ndjson import-newer
segments "$W/newer-then-older" newer-only
import newer-then-older older.ndjson import-older
segments "$W/newer-then-older" newer-then-older
head -n $(($(wc -l <"$W/shuffled.ndjson") / 2)) "$W/shuffled.ndjson" >"$W/half1.ndjson"
tail -n +$(($(wc -l <"$W/shuffled.ndjson") / 2 + 1)) "$W/shuffled.ndjson" >"$W/half2.ndjson"
import half-then-half half1.ndjson import-half1
import half-then-half half2.ndjson import-half2
segments "$W/half-then-half" half-then-half
# the same file a second time: every span is replaced
import imported shuffled.ndjson import-again
segments "$W/imported" imported-twice
hours imported import-again
export_store "$W/imported" "$W/imported-twice.ndjson"
C=$(LC_ALL=C sort "$W/imported-twice.ndjson" | shasum -a 256 | cut -d' ' -f1)

python3 -I -c '
import json, re, sys
w, out, p, mem, a, b, c, pieces, variant = sys.argv[1:10]
def seg(name):
    s = json.load(open(f"{out}/segments-import-{p}-{name}.json"))
    return {i: {k: s[i][k] for k in ("segments", "docs", "deleted_docs", "depth_mean", "depth_max")} | {"widest_share": max(x["to_share"] - x["from_share"] for x in s[i]["list"])} for i in ("spans", "traces")}
def peak(name):
    return int(re.search(r"(\d+)\s+peak memory footprint", open(f"{w}/{name}.log").read()).group(1))
def report(name):
    return json.load(open(f"{w}/{name}.json")) | {"peak_memory_footprint_bytes": peak(name)}
def real(name):
    return float(re.search(r"([0-9.]+)\s+real", open(f"{w}/{name}.log").read()).group(1))
checks = json.load(open(f"{w}/checks.json"))["queries"]
res = {
    "profile": p, "memory_mb": int(mem), "note": "counts, bytes and memory only: the seconds in the import reports are not results",
    "input_bytes": __import__("os").path.getsize(f"{w}/shuffled.ndjson"),
    "direct_load": {"what": "bench/magpie ingest: Store::write in file order, the store default options (256 MB writer heap, 256 MB queue)", "peak_memory_footprint_bytes": peak("direct")},
    "import": report("import"),
    "import_pass_1_alone_peak_memory_footprint_bytes": peak("pass1"),
    "checks": {q: checks[q]["ok"] for q in sorted(checks)},
    "export_sha256": {"direct": a, "imported": b, "equal": a == b, "imported_twice": c, "equal_after_the_second_import": a == c},
    "pieces": pieces == "1",
    "hours": {"after_the_import": json.load(open(f"{w}/hours-import.json")), "after_the_second_import": json.load(open(f"{w}/hours-import-again.json"))},
    "segments": {n: seg(n) for n in ("direct", "imported", "newer-only", "newer-then-older", "half-then-half", "imported-twice")},
    "import_older_after_newer": report("import-older"),
    "import_second_half": report("import-half2"),
    "import_the_same_file_again": report("import-again"),
    "variant_of_the_direct_load": variant,
    "timing": {"clock": "wall seconds of each process (/usr/bin/time real); a result only from bench/gate6 in a quiet window",
        "direct_load": real("direct"), "import": real("import"), "import_the_same_file_again": real("import-again"),
        "import_older_after_newer": real("import-older"), "import_second_half": real("import-half2"), "import_pass_1_alone": real("pass1")},
}
name = ("pieces-" if pieces == "1" else "") + p
json.dump(res, open(f"{out}/import-{name}.json", "w"), indent=1)
ok = res["export_sha256"]["equal"] and res["export_sha256"]["equal_after_the_second_import"] and all(res["checks"].values()) and len(res["checks"]) == 8
print(json.dumps({"checks": res["checks"], "export": res["export_sha256"], "peak_memory_footprint_bytes": res["import"]["peak_memory_footprint_bytes"]}), file=sys.stderr)
for n, s in res["segments"].items():
    print(n, s["spans"], file=sys.stderr)
sys.exit(0 if ok else 1)
' "$W" "$OUT" "$P" "$MEM" "$A" "$B" "$C" "$PIECES" "$V"
