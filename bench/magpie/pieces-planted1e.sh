#!/bin/sh
# usage: bench/magpie/pieces-planted1e.sh [out.jsonl]
# ANU-72 step 1e: plants each bug of the phrase search of step 1e and of the stitches (PIECES_PLANT, see `plant`
# in src/pieces.rs) and runs the `dev` data set, to see that a check catches it (AGENTS.md: plant the bug and see
# the test fail). The bugs:
#   - the rules of step 1e (1e-*): the stitches and the seams (the writer), `Short` (a phrase of 9 positions or
#     fewer on an index with stitches), `Phrase` (a longer phrase, and every phrase on an index with no stitches),
#     and one bit set of the reader;
#   - the rules of steps 1b to 1d that the code of step 1e has again (the border of a phrase from its rarest word,
#     the neighbour test of the recipes, the tables of the pieces): anchor-*, no-middle, no-run-border, stay-table-*,
#     stay-output-numbers-from-first.
# Each bug runs on six indexes:
#   a  `dev` with stitches, segments in time order, commits inside traces
#   b  the first 120 spans of `dev` with stitches, ONE SEGMENT FOR EACH SPAN: the owner of a piece is in another
#      segment than the spans that point to it
#   c  as a, with no stitches: every phrase goes through `Phrase`
#   d  as b, with no stitches
#   g  `dev` with more spans (`magpie-bench pieces-forks`), with stitches: a span that points to the first of two
#      pieces of an owner and goes on with other words, and a span whose recipe has one run of piece numbers over
#      the pieces of two owners. `dev` alone has neither.
#   h  as g, with no stitches
# A bug is caught when the search of step 1e gives a wrong answer for a needle in one of the six, when a check of
# the index stops the run (a stitch whose words are not the words of the text), or when its unit test fails.
# (The search of step 1d runs on the same indexes; a bug in a shared rule breaks it too. That does not count.)
# `1e-variant-owner-lists` is not a bug: the other way to find the owner of a piece (a sorted list of the owner
# spans of a segment, for a segment whose piece numbers are not in the order of its documents). It must PASS.
# `1e-long-phrase-tests-every-candidate` is not a bug either: a phrase of 10 positions or more with no answers
# taken from the piece lists first (every candidate is tested). It must PASS.
# One line for each bug in results/pieces-planted-bugs-step1e.jsonl. Counts only.
# Exit 1 when a bug is not caught, when a run with no bug fails, or when a kind of needle that a rule needs is made
# under 12 times.
set -u
cd "$(dirname "$0")"
OUT=${1:-../../results/pieces-planted-bugs-step1e.jsonl}
WORK=${WORK:-/tmp/anu72-1e/planted}
DATA=${DATA:-../../data}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench || exit 1
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p "$WORK/first120" "$WORK/forks"
head -n 120 "$DATA/dev/spans.ndjson" > "$WORK/first120/spans.ndjson"
"$BIN" pieces-forks "$DATA/dev/spans.ndjson" "$WORK/forks/spans.ndjson" || exit 1
: > "$OUT"
STATUS=0
for BUG in none 1e-variant-owner-lists 1e-long-phrase-tests-every-candidate \
  1e-seam-by-the-numbers-only 1e-stitch-of-seven 1e-no-stitch-after-a-pointer 1e-stitch-from-its-first-word 1e-stitches-with-no-gap \
  1e-no-search-in-the-stitches 1e-stitches-of-the-input-only 1e-pieces-of-a-match-in-the-input-only 1e-match-in-its-first-piece \
  1e-pieces-of-the-span-s-segment 1e-a-match-by-its-first-piece 1e-owner-bit-by-the-first-piece 1e-short-search-for-long-phrases \
  1e-phrase-first-place-only 1e-candidates-input-only 1e-lead-own-only 1e-candidates-own-only 1e-candidate-needs-a-word-in-w \
  1e-owner-segments-by-the-first-piece 1e-owners-in-the-span-s-segment \
  1e-owners-of-the-first-run 1e-no-test-before-the-anchor 1e-long-phrase-by-the-piece-lists-only 1e-anchor-in-the-first-trace-only \
  1e-anchor-of-a-trace-in-one-segment \
  anchor-border-early anchor-no-own-words no-middle no-run-border stay-table-without-gaps stay-output-numbers-from-first; do
  for RUN in a b c d g h; do
    case $RUN in
      a) PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx" "$WORK/$BUG-a.json" stay stitch=8 retime=20000 commit-kb=200 group-kb=600 commit-anywhere >"$WORK/$BUG-a.log" 2>&1 ;;
      b) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/first120/spans.ndjson" "$WORK/idx" "$WORK/$BUG-b.json" stay stitch=8 name=dev-first-120 retime=20000 commit-kb=0 group-kb=0 commit-anywhere >"$WORK/$BUG-b.log" 2>&1 ;;
      c) PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx" "$WORK/$BUG-c.json" stay retime=20000 commit-kb=200 group-kb=600 commit-anywhere >"$WORK/$BUG-c.log" 2>&1 ;;
      d) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/first120/spans.ndjson" "$WORK/idx" "$WORK/$BUG-d.json" stay name=dev-first-120 retime=20000 commit-kb=0 group-kb=0 commit-anywhere >"$WORK/$BUG-d.log" 2>&1 ;;
      g) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/forks/spans.ndjson" "$WORK/idx" "$WORK/$BUG-g.json" stay stitch=8 name=dev-forks retime=20000 commit-kb=200 group-kb=600 commit-anywhere >"$WORK/$BUG-g.log" 2>&1 ;;
      h) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/forks/spans.ndjson" "$WORK/idx" "$WORK/$BUG-h.json" stay name=dev-forks retime=20000 commit-kb=200 group-kb=600 commit-anywhere >"$WORK/$BUG-h.log" 2>&1 ;;
    esac
    echo $? > "$WORK/$BUG-$RUN.code"
  done
  UNIT="not run"
  TEST=
  case "$BUG" in
    1e-stitches-with-no-gap) TEST=the_gap_between_two_stitches ;;
    1e-stitch-from-its-first-word) TEST=a_stitch_after_a_backslash ;;
  esac
  if [ -n "$TEST" ]; then
    if PIECES_PLANT=$BUG cargo test --release -p magpie-bench "$TEST" >"$WORK/$BUG.test.log" 2>&1; then UNIT="$TEST passed: NOT caught"; else UNIT="$TEST failed: caught"; fi
  fi
  node -e '
    const [bug, unit, work] = process.argv.slice(1)
    const fs = require("fs")
    const run = name => {
      const code = +fs.readFileSync(`${work}/${bug}-${name}.code`, "utf8")
      let r
      try { r = JSON.parse(fs.readFileSync(`${work}/${bug}-${name}.json`, "utf8")) } catch { return { exit: code, no_result_file: true } }
      const q = r.queries, k = q.work_by_kind
      const sum = f => Object.values(k).reduce((a, v) => a + f(v), 0)
      const cases = {}
      for (const v of Object.values(k)) for (const [n, c] of Object.entries(v.matches_by_where_they_are)) cases[n] = (cases[n] || 0) + c
      return { exit: code, stop: r.stop, stitch_positions: r.settings.stitch_positions_on_each_side_of_a_seam, segments: q.segments["1d"],
        seams: r.counts.seams, stitches: r.counts.stitches, stitches_whose_words_are_not_the_words_of_the_text: r.counts.stitches_whose_words_alone_are_not_the_words_of_the_text,
        needles: q.answers.needles, needles_with_a_wrong_answer_1e: q.answers.needles_with_a_wrong_answer_1e, needles_with_a_wrong_answer_1d: q.answers.needles_with_a_wrong_answer_1d, needles_with_a_wrong_answer_today: q.answers.needles_with_a_wrong_answer_today,
        texts_read_back_that_differ: r.index_check.texts_read_back.texts_that_differ,
        phrases_by_the_short_search: sum(v => v["1e"].phrases_of_9_positions_or_fewer), phrases_by_the_candidates: sum(v => v["1e"].phrases_of_more_positions), candidates_tested: sum(v => v["1e"].candidates_tested),
        needles_of_the_new_kinds: q.answers.needles_of_the_new_kinds, matches_of_all_phrases_by_where_they_are: cases }
    }
    const runs = { a: run("a"), b: run("b"), c: run("c"), d: run("d"), g: run("g"), h: run("h") }
    const all = Object.values(runs)
    const pass = bug === "none" || bug === "1e-variant-owner-lists" || bug === "1e-long-phrase-tests-every-candidate"
    const caught = pass ? null : all.some(x => x.needles_with_a_wrong_answer_1e > 0 || (x.stop || []).some(s => s.includes("stitches whose words"))) || unit.includes("failed")
    let few = []
    if (bug === "none") {
      for (const [name, n] of Object.entries(runs.g.needles_of_the_new_kinds)) if (n < 12) few.push(name)
      for (const [name, n] of Object.entries(runs.a.matches_of_all_phrases_by_where_they_are)) if (n < 12) few.push("matches " + name)
      if (runs.a.phrases_by_the_candidates < 12) few.push("a: phrases of 10 positions or more")
      if (runs.c.candidates_tested < 12) few.push("c: candidates")
    }
    console.log(JSON.stringify({ bug, test: unit, caught, must_pass: pass || undefined, kinds_made_under_12_times: bug === "none" ? few : undefined, runs }))
    process.exit(pass ? (all.every(x => x.exit === 0) && few.length === 0 ? 0 : 1) : (caught ? 0 : 1))
  ' "$BUG" "$UNIT" "$WORK" >>"$OUT" || { STATUS=1; echo "NOT AS EXPECTED: $BUG (see $WORK/$BUG-*.log)"; }
done
[ $STATUS -eq 0 ] && rm -rf "$WORK"
node -e '
  for (const l of require("fs").readFileSync(process.argv[1], "utf8").trim().split("\n")) { const x = JSON.parse(l)
    console.log(x.bug.padEnd(42), String(x.caught).padEnd(6), "wrong 1e a/b/c/d/g/h:", ["a", "b", "c", "d", "g", "h"].map(r => x.runs[r].needles_with_a_wrong_answer_1e ?? "-").join(" / "), "|", x.test) }' "$OUT"
exit $STATUS
