#!/bin/sh
# usage: bench/magpie/pieces-planted1f.sh [out.jsonl]
# ANU-72 step 1f: plants each bug of the new rules (PIECES_PLANT, see `plant` in src/pieces.rs) and runs the `dev`
# data set, to see that a check catches it (AGENTS.md: plant the bug and see the test fail). The bugs:
#   - the writer: the stitches in slots (1f-stitch-of-one-less, 1f-no-stitch-after-a-pointer);
#   - the phrase search of step 1f (one.rs, `seam_pass`, `pair`, `seam_answers`): the places of the seam in the
#     phrase, the stitches of both text fields, the test of the words that a stitch does not hold (before it, after
#     it), the slot of a stitch, the span with the stitch, the spans that have the seam and no stitch (the list of
#     the second piece, and the test of their recipe), the seams whose stitch is in another segment;
#   - one word (join.rs, `Word`): the lengths that say "every span", and the count as a sum;
#   - letters inside a word (join.rs, `Inside`): the look-up in the words field, and the words that only the words
#     field of a segment has.
# Each bug runs on five indexes of step 1f:
#   a  `dev`, a stitch of 4 positions, runs under 512 bytes stay own text, segments in time order, commits inside
#      traces
#   b  the first 120 spans of `dev`, the same rules, ONE SEGMENT FOR EACH SPAN: the stitch of a seam, the owners of
#      its pieces and the spans that have the seam are in different segments, and every word of a words field is
#      a word that only the words field of its segment has
#   g  `dev` with more spans (`magpie-bench pieces-forks`), as a: a span that points to the first of two pieces of
#      an owner and goes on with other words
#   k  as a with a stitch of 8 positions and every repeat a pointer: a stitch holds every phrase of 9 positions
#   m  as a with a stitch of 3 positions: more words of a phrase are outside its stitch
# A bug is caught when the search of step 1f gives a wrong answer or a wrong count for a needle in one of the five.
# (The search of step 1d runs on the same indexes; it does not read the stitches.)
# Three names are not bugs, and must PASS: `1f-a-stitch-for-every-seam` (the writer makes a stitch for every seam,
# in slots), `1f-candidates-for-every-phrase` (the search of step 1e for every phrase: the candidates, no slot is
# read), `1f-word-always-the-union` (one word always walks its four lists).
# One line for each bug in results/pieces-1f-planted-bugs.jsonl. Counts only.
# Exit 1 when a bug is not caught, when a run with no bug fails, or when a kind of needle of step 1f is made under
# 12 times in run a.
set -u
cd "$(dirname "$0")"
OUT=${1:-../../results/pieces-1f-planted-bugs.jsonl}
WORK=${WORK:-/tmp/anu72-1f/planted}
DATA=${DATA:-../../data}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
if [ -z "${BIN:-}" ]; then
  cargo build --release -p magpie-bench || exit 1
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
mkdir -p "$WORK/first120" "$WORK/forks"
head -n 120 "$DATA/dev/spans.ndjson" > "$WORK/first120/spans.ndjson"
"$BIN" pieces-forks "$DATA/dev/spans.ndjson" "$WORK/forks/spans.ndjson" || exit 1
: > "$OUT"
STATUS=0
T="retime=20000 commit-kb=200 group-kb=600 commit-anywhere"
for BUG in none 1f-a-stitch-for-every-seam 1f-candidates-for-every-phrase 1f-word-always-the-union \
  1f-stitch-of-one-less 1f-no-stitch-after-a-pointer \
  1f-seam-places-up-to-the-stitch 1f-stitches-of-the-input-only 1f-no-test-outside-the-stitch 1f-no-test-after-the-stitch \
  1f-slots-from-the-start 1f-the-span-with-the-stitch-is-no-answer 1f-no-spans-of-a-seam 1f-a-seam-by-the-list-of-its-second-piece \
  1f-seams-of-the-span-s-segment \
  1f-word-length-of-the-own-list 1f-word-count-is-the-sum-of-its-lists 1f-inside-no-words-field 1f-inside-words-of-the-text-field-only; do
  for RUN in a b g k m; do
    # shellcheck disable=SC2086
    case $RUN in
      a) PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx-$RUN" "$WORK/$BUG-a.json" stay stitch=4 first-seams own-under=512 $T >"$WORK/$BUG-a.log" 2>&1 ;;
      b) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/first120/spans.ndjson" "$WORK/idx-$RUN" "$WORK/$BUG-b.json" stay stitch=4 first-seams own-under=512 name=dev-first-120 retime=20000 commit-kb=0 group-kb=0 commit-anywhere >"$WORK/$BUG-b.log" 2>&1 ;;
      g) PIECES_PLANT=$BUG "$BIN" pieces "$WORK/forks/spans.ndjson" "$WORK/idx-$RUN" "$WORK/$BUG-g.json" stay stitch=4 first-seams own-under=512 name=dev-forks $T >"$WORK/$BUG-g.log" 2>&1 ;;
      k) PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx-$RUN" "$WORK/$BUG-k.json" stay stitch=8 first-seams $T >"$WORK/$BUG-k.log" 2>&1 ;;
      m) PIECES_PLANT=$BUG "$BIN" pieces "$DATA/dev/spans.ndjson" "$WORK/idx-$RUN" "$WORK/$BUG-m.json" stay stitch=3 first-seams own-under=512 $T >"$WORK/$BUG-m.log" 2>&1 ;;
    esac
    echo $? > "$WORK/$BUG-$RUN.code"
  done
  node -e '
    const [bug, work] = process.argv.slice(1)
    const fs = require("fs")
    const run = name => {
      const code = +fs.readFileSync(`${work}/${bug}-${name}.code`, "utf8")
      let r
      try { r = JSON.parse(fs.readFileSync(`${work}/${bug}-${name}.json`, "utf8")) } catch { return { exit: code, no_result_file: true } }
      const q = r.queries, k = q.work_by_kind
      const sum = f => Object.values(k).reduce((a, v) => a + f(v), 0)
      return { exit: code, stop: r.stop, stitch_positions: r.settings.stitch_positions_on_each_side_of_a_seam, runs_under_these_bytes_stay_own_text: r.settings.a_run_of_pointer_pieces_under_these_bytes_stays_own_text, segments: q.segments["1d"],
        seams: r.counts.seams, stitches: r.counts.stitches, repeated_pieces_that_stay_own_text: r.counts.repeated_pieces_that_stay_own_text,
        needles: q.answers.needles, needles_with_a_wrong_answer_1f: q.answers.needles_with_a_wrong_answer_1e, needles_with_a_wrong_count_1f: q.answers.needles_with_a_wrong_count_1e, needles_with_a_wrong_answer_1d: q.answers.needles_with_a_wrong_answer_1d, needles_with_a_wrong_answer_today: q.answers.needles_with_a_wrong_answer_today,
        texts_read_back_that_differ: r.index_check.texts_read_back.texts_that_differ,
        matches_in_the_stitches: sum(v => v["1e"].candidates_of_the_long_phrases), tests_of_words_outside_a_stitch: sum(v => v["1e"].candidates_tested), piece_lists_read: sum(v => v["1e"].work.piece_terms_asked),
        words_that_only_the_words_field_of_a_segment_has: q.reader_state["1f_words_that_only_the_words_field_of_a_segment_has"],
        needles_of_the_kinds_of_step_1f: q.answers.needles_of_the_kinds_of_step_1f }
    }
    const runs = { a: run("a"), b: run("b"), g: run("g"), k: run("k"), m: run("m") }
    const all = Object.values(runs)
    const pass = ["none", "1f-a-stitch-for-every-seam", "1f-candidates-for-every-phrase", "1f-word-always-the-union"].includes(bug)
    const caught = pass ? null : all.some(x => x.needles_with_a_wrong_answer_1f > 0 || x.needles_with_a_wrong_count_1f > 0)
    let few = []
    if (bug === "none") for (const [name, n] of Object.entries(runs.a.needles_of_the_kinds_of_step_1f)) if (n < 12) few.push(name)
    console.log(JSON.stringify({ bug, caught, must_pass: pass || undefined, kinds_made_under_12_times: bug === "none" ? few : undefined, runs }))
    process.exit(pass ? (all.every(x => x.exit === 0) && few.length === 0 ? 0 : 1) : (caught ? 0 : 1))
  ' "$BUG" "$WORK" >>"$OUT" || { STATUS=1; echo "NOT AS EXPECTED: $BUG (see $WORK/$BUG-*.log)"; }
done
[ $STATUS -eq 0 ] && rm -rf "$WORK"
node -e '
  for (const l of require("fs").readFileSync(process.argv[1], "utf8").trim().split("\n")) { const x = JSON.parse(l)
    console.log(x.bug.padEnd(46), String(x.caught).padEnd(6), "wrong answers a/b/g/k/m:", ["a", "b", "g", "k", "m"].map(r => x.runs[r].needles_with_a_wrong_answer_1f ?? "-").join(" / "), "| wrong counts:", ["a", "b", "g", "k", "m"].map(r => x.runs[r].needles_with_a_wrong_count_1f ?? "-").join(" / ")) }' "$OUT"
exit $STATUS
