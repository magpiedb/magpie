#!/bin/sh
# usage: bench/magpie/pieces-planted1c.sh [out.jsonl]
# ANU-72 step 1c: plants each bug of `magpie-bench pieces` (PIECES_PLANT, see `plant` in src/pieces.rs) and runs
# the `dev` data set, to see that a check catches it (AGENTS.md: plant the bug and see the test fail). Every bug
# of steps 1 and 1b again (the cutter was changed for R), and the bugs of the new rules: W (words-*), the first
# filter of a phrase (prefilter-*), and R, "inline or pieces" (repeat-*).
# Each bug runs on two indexes, both with the words fields: `all` (every long text is kept as pieces) and
# `repeat50` (R with share 0.5). As pieces-planted.sh: segments in time order, commits inside traces, pieces with
# the time of their span. The cutter bugs and the R bugs also run their unit test.
# One line for each bug in results/pieces-planted-bugs-step1c.jsonl. Counts only.
# Exit 1 when a bug is not caught, when a run with no bug fails, or when a kind of needle that a new rule needs is
# made under 12 times.
# The three bugs of the cutter (cut-inside-word, cut-after-backslash, seven-words) are not in this list any more:
# the cutter is in the core (crates/core/src/cut.rs, ANU-72 build step 2), with no switch. They are planted there by
# results/anu72-step2/plant.py, which also runs the test `cut_rules` of the bench.
set -u
cd "$(dirname "$0")"
OUT=${1:-../../results/pieces-planted-bugs-step1c.jsonl}
WORK=${WORK:-/tmp/anu72-1c/planted}
DATA=${DATA:-../../data}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench || exit 1
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p "$WORK"
: > "$OUT"
STATUS=0
for BUG in none end-mark-early left-without-end-mark right-without-start-mark no-run-border no-middle recipe-order \
  anchor-border-early anchor-no-own-words piece-join-no-test lazy-input-only window-without-the-hour \
  words-input-only words-not-inline words-new-pieces-only \
  prefilter-input-only prefilter-both-fields prefilter-candidates-sure \
  repeat-forget-inline repeat-ignore-known repeat-seen-not-made; do
  PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx" "$WORK/$BUG-all.json" words \
    retime=20000 commit-kb=200 group-kb=600 commit-anywhere span-time >"$WORK/$BUG-all.log" 2>&1
  CODE_ALL=$?
  PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx" "$WORK/$BUG-repeat50.json" words repeat=0.5 \
    retime=20000 commit-kb=200 group-kb=600 commit-anywhere span-time >"$WORK/$BUG-repeat50.log" 2>&1
  CODE_R=$?
  UNIT="not run"
  TEST=
  case "$BUG" in
    cut-inside-word | cut-after-backslash | seven-words) TEST=cut_rules ;;
    repeat-*) TEST=inline_or_pieces ;;
  esac
  if [ -n "$TEST" ]; then
    if PIECES_PLANT=$BUG cargo test --release -p magpie-bench "$TEST" >"$WORK/$BUG.test.log" 2>&1; then UNIT="$TEST passed: NOT caught"; else UNIT="$TEST failed: caught"; fi
  fi
  node -e '
    const [bug, codeAll, codeR, unit, fileAll, fileR] = process.argv.slice(1)
    const fs = require("fs")
    const run = (code, file) => {
      const r = JSON.parse(fs.readFileSync(file, "utf8")), q = r.queries, wrong = {}
      for (const n of q.needles) for (const [c, ok] of Object.entries(n.answer_with_pieces_is_right)) if (!ok) wrong[c] = (wrong[c] || 0) + 1
      const noStep1 = q.needles.filter(n => n.kind === "phrase" && n.work_with_pieces["w+filter"].step1_segments === 0).length
      const oneByOne = q.needles.filter(n => n.work_with_pieces["w+filter"].first_filter_segments_where_step_2_tested_its_spans > 0).length
      return { exit: +code, stop: r.stop, texts_whose_words_differ: r.cut_check.texts_whose_words_or_positions_differ, recipes_that_differ: r.merge_check.after.spans_whose_recipe_differs,
        pieces_whose_length_differs: r.merge_check.piece_lengths.pieces_whose_length_differs, texts_read_back_that_differ: r.merge_check.texts_read_back.texts_that_differ, pieces_not_found: r.merge_check.texts_read_back.pieces_not_found,
        needles: q.answers.needles, segments: q.segments.pieces, long_texts_that_stay_inline: r.counts.long_texts_that_stay_inline, texts_kept_as_pieces: r.counts.texts_with_a_recipe,
        needles_with_a_wrong_answer_by_config: wrong, needles_with_a_wrong_answer_today: q.answers.needles_with_a_wrong_answer_today,
        kinds: { one_word: q.answers.words.needles_of_one_word, one_word_whose_steps_are_not_the_steps_of_today: q.answers.words.needles_of_one_word_whose_steps_with_the_words_fields_are_not_the_steps_of_today,
          two_words: q.work_by_kind["two words"].needles, letters_inside_a_word: q.work_by_kind["letters inside a word"].needles,
          phrases_where_the_filter_leaves_no_span_in_any_segment: noStep1, needles_where_step_2_tested_the_spans_of_the_filter: oneByOne,
          needles_with_a_span_in_a_long_inline_text: q.answers.where_the_matches_are.needles_with_a_span_found_in_a_long_text_that_stays_inline,
          needles_with_spans_inline_and_in_pieces: q.answers.where_the_matches_are.needles_with_spans_of_both_kinds, phrases_with_spans_inline_and_in_pieces: q.answers.where_the_matches_are.phrases_with_spans_of_both_kinds } }
    }
    const all = run(codeAll, fileAll), repeat50 = run(codeR, fileR)
    const caught = bug === "none" ? null : all.exit !== 0 || repeat50.exit !== 0 || unit.includes("failed")
    let few = []
    if (bug === "none") {
      const k = all.kinds, r = repeat50.kinds
      for (const [name, n] of [["one_word", k.one_word], ["two_words", k.two_words], ["letters_inside_a_word", k.letters_inside_a_word], ["phrases_where_the_filter_leaves_no_span_in_any_segment", k.phrases_where_the_filter_leaves_no_span_in_any_segment],
        ["needles_where_step_2_tested_the_spans_of_the_filter", k.needles_where_step_2_tested_the_spans_of_the_filter], ["needles_with_a_span_in_a_long_inline_text (repeat50)", r.needles_with_a_span_in_a_long_inline_text],
        ["needles_with_spans_inline_and_in_pieces (repeat50)", r.needles_with_spans_inline_and_in_pieces], ["phrases_with_spans_inline_and_in_pieces (repeat50)", r.phrases_with_spans_inline_and_in_pieces]]) if (n < 12) few.push(name)
      if (k.letters_inside_a_word >= 6) few = few.filter(x => x !== "letters_inside_a_word") // the needles have 6 or 7 of this kind, as in step 1
    }
    console.log(JSON.stringify({ bug, test: unit, caught, kinds_of_needle_made_under_12_times: bug === "none" ? few : undefined, all, repeat50 }))
    process.exit(bug === "none" ? (all.exit === 0 && repeat50.exit === 0 && few.length === 0 ? 0 : 1) : (caught ? 0 : 1))
  ' "$BUG" "$CODE_ALL" "$CODE_R" "$UNIT" "$WORK/$BUG-all.json" "$WORK/$BUG-repeat50.json" >>"$OUT" || { STATUS=1; echo "NOT AS EXPECTED: $BUG (see $WORK/$BUG-*.log)"; }
done
[ $STATUS -eq 0 ] && rm -rf "$WORK"
node -e '
  for (const l of require("fs").readFileSync(process.argv[1], "utf8").trim().split("\n")) { const x = JSON.parse(l)
    console.log(x.bug.padEnd(28), String(x.caught).padEnd(6), "all:", x.all.exit, JSON.stringify(x.all.needles_with_a_wrong_answer_by_config), "repeat50:", x.repeat50.exit, JSON.stringify(x.repeat50.needles_with_a_wrong_answer_by_config), "|", x.test, x.all.stop.concat(x.repeat50.stop).filter(s => !s.includes("needle runs")).join("; ").slice(0, 120)) }' "$OUT"
exit $STATUS
