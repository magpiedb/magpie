#!/bin/sh
# usage: bench/magpie/pieces-planted1d.sh [out.jsonl]
# ANU-72 step 1d: plants each bug of `magpie-bench pieces ... stay` (PIECES_PLANT, see `plant` in src/pieces.rs)
# and runs the `dev` data set, to see that a check catches it (AGENTS.md: plant the bug and see the test fail).
# The bugs of steps 1 to 1c whose rule is still in the path of step 1d (the cutter, the recipe column, the
# neighbour test of the recipes, the border of a phrase from its rarest word, the window of segments, the words
# fields), and the bugs of the new rules (stay-*).
# Not planted, because step 1d does not have the rule: the marks of a piece document (end-mark-early,
# left-without-end-mark, right-without-start-mark), the first filter (prefilter-*), R (repeat-*),
# words-new-pieces-only, and lazy-input-only (step 2 of step 1d is always by piece: the scan is not used).
# Each bug runs on two indexes:
#   a  `dev`, segments in time order, commits inside traces (as pieces-planted1c.sh)
#   b  the first 120 spans of `dev`, ONE SEGMENT FOR EACH SPAN: the owner of a piece is then in another segment
#      than the spans that point to it, and many segments have no pointer
# The cutter bugs and the bugs of the positions also run their unit test.
# One line for each bug in results/pieces-planted-bugs-step1d.jsonl. Counts only.
# Exit 1 when a bug is not caught, when a run with no bug fails, or when a kind of needle that a new rule needs is
# made under 12 times.
# The three bugs of the cutter (cut-inside-word, cut-after-backslash, seven-words) are not in this list any more:
# the cutter is in the core (crates/core/src/cut.rs, ANU-72 build step 2), with no switch. They are planted there by
# results/anu72-step2/plant.py, which also runs the test `cut_rules` of the bench.
set -u
cd "$(dirname "$0")"
OUT=${1:-../../results/pieces-planted-bugs-step1d.jsonl}
WORK=${WORK:-/tmp/anu72-1d/planted}
DATA=${DATA:-../../data}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench || exit 1
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p "$WORK/first120"
head -n 120 "$DATA/dev/spans.ndjson" > "$WORK/first120/spans.ndjson"
: > "$OUT"
STATUS=0
for BUG in none recipe-order no-run-border no-middle \
  anchor-border-early anchor-no-own-words piece-join-no-test window-without-the-hour words-input-only words-not-inline \
  stay-no-gap stay-plen-one stay-no-end-mark stay-w-all-words stay-w-first-pointer-only stay-no-part-2 \
  stay-maybe-left-only stay-border-of-pointed-only stay-table-without-gaps stay-output-numbers-from-first \
  stay-owner-segment-without-pointers stay-no-pointer-at-the-ends stay-own-run-rule-for-long-parts \
  stay-read-owners-of-pointed-pieces-only stay-drop-second-run; do
  PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx" "$WORK/$BUG-a.json" stay \
    retime=20000 commit-kb=200 group-kb=600 commit-anywhere >"$WORK/$BUG-a.log" 2>&1
  CODE_A=$?
  PIECES_PLANT=$BUG "$BIN" pieces "$WORK/first120/spans.ndjson" "$WORK/idx" "$WORK/$BUG-b.json" stay name=dev-first-120 \
    retime=20000 commit-kb=0 group-kb=0 commit-anywhere >"$WORK/$BUG-b.log" 2>&1
  CODE_B=$?
  UNIT="not run"
  TEST=
  case "$BUG" in
    cut-inside-word | cut-after-backslash | seven-words) TEST=cut_rules ;;
    stay-no-gap | stay-plen-one | stay-no-end-mark) TEST=the_positions_of_pieces ;;
  esac
  if [ -n "$TEST" ]; then
    if PIECES_PLANT=$BUG cargo test --release -p magpie-bench "$TEST" >"$WORK/$BUG.test.log" 2>&1; then UNIT="$TEST passed: NOT caught"; else UNIT="$TEST failed: caught"; fi
  fi
  node -e '
    const [bug, codeA, codeB, unit, fileA, fileB] = process.argv.slice(1)
    const fs = require("fs")
    const run = (code, file) => {
      const r = JSON.parse(fs.readFileSync(file, "utf8")), q = r.queries, c = r.index_check, k = q.work_by_kind
      const sum = f => Object.values(k).reduce((a, v) => a + f(v), 0)
      const cases = {}
      for (const v of Object.values(k)) for (const [name, n] of Object.entries(v.matches_by_where_they_are)) cases[name] = (cases[name] || 0) + n
      return { exit: +code, stop: r.stop, segments: q.segments["1d"], segments_with_a_pointer: q.segments["1d_with_a_pointer"],
        texts_whose_words_differ: r.cut_check.texts_whose_words_or_positions_differ, recipes_that_differ: c.recipes_after.spans_whose_recipe_differs,
        texts_whose_gap_places_differ: c.gaps.texts_whose_gap_places_differ, texts_read_back_that_differ: c.texts_read_back.texts_that_differ, pieces_not_found: c.texts_read_back.pieces_not_found,
        needles: q.answers.needles, needles_with_a_wrong_answer: q.answers.needles_with_a_wrong_answer_1d, needles_with_a_wrong_answer_today: q.answers.needles_with_a_wrong_answer_today,
        needles_of_one_word: q.answers.needles_of_one_word, needles_of_one_word_whose_list_entries_are_not_those_of_today: q.answers.needles_of_one_word_whose_list_entries_are_not_those_of_today,
        needles_of_the_new_kinds: q.answers.needles_of_the_new_kinds, matches_of_all_phrases_by_where_they_are: cases,
        spans_of_phrases_with_no_match_in_their_own_text: sum(v => v.spans_with_no_match_in_their_own_text),
        gaps_between_two_runs: r.counts.gaps_between_two_runs_of_new_pieces, texts_with_a_pointer: r.counts.texts_with_a_pointer }
    }
    const a = run(codeA, fileA), b = run(codeB, fileB)
    const caught = bug === "none" ? null : a.exit !== 0 || b.exit !== 0 || unit.includes("failed")
    let few = []
    if (bug === "none") {
      for (const [name, n] of Object.entries(a.needles_of_the_new_kinds)) if (n < 12) few.push(name)
      for (const [name, n] of Object.entries(a.matches_of_all_phrases_by_where_they_are)) if (n < 12) few.push("matches " + name)
      if (b.segments_with_a_pointer >= b.segments) few.push("b: segments with no pointer")
    }
    console.log(JSON.stringify({ bug, test: unit, caught, kinds_made_under_12_times: bug === "none" ? few : undefined, a, b }))
    process.exit(bug === "none" ? (a.exit === 0 && b.exit === 0 && few.length === 0 ? 0 : 1) : (caught ? 0 : 1))
  ' "$BUG" "$CODE_A" "$CODE_B" "$UNIT" "$WORK/$BUG-a.json" "$WORK/$BUG-b.json" >>"$OUT" || { STATUS=1; echo "NOT AS EXPECTED: $BUG (see $WORK/$BUG-*.log)"; }
done
[ $STATUS -eq 0 ] && rm -rf "$WORK"
node -e '
  for (const l of require("fs").readFileSync(process.argv[1], "utf8").trim().split("\n")) { const x = JSON.parse(l)
    console.log(x.bug.padEnd(38), String(x.caught).padEnd(6), "a:", x.a.exit, x.a.needles_with_a_wrong_answer, "b:", x.b.exit, x.b.needles_with_a_wrong_answer, "|", x.test, x.a.stop.concat(x.b.stop).filter(s => !s.includes("needle runs")).join("; ").slice(0, 110)) }' "$OUT"
exit $STATUS
