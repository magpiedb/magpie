#!/bin/sh
# usage: bench/magpie/pieces-planted.sh [out.jsonl]
# Plants each bug of `magpie-bench pieces` (PIECES_PLANT, see `plant` in src/pieces.rs) and runs the `dev` data
# set, to see that a check catches it (AGENTS.md: plant the bug and see the test fail). One line for each bug in
# results/pieces-planted-bugs-step1b.jsonl. The run has its segments in time order and commits inside traces
# (retime, commit-anywhere, small commits), and pieces with the time of their span: so a span and its pieces are
# in two segments often, and step 1 "only in the segments that overlap in time" is tested. Counts only.
# Exit 1 when a bug is not caught, or when the run with no bug fails.
# The three bugs of the cutter (cut-inside-word, cut-after-backslash, seven-words) are not in this list any more:
# the cutter is in the core (crates/core/src/cut.rs, ANU-72 build step 2), with no switch. They are planted there by
# results/anu72-step2/plant.py, which also runs the test `cut_rules` of the bench.
set -u
cd "$(dirname "$0")"
OUT=${1:-../../results/pieces-planted-bugs-step1b.jsonl}
WORK=${WORK:-/tmp/anu72-step1b/planted}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench || exit 1
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p "$WORK"
: > "$OUT"
STATUS=0
for BUG in none end-mark-early left-without-end-mark right-without-start-mark no-run-border no-middle recipe-order \
  anchor-border-early anchor-no-own-words piece-join-no-test lazy-input-only window-without-the-hour; do
  PIECES_PLANT=$BUG "$BIN" pieces ../../data/dev/spans.ndjson "$WORK/idx" "$WORK/$BUG.json" \
    retime=20000 commit-kb=200 group-kb=600 commit-anywhere span-time >"$WORK/$BUG.log" 2>&1
  CODE=$?
  UNIT="not run (not a cutter bug)"
  case "$BUG" in cut-inside-word | cut-after-backslash | seven-words)
    if PIECES_PLANT=$BUG cargo test --release -p magpie-bench cut_rules >"$WORK/$BUG.test.log" 2>&1; then UNIT="passed: NOT caught"; else UNIT="failed: caught"; fi ;;
  esac
  node -e '
    const [bug, code, unit, file] = process.argv.slice(1)
    const r = JSON.parse(require("fs").readFileSync(file, "utf8")), q = r.queries
    const wrong = {}
    for (const n of q.needles) for (const [c, ok] of Object.entries(n.answer_with_pieces_is_right)) if (!ok) wrong[c] = (wrong[c] || 0) + 1
    const caught = bug === "none" ? null : code !== "0" || unit.startsWith("failed")
    console.log(JSON.stringify({ bug, run_on_dev_exit: +code, stop: r.stop, texts_whose_words_differ: r.cut_check.texts_whose_words_or_positions_differ,
      recipes_that_differ: r.merge_check.after.spans_whose_recipe_differs, pieces_whose_length_differs: r.merge_check.piece_lengths.pieces_whose_length_differs,
      texts_read_back_that_differ: r.merge_check.texts_read_back.texts_that_differ, needles: q.answers.needles, segments: q.segments.pieces,
      needles_with_a_wrong_answer_by_config: wrong, needles_with_a_wrong_answer_today: q.answers.needles_with_a_wrong_answer_today, test_cut_rules: unit, caught }))
    process.exit(bug === "none" ? (code === "0" ? 0 : 1) : (caught ? 0 : 1))
  ' "$BUG" "$CODE" "$UNIT" "$WORK/$BUG.json" >>"$OUT" || { STATUS=1; echo "NOT AS EXPECTED: $BUG (see $WORK/$BUG.log)"; }
done
rm -rf "$WORK"
cat "$OUT" | cut -c1-260
exit $STATUS
