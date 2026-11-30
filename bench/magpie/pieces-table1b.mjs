// Tables of ANU-72 step 1b: the counted work of the pieces search in each of its ways next to step 1, and the
// bytes of the new fields. Reads result files only. No times.
//   node bench/magpie/pieces-table1b.mjs > results/pieces-1b-TABLES.md
// Reads results/pieces-1b-*.json (bench/magpie/pieces1b.sh), results/pieces-real-*.json (step 1),
// results/disk-parts-*.json (the traces index of today's store) and results/pieces-planted-bugs-step1b.jsonl.
import fs from 'node:fs';
import path from 'node:path';

const here = path.join(path.dirname(new URL(import.meta.url).pathname), '../../results');
const read = f => JSON.parse(fs.readFileSync(path.join(here, f), 'utf8'));
const have = f => fs.existsSync(path.join(here, f));
const sum = o => Object.values(o).reduce((a, b) => a + b, 0);
const num = x => x == null ? 'n/a' : x.toLocaleString('en-US');
const r3 = x => x == null ? 'n/a' : x.toFixed(3);
const pct = (x, raw) => x == null ? 'n/a' : (100 * x / raw).toFixed(2);
const times = x => x == null ? 'n/a' : `x${x >= 10 ? x.toFixed(1) : x.toFixed(2)}`;
const ratio = (a, b) => b > 0 ? a / b : null;

const DATA = [
  ['heavy', 'heavy'], ['small', 'small'], ['real-swe-smith', 'real-swe-smith'], ['real-wildchat', 'real-wildchat'],
  ['real-swe-smith-full-history', 'real-swe-smith'], ['real-lmcache', 'real-lmcache'], ['real-lmcache-new', 'real-lmcache-new'],
];
const SETTINGS = [['zstd3-b16384', '', 'zstd 3, 16 KB blocks'], ['zstd9-b1048576', '-zstd9-b1048576', 'zstd 9, 1 MB blocks']];
const CONFIGS = ['step1', 'a', 'b', 'a+b', 'trace', 'piece', 'scan', 'new'];
const KINDS = [
  'word: rare (under 0.1% of spans)', 'word: common (0.1% to 50%)', 'word: in most spans (50% or more)', 'two words', 'letters inside a word',
  'phrase: every match inside a piece or inline', 'phrase: some matches over a border', 'phrase: found only over a border in some span', 'phrase: not in the data',
  'phrase: over a cut, one word changed (new in step 1b)',
];

const out = [];
const table = (head, lines) => out.push(`| ${head.join(' | ')} |`, `|${head.map(() => '---').join('|')}|`, ...lines.map(l => `| ${l.join(' | ')} |`), '');

out.push('# The pieces search made cheaper, and ready to be timed (ANU-72, step 1b)', '',
  'Made by `node bench/magpie/pieces-table1b.mjs` from `results/pieces-1b-*.json` (runs of `bench/magpie/pieces1b.sh`) and `results/pieces-real-*.json` (step 1). One machine. Bytes and counts; **no time was measured**.',
  'The pieces index is a throw-away Tantivy index (the store was not changed). "Control" is the same program with every text on its span, as today. A total is the span index plus the traces index of today\'s store of the same data (`disk-parts-*.json`, the files that the tables of step 1 used).', '',
  'The configs (each runs every needle on the same index, and every answer is compared with a scan of the raw texts):', '');
const first = DATA.map(d => `pieces-1b-${d[0]}-zstd3-b16384.json`).find(have);
if (first) table(['Config', 'What'], read(first).queries.configs.map(c => [`\`${c.name}\``, c.what]));

// ---------- 1. bytes ----------
out.push('## 1. Store bytes / raw bytes', '',
  '"All fields": the index as it was built, with the fields of every config. "Proposal": without `s_trace`, which only step 2 by trace reads. The control of step 1 was built before schema 9 (ANU-71: two more columns on each span); "control, now" is the control of this run.', '');
const bytes = [];
for (const [data, store] of DATA) {
  for (const [key, suffix, label] of SETTINGS) {
    if (!have(`pieces-1b-${data}-${key}.json`)) continue;
    const b = read(`pieces-1b-${data}-${key}.json`), s1 = have(`pieces-real-${data}-${key}.json`) ? read(`pieces-real-${data}-${key}.json`) : null;
    const parts = have(`disk-parts-${store}${suffix}.json`) ? read(`disk-parts-${store}${suffix}.json`) : null;
    const traces = parts ? sum(parts.files.traces) : 0, raw = b.raw_bytes;
    const of = x => x == null ? null : (x + traces) / raw;
    const row = { data, label, raw, traces, b, s1,
      control1: of(s1?.today_index?.bytes), control: of(b.today_index?.bytes), step1: of(s1?.pieces_index.bytes), all: of(b.pieces_index.bytes), kept: of(b.pieces_index.bytes_without_the_fields_not_kept) };
    bytes.push(row);
  }
}
table(['Data set', 'Settings', 'Control, step 1', 'Control, now', 'With pieces, step 1', 'With pieces, step 1b: all fields', '**With pieces, step 1b: the proposal**', 'Proposal minus step 1', 'Proposal / control of step 1'],
  bytes.map(x => [x.data, x.label, r3(x.control1), r3(x.control), r3(x.step1), r3(x.all), `**${r3(x.kept)}**`, x.step1 == null ? 'n/a' : `${((x.kept - x.step1) * 100).toFixed(2)} points`, x.control1 ? (x.kept / x.control1).toFixed(2) : 'n/a']));

out.push('## 2. The fields of the search, in bytes (zstd 3, 16 KB blocks; these fields are not in the doc store, so they are the same with other settings)', '',
  'Step 1 had: the column `p_ord` (the number of a piece inside its trace), one trace term `p_trace` on pieces and on spans, and recipe values with 20 bits for the run length. Step 1b has: the column `p_num` (one counter for the whole index), the column `p_len` (the positions of a piece), `p_trace` on pieces, `s_trace` on spans (not in the proposal), the terms `r_piece` on spans (one for each piece that a span names), and recipe values with 8 bits for the run length.', '');
table(['Data set', 'Step 1: p_ord', 'Step 1: p_trace lists + words', 'Step 1: recipes', 'p_num', 'p_len', 'p_trace lists + words', 's_trace lists + words (not kept)', 'r_piece lists', 'r_piece word list', 'Recipes', 'r_piece bytes per piece named / per piece', 'Proposal fields, % of raw', 'Step 1 fields, % of raw'],
  bytes.filter(x => x.label.startsWith('zstd 3')).map(x => {
    const j = x.b.pieces_index.parts.join_fields, rc = x.b.pieces_index.parts.recipe_columns, c = x.b.counts;
    const o = x.s1?.pieces_index.parts, oj = o?.piece_number_and_trace_term, orc = o ? o.recipe_columns.r_in + o.recipe_columns.r_out : null;
    const kept = j.sum - j.not_kept + rc.r_in + rc.r_out, old = oj ? sum(oj) + orc : null;
    return [x.data, num(oj?.p_ord_column), oj ? num(oj.p_trace_lists + oj.p_trace_word_lists) : 'n/a', num(orc), num(j.p_num_column), num(j.p_len_column), num(j.p_trace_lists + j.p_trace_word_lists),
      num(j.s_trace_lists + j.s_trace_word_lists), num(j.r_piece_lists), num(j.r_piece_word_lists), num(rc.r_in + rc.r_out),
      `${(j.r_piece_lists / c.pieces_named_by_recipes).toFixed(2)} / ${(j.r_piece_word_lists / c.pieces).toFixed(2)}`, pct(kept, x.raw), pct(old, x.raw)];
  }));

// ---------- 3. counted steps ----------
out.push('## 3. Counted steps of a search: with pieces / today', '',
  'Steps = list entries + positions + words of word lists walked + piece column values + trace list entries + piece list entries + scan list entries + recipe values, summed over the needles of a kind. The rule is at the top of `bench/magpie/src/pieces/join.rs`. A look-up of a word in a word list is **not** a step; the last column counts them. "Step 1, its file": the ratio in `results/pieces-real-*.json`; the config `step1` of this run must give the same number (same needles, same rule). "a+b, sorted runs": not built; what the recipe tests would read if a span also kept its pieces as sorted runs (idea d). Not a time.', '',
  'Note on "two words": the two words are two queries joined by AND. Tantivy does not ask the second query for a segment where the first has no span, so step 2 of that word does not run there. Step 1 of ANU-72 ran both parts in full. So `step1` of this run can be under "Step 1, its file" for this kind (it is, on data sets with more than one segment); today\'s steps are counted in full in both. Note on "+N steps now" for other kinds: a recipe value now has 8 bits for the length of a run, so a run of more than 256 pieces is two values (`real-swe-smith`: 4 runs more of 535,774).', '');
const goal = [];
for (const [data] of DATA) {
  if (!have(`pieces-1b-${data}-zstd3-b16384.json`)) continue;
  const q = read(`pieces-1b-${data}-zstd3-b16384.json`).queries, k = q.work_by_kind;
  const old = have(`pieces-real-${data}-zstd3-b16384.json`) ? read(`pieces-real-${data}-zstd3-b16384.json`).queries.work_by_kind : {};
  out.push(`### ${data}`, '', `${q.answers.needles} needles, ${q.segments.pieces} segments. \`new\` chose the scan for ${q.needles_where_new_scans} needles.`, '');
  table(['Kind of needle', 'Needles', 'Steps today', 'Step 1, its file', ...CONFIGS.map(c => `\`${c}\``), 'a+b, sorted runs', 'Look-ups: today / `piece` / `new`'],
    KINDS.filter(kind => k[kind]).map(kind => {
      const v = k[kind], t = v.today.steps, c = v.configs;
      const same = old[kind] && old[kind].with_pieces.steps === c.step1.steps && old[kind].today.steps === t;
      if (kind.startsWith('word:')) goal.push([data, kind, t, c]);
      return [kind, v.needles, num(t), old[kind] ? `${times(ratio(old[kind].with_pieces.steps, old[kind].today.steps))}${same ? '' : old[kind].today.steps !== t ? ' (**today differs**)' : ` (${c.step1.steps > old[kind].with_pieces.steps ? '+' : ''}${num(c.step1.steps - old[kind].with_pieces.steps)} steps now)`}` : 'none',
        ...CONFIGS.map(name => times(ratio(c[name].steps, t))), times(ratio(c['a+b'].steps_if_sorted_runs, t)), `${num(v.today.word_list_lookups)} / ${num(c.piece.word_list_lookups)} / ${num(c.new.word_list_lookups)}`];
    }));
}

out.push('## 4. Where the steps of a word go, with step 2 by piece', '',
  'For the three kinds of one word, config `piece`: the entries of the word\'s list of pieces (one for each piece that has the word), one column value for each of those pieces (its number), and the entries of the lists "piece -> spans". Today: one entry for each span that has the word. "Pieces per span": pieces found / spans of the answer.', '');
table(['Data set', 'Kind', 'Spans in the answers (today\'s steps, about)', 'Pieces found', 'Pieces per span', 'List entries of words', 'Piece column values', 'Piece list entries', 'Steps / today', 'Look-ups / today\'s steps'],
  goal.map(([data, kind, t, c]) => {
    const w = c.piece.work;
    return [data, kind, num(t), num(w.pieces_found), (w.pieces_found / t).toFixed(2), num(w.list_entries), num(w.piece_column_values), num(w.piece_list_entries), times(ratio(c.piece.steps, t)), (c.piece.word_list_lookups / t).toFixed(2)];
  }));

out.push('## 5. A query for traces, and a count', '',
  '"Traces": the traces that have a span with the word (`anySpan` with one word and nothing else). Today it reads one entry and one trace number for each span that matches. With pieces, through the spans: the search of section 3, then the trace number of each span. The short way (idea f): the trace number of each piece that matches and of each span that has the word inline; no step 2. "Count": config `piece`, where the list of a piece that is the only one of its trace that matches is not read: its length is the count (idea g). Today a count of one word alone reads no list at all when the segment has no deleted span; the rule counts its entries anyway.', '');
const tq = [];
for (const [data] of DATA) {
  if (!have(`pieces-1b-${data}-zstd3-b16384.json`)) continue;
  const k = read(`pieces-1b-${data}-zstd3-b16384.json`).queries.work_by_kind;
  for (const kind of KINDS.filter(kind => k[kind]?.trace_query)) {
    const v = k[kind], t = v.trace_query, c = v.configs.piece;
    tq.push([data, kind, num(t.steps_today), times(t.ratio_through_the_spans), times(t.ratio_the_short_way), times(ratio(c.steps, v.today.steps)), times(ratio(c.steps_of_a_count_with_list_lengths, v.today.steps))]);
  }
}
table(['Data set', 'Kind', 'Traces: steps today', 'Traces: through the spans / today', 'Traces: the short way / today', 'Spans: `piece` / today', 'Count with list lengths / today'], tq);

out.push('## 6. The bad case of step 1: a long phrase', '',
  'For each data set, the phrase needle with the highest ratio in step 1. `b` finds the border from the rarest word, with one pass over its list.', '');
const bad = [];
for (const [data] of DATA) {
  if (!have(`pieces-1b-${data}-zstd3-b16384.json`)) continue;
  const rows = read(`pieces-1b-${data}-zstd3-b16384.json`).queries.needles.filter(n => n.kind === 'phrase' && n.work_today.steps > 0 && !n.group.includes('new in step 1b'));
  const worst = rows.reduce((a, b) => (b.steps_with_pieces.step1 / b.work_today.steps > a.steps_with_pieces.step1 / a.work_today.steps ? b : a));
  const s = worst.steps_with_pieces, t = worst.work_today.steps;
  bad.push([data, `\`${worst.needle.startsWith('sha256:') ? worst.needle : 'made-up words'}\``, worst.parts[0].positions, worst.spans, num(t), num(s.step1), times(s.step1 / t), num(s.b), times(s.b / t), num(s.new), times(s.new / t),
    `${worst.work_with_pieces.step1.tantivy_queries} / ${worst.work_with_pieces.new.tantivy_queries}`]);
}
table(['Data set', 'Needle', 'Positions', 'Spans', 'Steps today', 'Steps, `step1`', '', 'Steps, `b`', '', 'Steps, `new`', '', 'Tantivy queries: `step1` / `new`'], bad);

// ---------- checks ----------
out.push('## 7. The checks', '');
const checks = [];
for (const [data] of DATA) {
  for (const [key, , label] of SETTINGS) {
    if (!have(`pieces-1b-${data}-${key}.json`)) continue;
    const r = read(`pieces-1b-${data}-${key}.json`), q = r.queries, m = r.merge_check;
    checks.push([data, label, num(r.cut_check.texts_checked), r.cut_check.texts_whose_words_or_positions_differ, r.cut_check.middle_pieces_under_8_positions, m.after.spans_whose_recipe_differs,
      `${num(m.piece_lengths.pieces_checked)} / ${m.piece_lengths.pieces_whose_length_differs}`, `${m.texts_read_back.spans_with_a_recipe_read} / ${m.texts_read_back.texts_that_differ}`,
      q ? `${q.answers.needles} x ${q.answers.configs}` : 'no queries', q ? q.answers.needle_runs_with_a_wrong_answer_with_pieces : 'n/a', q ? q.answers.needles_with_a_wrong_answer_today : 'n/a',
      q ? (Object.entries(q.benchmark).map(([k, v]) => `${k} ${v.ok ? 'ok' : 'FAIL'}`).join(', ') || 'none') : 'n/a', r.stop.length ? r.stop.join('; ') : 'none']);
  }
}
table(['Data set', 'Settings', 'Texts cut', 'Words or positions differ (C1)', 'Middle pieces under 8 positions (C2)', 'Recipes that differ after the merges', 'Piece lengths checked / differ', 'Texts read back / differ', 'Needles x configs', 'Needle runs with a wrong answer, pieces', 'Wrong answers of the control', 'Benchmark checks', 'Stop'], checks);

if (have('pieces-planted-bugs-step1b.jsonl')) {
  const lines = fs.readFileSync(path.join(here, 'pieces-planted-bugs-step1b.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l));
  out.push('Planted bugs (`bench/magpie/pieces-planted.sh`, on `dev` with its segments in time order and commits inside traces; `results/pieces-planted-bugs-step1b.jsonl`):', '');
  table(['Bug', 'Caught', 'By', 'Needles with a wrong answer, by config'], lines.map(l => [`\`${l.bug}\``, l.caught == null ? `no bug: exit ${l.run_on_dev_exit}` : l.caught ? 'yes' : '**NO**',
    [l.stop.length ? 'the run' : null, l.test_cut_rules.startsWith('failed') ? 'the test `cut_rules`' : null].filter(Boolean).join(', ') || '-',
    Object.entries(l.needles_with_a_wrong_answer_by_config).sort().map(([c, n]) => `${c} ${n}`).join(', ') || '-']));
}

console.log(out.join('\n'));
