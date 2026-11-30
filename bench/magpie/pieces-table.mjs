// Tables of `magpie-bench pieces` (ANU-72, step 1): the real bytes with pieces next to today's store and next to
// the estimates of docs/DESIGN-PIECES.md. Reads result files only. No times.
//   node bench/magpie/pieces-table.mjs [a second results folder] > results/pieces-real-TABLES.md
// Reads results/pieces-real-*.json, results/pieces-variant-*.json, results/disk-parts-*.json (today's store; also
// looked for in the second folder) and results/pieces-estimate/estimates.json.
import fs from 'node:fs';
import path from 'node:path';

const here = path.join(path.dirname(new URL(import.meta.url).pathname), '../../results');
const more = process.argv[2];
const read = f => JSON.parse(fs.readFileSync(f, 'utf8'));
const find = name => [here, more].filter(Boolean).map(d => path.join(d, name)).find(f => fs.existsSync(f));
const sum = o => Object.values(o).reduce((a, b) => a + b, 0);
const pct = (x, raw) => (100 * x / raw).toFixed(2);
const r3 = x => x == null ? 'n/a' : x.toFixed(3);
const num = x => x.toLocaleString('en-US');

const SETTINGS = [['zstd3-b16384', '', 'today', 'zstd 3, 16 KB blocks'], ['zstd9-b1048576', '-zstd9-b1048576', 'zstd 9, 1 MB', 'zstd 9, 1 MB blocks']];
const DATA = [
  ['heavy', 'heavy', 'heavy'],
  ['small', 'small', 'small'],
  ['real-swe-smith', 'real-swe-smith', 'real-swe-smith'],
  ['real-wildchat', 'real-wildchat', 'real-wildchat'],
  ['real-swe-smith-full-history', 'real-swe-smith', 'swe-smith, full history'],
  ['real-lmcache', 'real-lmcache', null],
  ['real-lmcache-new', 'real-lmcache-new', null],
];
const estimates = read(path.join(here, 'pieces-estimate/estimates.json'));

const rows = [];
for (const [data, store, estName] of DATA) {
  for (const [key, suffix, estSettings, label] of SETTINGS) {
    const f = path.join(here, `pieces-real-${data}-${key}.json`);
    if (!fs.existsSync(f)) continue;
    const r = read(f);
    const partsFile = find(`disk-parts-${store}${suffix}.json`);
    const today = partsFile ? read(partsFile) : null;
    const traces = today ? sum(today.files.traces) : null;
    const raw = r.raw_bytes;
    const p = r.pieces_index, t = r.today_index;
    const est = estimates.find(e => e.data === estName && e.settings === estSettings && e.rule === '1k');
    rows.push({ data, label, key, r, raw, p, t, est, traces, partsFile,
      // a store of today for this very data exists only when the data is a file as it is
      todayReal: today && data === store ? today.disk_bytes / today.raw.file_bytes : null,
      rawSame: today && data === store ? today.raw.file_bytes === raw : null,
      control: t && traces != null ? (t.bytes + traces) / raw : null,
      pieces: traces != null ? (p.bytes + traces) / raw : null,
    });
  }
}

const out = [];
const table = (head, lines) => out.push(`| ${head.join(' | ')} |`, `|${head.map(() => '---').join('|')}|`, ...lines.map(l => `| ${l.join(' | ')} |`), '');

out.push('# `magpie-bench pieces`: real bytes and counted work (ANU-72, step 1)', '',
  'Made by `node bench/magpie/pieces-table.mjs` from `results/pieces-real-*.json`. One machine. Bytes and counts; no time was measured.',
  'The pieces index is a throw-away Tantivy index with the documents of `docs/DESIGN-PIECES.md` (the store was not changed). "Control" is the same program with every text on its span, as today.',
  'A total is the span index plus the traces index of today\'s store of the same data (`disk-parts-*.json`): the traces index holds no text and does not change with pieces.', '');

out.push('## 1. Store bytes / raw bytes', '');
table(['Data set', 'Settings', 'Today, real store', 'Control (this program)', 'Estimate of the design', '**With pieces, real**', 'Real minus estimate', 'Pieces / today'],
  rows.map(x => [x.data, x.label, r3(x.todayReal), r3(x.control), x.est ? r3(x.est.with_pieces) : 'none', `**${r3(x.pieces)}**`,
    x.est && x.pieces != null ? `${((x.pieces - x.est.with_pieces) * 100).toFixed(1)} points` : 'n/a', x.pieces != null ? (x.pieces / (x.todayReal ?? x.control)).toFixed(2) : 'n/a']));
out.push('Raw of `real-swe-smith-full-history`: the file with each model input replaced by its whole context (the rule of the estimate). Its "today" has no real store: the control is the measurement.', '');

out.push('## 2. The parts, in percent of raw', '',
  '"Pieces stored" and "spans stored" are each kind written alone through Tantivy\'s doc store writer with the same settings; the real `.store` files hold both in one stream ("stored, file"). The lists and positions of the pieces are without the two marks; the marks are in "piece documents". "Piece documents" is what the index grew by, against the control, outside text: columns, the lists of the fields that are not text, fieldnorms, the marks. "Rest": everything else of the span index.', '');
for (const x of rows) {
  const { p, raw, r } = x;
  const P = p.parts, per = p.per_piece_and_per_run, m = p.marks;
  const idx = v => v.span_lists + v.positions + v.word_lists;
  const lists = P.pieces_index.span_lists - m.list_bytes, places = P.pieces_index.positions - m.position_bytes;
  const recipes = P.recipe_columns.r_in + P.recipe_columns.r_out;
  const inline = idx(P.inline_text_index.input) + idx(P.inline_text_index.output);
  const pieceDocs = per ? per.sum : null;
  const rest = pieceDocs == null ? null : p.bytes - P.stored_documents - lists - places - P.pieces_index.word_lists - recipes - inline - pieceDocs;
  x.cmp = { stored: P.stored_documents + inline, lists, places, recipes, pieceDocs, rest: rest == null ? null : rest + P.pieces_index.word_lists + (x.traces ?? 0) };
  out.push(`### ${x.data}, ${x.label}`, '');
  table(['Part', 'Real, % of raw', 'Bytes'], [
    ['Pieces stored (alone)', pct(P.stored_alone.piece_documents_alone, raw), num(P.stored_alone.piece_documents_alone)],
    ['Spans stored (alone): span fields, inline text, end bytes', pct(P.stored_alone.span_documents_alone, raw), num(P.stored_alone.span_documents_alone)],
    ['Stored, file (both in one stream)', pct(P.stored_documents, raw), num(P.stored_documents)],
    ['Pieces: span lists', pct(lists, raw), num(lists)],
    ['Pieces: positions', pct(places, raw), num(places)],
    ['Pieces: word lists', pct(P.pieces_index.word_lists, raw), num(P.pieces_index.word_lists)],
    ['Recipe columns', pct(recipes, raw), num(recipes)],
    ['Inline text: lists, positions, word lists', pct(inline, raw), num(inline)],
    ['Piece documents', pieceDocs == null ? 'n/a' : pct(pieceDocs, raw), pieceDocs == null ? 'n/a' : num(pieceDocs)],
    ['Rest of the span index', rest == null ? 'n/a' : pct(rest, raw), rest == null ? 'n/a' : num(rest)],
    ['**Span index with pieces**', `**${pct(p.bytes, raw)}**`, num(p.bytes)],
    ['Traces index (today\'s store)', x.traces == null ? 'n/a' : pct(x.traces, raw), x.traces == null ? 'n/a' : num(x.traces)],
    ['Control: span index as today', x.t ? pct(x.t.bytes, raw) : 'n/a', x.t ? num(x.t.bytes) : 'n/a'],
  ]);
  out.push(`Counts: ${num(r.counts.spans)} spans, ${num(r.counts.pieces)} pieces (${num(r.counts.piece_bytes)} bytes; biggest ${num(r.counts.biggest_piece)}), ${num(r.counts.pieces_named_by_recipes)} named by ${num(r.counts.texts_with_a_recipe)} recipes in ${num(r.counts.runs)} runs, ${num(r.counts.pieces_found_by_their_start)} pieces found by their start, ${(100 * r.counts.share_of_text_in_pieces_that_is_a_repeat).toFixed(1)}% of the text in pieces is a repeat, ${num(r.counts.inline_texts)} inline texts (${num(r.counts.inline_bytes)} bytes). Segments: ${p.tantivy.segments}.`, '');
}

out.push('## 3. The estimates of the design against the real bytes, in percent of raw', '',
  'Estimate: `results/pieces-estimate/estimates.json` (rule `1k`). "Stored" = pieces stored + span documents + inline text with its index (the estimate\'s `pieces_stored` + `inline_and_span_docs`). "Rest" has the word lists and the traces index, as in the estimate.', '');
table(['Data set', 'Settings', 'Stored: est. / real', 'Lists: est. / real', 'Positions: est. / real', 'Recipes: est. / real', 'Piece documents: est. / real', 'Rest: est. / real', 'Total: est. / real'],
  rows.filter(x => x.est && x.cmp.rest != null).map(x => {
    const e = x.est.parts_pct_of_raw, c = x.cmp, raw = x.raw;
    const two = (a, b) => `${a.toFixed(2)} / ${pct(b, raw)}`;
    return [x.data, x.label, two(e.pieces_stored + e.inline_and_span_docs, c.stored), two(e.pieces_lists, c.lists), two(e.pieces_places, c.places), two(e.recipes, c.recipes), two(e.piece_docs, c.pieceDocs), two(e.rest, c.rest),
      `${(100 * x.est.with_pieces).toFixed(1)} / ${(100 * x.pieces).toFixed(1)}`];
  }));

out.push('## 4. A piece document and a recipe run, in real bytes', '',
  'The design assumed 20 bytes per piece document and 5 bytes per run.', '');
table(['Data set', 'Pieces', 'Bytes per piece document', 'of it: columns / lists / fieldnorms / marks', 'Without fieldnorms', 'Stored bytes per piece that are not text (before compression)', 'Runs', 'Recipe column bytes per run'],
  rows.filter(x => x.key === 'zstd3-b16384' && x.p.per_piece_and_per_run).map(x => {
    const q = x.p.per_piece_and_per_run, b = q.bytes_per_piece_by_part;
    return [x.data, num(q.pieces), q.bytes_per_piece, `${b.columns} / ${b.lists_and_word_lists} / ${b.fieldnorms} / ${b.marks}`, q.bytes_per_piece_without_fieldnorms, q.stored_bytes_per_piece_that_are_not_text_before_compression, num(q.recipe_runs), q.recipe_column_bytes_per_run];
  }));

out.push('## 5. The checks', '');
table(['Data set', 'Settings', 'Texts cut', 'Texts whose words or positions differ (C1)', 'Middle pieces under 8 positions (C2)', 'Recipes that differ after the merges', 'Segments merged', 'Texts read back / differ', 'Needles', 'Wrong answers with pieces', 'Wrong answers of the control', 'Benchmark checks'],
  rows.map(x => {
    const { r } = x, m = r.merge_check, q = r.queries;
    const bench = q ? Object.entries(q.benchmark).map(([k, v]) => `${k} ${v.ok ? 'ok' : 'FAIL'}`).join(', ') || 'none' : 'n/a';
    return [x.data, x.label, num(r.cut_check.texts_checked), r.cut_check.texts_whose_words_or_positions_differ, r.cut_check.middle_pieces_under_8_positions, m.after.spans_whose_recipe_differs,
      `${m.segments_before_the_merges} to ${m.segments_after}`, `${m.texts_read_back.spans_with_a_recipe_read} / ${m.texts_read_back.texts_that_differ}`,
      q ? q.answers.needles : 'n/a', q ? q.answers.needles_with_a_wrong_answer_with_pieces : 'n/a', q ? q.answers.needles_with_a_wrong_answer_today : 'n/a', bench];
  }));
out.push('How hard the phrase needles test the borders (from the scan of the raw texts):', '');
table(['Data set', 'Phrase needles', 'with a match over a border', 'with a match over two borders or more', 'Spans found only over one border', 'Spans found only over two borders or more', 'Spans in all answers'],
  rows.filter(x => x.key === 'zstd3-b16384' && x.r.queries).map(x => {
    const a = x.r.queries.answers, ph = a.phrases;
    return [x.data, ph.needles, ph.needles_with_a_match_over_a_border, ph.needles_with_a_match_over_two_borders_or_more, num(ph.spans_found_only_over_one_border), num(ph.spans_found_only_over_two_borders_or_more), num(a.spans_in_all_answers)];
  }));

out.push('## 6. Counted work of a query: with pieces / today', '',
  'Steps = list entries + positions + words of word lists walked + piece column values + `p_trace` list entries + recipe values, summed over the needles of a kind. The rule of the count is at the top of `bench/magpie/src/pieces/query.rs`. Not a time.', '');
for (const x of rows.filter(x => x.key === 'zstd3-b16384' && x.r.queries)) {
  out.push(`### ${x.data}`, '');
  table(['Kind of needle', 'Needles', 'Steps: pieces / today', 'Median of a needle', 'List entries', 'Positions', 'Steps today', 'Steps with pieces', 'of them: lists and positions / piece columns / p_trace entries / recipe values', 'Steps if the trace term were on spans only'],
    Object.entries(x.r.queries.work_by_kind).map(([kind, v]) => {
      const w = v.with_pieces, t = v.today;
      const spansOnly = w.steps - w.p_trace_list_entries + w.spans_tested;
      return [kind, v.needles, v.steps_ratio ?? 'n/a', v.median_steps_ratio_of_a_needle ?? 'n/a', v.list_entries_ratio ?? 'n/a', v.positions_ratio ?? 'n/a', num(t.steps), num(w.steps),
        `${num(w.list_entries + w.positions + w.words_of_word_lists_walked)} / ${num(w.piece_column_values)} / ${num(w.p_trace_list_entries)} / ${num(w.recipe_values)}`,
        t.steps ? `x${(spansOnly / t.steps).toFixed(spansOnly / t.steps >= 10 ? 1 : 2)}` : 'n/a'];
    }));
}

// Other shapes: runs with `sizes-only`.
const variants = fs.readdirSync(here).filter(f => f.startsWith('pieces-variant-') && f.endsWith('.json')).sort().map(f => [f, read(path.join(here, f))]);
if (variants.length) {
  out.push('## 7. Other shapes, measured (the pieces index only; no queries)', '',
    'Each row is a run with `sizes-only`. The first row of a data set is the design (from the full run with the same settings).', '');
  const line = (name, r, base) => {
    const s = r.settings, p = r.pieces_index, P = p.parts;
    const recipes = P.recipe_columns.r_in + P.recipe_columns.r_out;
    return [r.data, `zstd ${s.zstd_level}, ${s.block_bytes} B`, name, s.piece_target_bytes, s.known_end_piece_rule ? 'yes' : 'no', s.recipe_value, s.piece_time, num(r.counts.pieces), num(r.counts.runs),
      (100 * r.counts.share_of_text_in_pieces_that_is_a_repeat).toFixed(1) + '%', num(recipes), (recipes / r.counts.runs).toFixed(2), num(p.bytes), pct(p.bytes, r.raw_bytes), base === null ? '0' : base ? ((p.bytes - base) / r.raw_bytes * 100).toFixed(2) : 'n/a'];
  };
  const lines = [];
  const seen = new Set();
  for (const [f, r] of variants) {
    const key = `zstd${r.settings.zstd_level}-b${r.settings.block_bytes}`;
    const base = rows.find(x => x.data === r.data && x.key === key);
    if (base && !seen.has(r.data + key)) {
      seen.add(r.data + key);
      lines.push(line('the design', base.r, null));
    }
    lines.push(line(f.replace('pieces-variant-', '').replace('.json', ''), r, base?.p.bytes));
  }
  table(['Data set', 'Settings', 'Run', 'Piece target', 'Known end piece', 'Recipe value', 'Piece time', 'Pieces', 'Runs', 'Repeat share', 'Recipe column bytes', 'per run', 'Span index bytes', '% of raw', 'Points of raw against the design'], lines);
}

// The stop rules of the design (section 10, step 1).
out.push('## 8. The stop rules of the design', '');
const at = (data, key) => rows.find(x => x.data === data && x.key === key);
const rule = (text, x, limit, below) => {
  if (!x || x.pieces == null) return [text, 'not run', 'n/a'];
  const ok = below ? x.pieces < limit : x.pieces <= limit;
  return [text, r3(x.pieces), ok ? 'holds' : '**MISSED**'];
};
const settingsOnly = find('disk-parts-real-swe-smith-zstd9-b1048576.json');
const so = settingsOnly ? read(settingsOnly).disk_per_raw : 0.332;
const c1 = rows.reduce((a, x) => a + x.r.cut_check.texts_whose_words_or_positions_differ, 0);
const wrong = rows.reduce((a, x) => a + (x.r.queries ? x.r.queries.answers.needles_with_a_wrong_answer_with_pieces : 0), 0);
const needlesRun = rows.reduce((a, x) => a + (x.r.queries ? x.r.queries.answers.needles : 0), 0);
const textsCut = rows.reduce((a, x) => a + x.r.cut_check.texts_checked, 0);
table(['Rule', 'Measured', 'Result'], [
  rule('`heavy` at most 0.26 of raw, with today\'s blocks', at('heavy', 'zstd3-b16384'), 0.26),
  rule('`heavy` at most 0.26, with zstd 9 and 1 MB blocks', at('heavy', 'zstd9-b1048576'), 0.26),
  rule('swe-smith with the full history at most 0.06, with today\'s blocks', at('real-swe-smith-full-history', 'zstd3-b16384'), 0.06),
  rule('swe-smith with the full history at most 0.06, with zstd 9 and 1 MB blocks', at('real-swe-smith-full-history', 'zstd9-b1048576'), 0.06),
  rule(`\`real-swe-smith\` with zstd 9 and 1 MB blocks smaller than "settings only" (${so.toFixed(3)})`, at('real-swe-smith', 'zstd9-b1048576'), so, true),
  ['No text whose words or positions change with the cut', `${c1} of ${num(textsCut)} texts (all runs)`, c1 === 0 ? 'holds' : '**MISSED**'],
  ['No wrong answer', `${wrong} of ${num(needlesRun)} needle runs`, wrong === 0 ? 'holds' : '**MISSED**'],
]);
const bad = rows.filter(x => x.rawSame === false).map(x => x.data);
if (bad.length) out.push(`NOTE: the raw bytes of this program differ from those of today's store file for: ${[...new Set(bad)].join(', ')}.`, '');
out.push('Sources of "today": ' + [...new Set(rows.map(x => x.partsFile).filter(Boolean))].map(f => '`' + path.relative(path.join(here, '..'), f) + '`').join(', ') + '.', '');
console.log(out.join('\n'));
