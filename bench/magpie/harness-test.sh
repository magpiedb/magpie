#!/usr/bin/env bash
# The test of two rules of the bench harness, with stub binaries (review of the doc store branch, 2026-12-05):
#   1. bench/magpie/docstore-ab.sh (the A/B of the doc store levels) publishes a time only with right answers (Rule 1:
#      a wrong answer is a FAIL, not a time). A wrong answer, a missing answer file, or a result whose doc store levels
#      are not the pair of its build stops the run with an exit code that is not 0, and that pair has NO time in
#      summary.json. With every answer right: exit 0 and a time for each pair.
#   2. bench/magpie/run.sh with no variant loads with the default of the core (`magpie-bench default-variant`), not LZ4.
# Light: no cargo, no data set, no store of the engine. It runs the real scripts in a copy of bench/ in a tree of its
# own (mktemp), with stubs of magpie-bench, cargo and pmset on PATH, and removes that tree, nothing else.
#
#   bench/magpie/harness-test.sh            exit 1 when a check fails (KEEP=1 keeps its tree)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(mktemp -d "${TMPDIR:-/tmp}/magpie-harness-test.XXXXXX") || exit 2
trap '[ "${KEEP:-0}" = 1 ] && echo "kept $ROOT" || rm -rf "$ROOT"' EXIT   # KEEP=1: keep the tree to read its logs
failed=0
check() { if eval "$2"; then echo "pass $1"; else echo "FAIL $1"; failed=1; fi; }

# The copy of bench/ (not its run roots, builds or packages) and a data folder of its own.
mkdir -p "$ROOT/tree/bench" "$ROOT/path" "$ROOT/bins" "$ROOT/target/release"
tar -C "$HERE/.." --exclude .data --exclude target --exclude node_modules --exclude .venv -cf - . | tar -C "$ROOT/tree/bench" -xf - || exit 2
for p in tiny dev; do
  mkdir -p "$ROOT/tree/data/$p"; : > "$ROOT/tree/data/$p/spans.ndjson"
  echo '{"q4_traces":[]}' > "$ROOT/tree/data/$p/truth.json"; : > "$ROOT/tree/data/$p/q4-ref.ndjson"
  : > "$ROOT/tree/data/$p/extra.ndjson"; echo '{"q22_newest50":[]}' > "$ROOT/tree/data/$p/truth-extra.json"
done

# pmset: on AC power (the A/B stops otherwise). cargo: only `metadata` (run.sh asks it for the target folder).
printf '#!/bin/sh\necho "Now drawing from '"'"'AC Power'"'"'"\n' > "$ROOT/path/pmset"
printf '#!/bin/sh\n[ "$1" = metadata ] && echo "{\\"target_directory\\":\\"%s\\"}"\nexit 0\n' "$ROOT/target" > "$ROOT/path/cargo"

# The stub of magpie-bench. Its file name names its pair (magpie-bench-s<S>-t<T>; magpie-bench: 19/19). For the pair
# STUB_BAD it does what STUB_MODE says: wrong (Q4 fails, exit 1, as the real query does), missing (no answer file,
# exit 0), label (the result names traces level 19 whatever its pair). Every call goes to STUB_LOG.
cat > "$ROOT/stub" <<'EOF'
#!/usr/bin/env bash
me=$(basename "$0"); s=19; t=19
case "$me" in magpie-bench-s*) x=${me#magpie-bench-s}; s=${x%-t*}; t=${x#*-t} ;; esac
echo "$*" >> "${STUB_LOG:-/dev/null}"
bad=0; [ "${STUB_BAD:-}" = "$s/$t" ] && bad=1
case "$1" in
  default-variant) echo "zstd19-b1048576" ;;
  ingest)
    store=$3; mkdir -p "$store/traces" || exit 1
    printf '%s' "0123456789" > "$store/a.store"; printf '%s' "01234" > "$store/traces/b.store"
    cat > "$store.ingest.json" <<J
{"ingest_seconds": 1.5, "spans": 3, "commits": 1, "segments": 1, "pieces": true, "load_pid": $$,
 "rest": {"engine": "magpie", "roots": ["$store"], "published": {"named_files": ["$store/a.store", "$store/traces/b.store"], "method": "the two files of the stub"}}}
J
    ;;
  query)
    out=$6; tl=$t
    [ $bad = 1 ] && [ "${STUB_MODE:-}" = missing ] && exit 0
    [ $bad = 1 ] && [ "${STUB_MODE:-}" = label ] && tl=19
    q4='{"ok": true, "status": "ok"}'; [ $bad = 1 ] && [ "${STUB_MODE:-}" = wrong ] && q4='{"ok": false, "status": "FAIL"}'
    ok='{"ok": true, "status": "ok"}'
    cat > "$out" <<J
{"settings": "Writer: stub. Doc store: zstd level $s, blocks of 1048576 bytes; traces index zstd $tl, blocks of 16384 bytes. Queries: stub.",
 "queries": {"Q1": $ok, "Q2": $ok, "Q3": $ok, "Q4": $q4, "Q5": $ok, "Q6": $ok, "Q7": $ok, "Q8": $ok}}
J
    [ $bad = 1 ] && [ "${STUB_MODE:-}" = wrong ] && exit 1
    ;;
esac
exit 0
EOF
chmod +x "$ROOT/stub" "$ROOT/path/pmset" "$ROOT/path/cargo"
for pair in 9-t3 19-t19; do cp "$ROOT/stub" "$ROOT/bins/magpie-bench-s$pair"; done
cp "$ROOT/stub" "$ROOT/target/release/magpie-bench"

# 1. The A/B: one round of two pairs (9/3 first, then 19/19) on the data set `tiny`.
ab() { # case name; then the environment of the stub
  local out=$ROOT/ab-$1; shift
  env "$@" PATH="$ROOT/path:$PATH" PAIRS="9/3 19/19" PROFILES=tiny PURGE=0 BINS="$ROOT/bins" DATA="$ROOT/tree/data" \
    bash "$ROOT/tree/bench/magpie/docstore-ab.sh" "$out" 1 > "$out.log" 2>&1
  echo $?
}
# No time for the pair `$2` in summary.json (or no summary.json); `$3`: the other pair must have its time.
no_time_for() {
  python3 - "$1/summary.json" "$2" "${3:-}" <<'PY'
import json, os, sys
f, bad, good = sys.argv[1], sys.argv[2], sys.argv[3]
if not os.path.exists(f):
    sys.exit(0 if not good else 1)
rows = json.load(open(f))['rows']
timed = lambda r: bool(r.get('ingest_seconds')) or r.get('median') is not None or r.get('best') is not None or r.get('median_ratio_to_first_pair') is not None
if any(r['pair'] == bad and timed(r) for r in rows): sys.exit(1)
if good and not any(r['pair'] == good and timed(r) for r in rows): sys.exit(1)
PY
}
rc=$(ab right STUB_BAD=)
check "A/B, every answer right: exit 0 (got $rc)" '[ "$rc" = 0 ]'
check "A/B, every answer right: a time for both pairs in summary.json" \
  "python3 -c 'import json,sys; r=json.load(open(sys.argv[1]))[\"rows\"]; sys.exit(0 if len(r)==2 and all(x[\"median\"] is not None and x[\"status\"] == \"right\" for x in r) else 1)' '$ROOT/ab-right/summary.json'"
rc=$(ab wrong STUB_BAD=19/19 STUB_MODE=wrong)
check "A/B, a wrong answer (Q4 of 19/19): the run stops with an exit code that is not 0 (got $rc)" '[ "$rc" != 0 ]'
check "A/B, a wrong answer: no time for 19/19 in summary.json; 9/3 keeps its time" "no_time_for '$ROOT/ab-wrong' 19/19 9/3"
check "A/B, a wrong answer: the log does not say ALL DONE" "! grep -q 'ALL DONE' '$ROOT/ab-wrong/run.log'"
rc=$(ab missing STUB_BAD=19/19 STUB_MODE=missing)
check "A/B, no answer file for 19/19: an exit code that is not 0 (got $rc)" '[ "$rc" != 0 ]'
check "A/B, no answer file: no time for 19/19 in summary.json" "no_time_for '$ROOT/ab-missing' 19/19 9/3"
rc=$(ab label STUB_BAD=9/3 STUB_MODE=label)
check "A/B, a result that names traces level 19 for the build 9/3: an exit code that is not 0 (got $rc)" '[ "$rc" != 0 ]'
check "A/B, a result with other levels than its build: no time for 9/3 in summary.json" "no_time_for '$ROOT/ab-label' 9/3"

# 2. run.sh with no variant (FAIR_PREBUILT=1: no build; the stub cargo names the stub's target folder).
: > "$ROOT/run.calls"
(cd "$ROOT/tree" && env PATH="$ROOT/path:$PATH" FAIR_PREBUILT=1 RESULTS="$ROOT/results" STUB_LOG="$ROOT/run.calls" \
  bash bench/magpie/run.sh dev > "$ROOT/run.log" 2>&1)
rc=$?
check "run.sh dev with no variant: exit 0 (got $rc)" '[ "$rc" = 0 ]'
check "run.sh dev with no variant: the load uses the default of the core, zstd19-b1048576 (calls: $(grep '^ingest' "$ROOT/run.calls" | awk '{print $NF}'))" \
  "grep -q '^ingest .* zstd19-b1048576\$' '$ROOT/run.calls'"
check "run.sh dev with no variant: never LZ4" "! grep -q ' lz4' '$ROOT/run.calls'"

[ $failed = 0 ] && echo "harness-test: all checks pass" || echo "harness-test: FAILED"
exit $failed
