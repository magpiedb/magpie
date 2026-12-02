// A probe of the timing rule of bench/SPEC.md (the clock stops before the answer is checked against the truth).
// Preload it into a JS harness: every read of an answer key of truth.json (q1_rare_spans, q2_newest50, ...) waits
// SLOW_TRUTH_MS (default 200) ms. If a harness reads the truth inside its timer, its times grow by that much.
//   node --import ./bench/fair-slow-truth.mjs bench/duckdb/run.mjs query dev fts
// Not for timed runs: it only shows WHERE the clock stops. Q4 is not probed here (its truth is the trace list it fetches).
const DELAY = Number(process.env.SLOW_TRUTH_MS ?? 200);
const ANSWERS = new Set(['q1_rare_spans', 'q2_common_spans', 'q2_newest50', 'q3_phrase_spans', 'q5_newest50',
  'q6_tokens_by_model', 'q7_traces', 'q7_newest50', 'q8_spans']);
const parse = JSON.parse;
JSON.parse = function (text, reviver) {
  const v = parse.call(this, text, reviver);
  if (!v || typeof v !== 'object' || !('q1_rare_spans' in v) || !('q4_traces' in v)) return v;
  return new Proxy(v, {
    get(o, k, r) {
      if (ANSWERS.has(k)) {
        const end = performance.now() + DELAY;
        while (performance.now() < end);
      }
      return Reflect.get(o, k, r);
    },
  });
};
