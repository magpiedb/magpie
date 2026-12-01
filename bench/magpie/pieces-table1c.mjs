// Tables of ANU-72 step 1c: W (the words of the texts kept as pieces also on the span, with span ids only) and
// R (a long text is kept as pieces only when a share of it is a repeat), next to step 1b and next to today.
// Reads result files only. Bytes and counts. No times.
//   node bench/magpie/pieces-table1c.mjs > results/pieces-1c-TABLES.md
// Reads results/pieces-1c-*.json (bench/magpie/pieces1c.sh), results/pieces-1b-*.json (step 1b),
// results/disk-parts-*.json (the traces index of today's store) and results/pieces-planted-bugs-step1c.jsonl.
import fs from 'node:fs';
import path from 'node:path';

const here = process.env.RESULTS || path.join(path.dirname(new URL(import.meta.url).pathname), '../../results');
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
  ['real-lmcache-new', 'real-lmcache-new'], ['real-lmcache', 'real-lmcache'], ['real-swe-smith-full-history', 'real-swe-smith'],
];
const RUNS = [['all', 'every long text as pieces'], ['repeat25', 'R 0.25'], ['repeat50', 'R 0.5'], ['repeat75', 'R 0.75']];
const SETTINGS = [[3, 16384, '', 'zstd 3, 16 KB blocks'], [9, 1048576, '-zstd9-b1048576', 'zstd 9, 1 MB blocks']];
const CONFIGS = ['new', 'w', 'w+filter'];
const KINDS = [
  'word: rare (under 0.1% of spans)', 'word: common (0.1% to 50%)', 'word: in most spans (50% or more)', 'two words', 'letters inside a word',
  'phrase: every match inside a piece or inline', 'phrase: some matches over a border', 'phrase: found only over a border in some span', 'phrase: not in the data',
  'phrase: over a cut, one word changed (new in step 1b)', 'phrase: three words from three texts (new in step 1c)',
];
const PHRASES = KINDS.filter(k => k.startsWith('phrase'));

const out = [];
const table = (head, lines) => out.push(`| ${head.join(' | ')} |`, `|${head.map(() => '---').join('|')}|`, ...lines.map(l => `| ${l.join(' | ')} |`), '');
const file = (data, run) => `pieces-1c-${data}-${run}.json`;
const runs = {};
for (const [data] of DATA) for (const [run] of RUNS) if (have(file(data, run))) (runs[data] ??= {})[run] = read(file(data, run));
const sets = DATA.filter(d => runs[d[0]]?.all);

out.push('# Words on the span (W), and pieces only for text that repeats (R) (ANU-72, step 1c)', '',
  'Made by `node bench/magpie/pieces-table1c.mjs` from `results/pieces-1c-*.json` (runs of `bench/magpie/pieces1c.sh`). One machine. Bytes and counts; **no time was measured**.',
  'The pieces index is a throw-away Tantivy index (the store was not changed). "Today" is the control: the same program with every text on its span.', '',
  '- **Step 1b**: every text of 256 bytes or more is kept as pieces; every search goes from pieces to spans (`PieceJoin`).',
  '- **W**: a span whose text is kept as pieces also has the words of that text, in a field for each text field (`w_in`, `w_out`) with span ids only (no positions, no counts). A search for one word (a word, each word of "two words", letters inside a word) reads span lists only.',
  '- **R 0.25 / 0.5 / 0.75**: a text of 256 bytes or more is kept as pieces only when that share of its bytes or more is in pieces that its trace has seen before in the same hour (in a piece, in an inline text, or earlier in the same text). Else it stays on the span, as today. The writer remembers the hash of each piece of an inline text; a piece first seen inline is stored a second time when a later text is kept as pieces.',
  '- **W+R**: both.', '',
  'Each data set has four indexes (every long text as pieces; R with each share), each with the words fields. Three configs are counted on each index:', '');
const firstRun = sets[0] ? runs[sets[0][0]].all : null;
if (firstRun) table(['Config', 'What'], firstRun.queries.configs.map(c => [`\`${c.name}\``, c.what]));
out.push('"Step 1b" in the tables is config `new` on the index with every long text as pieces, and its bytes are that index without the words fields. "R" alone is config `new` on an R index, and its bytes are that index without the words fields.', '');

// ---------- 1. bytes ----------
out.push('## 1. Store bytes / raw bytes', '',
  'A total is the span index (without `s_trace`, as the proposal of step 1b) plus the traces index of today\'s store of the same data (`disk-parts-*.json`, as the tables of steps 1 and 1b). The zstd 9 rows are not a second index: the stored documents of the index were written again with zstd 9 and 1 MB blocks through Tantivy\'s `StoreWriter`, and replace its `.store` files (section 7 has the check of this against the built indexes of step 1b). **Bold**: the smallest of a row. Under 1.00 in the last column: smaller than today.', '');
const bytesRows = [];
const total = (r, level, words) => {
  const p = r.pieces_index, b = p.bytes_with_other_doc_store_settings.find(x => x.zstd_level === level).bytes;
  return b - p.parts.join_fields.not_kept - (words ? 0 : p.parts.words_fields.sum);
};
for (const [data, store] of sets) {
  for (const [level, , suffix, label] of SETTINGS) {
    const a = runs[data].all, raw = a.raw_bytes;
    const parts = have(`disk-parts-${store}${suffix}.json`) ? read(`disk-parts-${store}${suffix}.json`) : null;
    const traces = parts ? sum(parts.files.traces) : 0;
    const of = x => (x + traces) / raw;
    const today = of(a.today_index.bytes_with_other_doc_store_settings.find(x => x.zstd_level === level).bytes);
    const cells = [['1b', of(total(a, level, false))], ['W', of(total(a, level, true))]];
    for (const [run, name] of RUNS.slice(1)) if (runs[data][run]) cells.push([name, of(total(runs[data][run], level, false))]);
    for (const [run, name] of RUNS.slice(1)) if (runs[data][run]) cells.push([`W+${name}`, of(total(runs[data][run], level, true))]);
    bytesRows.push({ data, label, level, today, cells, traces: parts ? traces / raw : null });
  }
}
if (bytesRows.length) {
  const names = bytesRows[0].cells.map(c => c[0]);
  table(['Data set', 'Settings', 'Today', ...names.map(n => n === '1b' ? 'Step 1b' : n), 'Best with pieces / today'],
    bytesRows.map(x => {
      const best = Math.min(...x.cells.map(c => c[1]));
      return [x.data, x.label, r3(x.today), ...names.map(n => { const c = x.cells.find(c => c[0] === n); return c ? (c[1] === best ? `**${r3(c[1])}**` : r3(c[1])) : 'n/a'; }), (best / x.today).toFixed(2)];
    }));
}

// ---------- 2. by part ----------
out.push('## 2. The span index by part, % of the raw bytes', '',
  'Zstd 3 and 16 KB blocks, as built; "stored, zstd 9" is the stored documents written again with zstd 9 and 1 MB blocks. "Pieces: lists / positions / word lists": the index of the text of the pieces (`p_text`). "Inline": the index of the texts that stay on the span (`input`, `output`). "Search fields": `p_num`, `p_len`, `p_trace`, `r_piece` (the fields of step 1b without `s_trace`). "Words fields": `w_in` and `w_out`, lists and word lists; they are in the W columns of section 1 only. "Rest": the other fields of a span, fieldnorms, file ends. The row "today" is the control.', '');
for (const [data] of sets) {
  const a = runs[data].all, raw = a.raw_bytes, t = a.today_index;
  const tu = t.tantivy, three = (u, kind) => (u[kind].input || 0) + (u[kind].output || 0);
  const z9 = v => v.written_again.find(x => x.zstd_level === 9).all_in_the_order_of_the_index;
  const lines = [['today', pct(t.files.store, raw), pct(z9(t.stored), raw), '-', '-', '-', pct(three(tu, 'span_lists'), raw), pct(three(tu, 'positions'), raw), pct(three(tu, 'word_lists'), raw), '-', '-', '-',
    pct(t.bytes - t.files.store - three(tu, 'span_lists') - three(tu, 'positions') - three(tu, 'word_lists'), raw), pct(t.bytes, raw)]];
  for (const [run, name] of RUNS) {
    const r = runs[data][run];
    if (!r) continue;
    const p = r.pieces_index.parts, pi = p.pieces_index, ii = p.inline_text_index, j = p.join_fields;
    const inl = k => ii.input[k] + ii.output[k];
    lines.push([name, pct(p.stored_documents, raw), pct(z9(r.pieces_index.stored), raw), pct(pi.span_lists, raw), pct(pi.positions, raw), pct(pi.word_lists, raw), pct(inl('span_lists'), raw), pct(inl('positions'), raw), pct(inl('word_lists'), raw),
      pct(p.recipe_columns.r_in + p.recipe_columns.r_out, raw), pct(j.sum - j.not_kept, raw), pct(p.words_fields.sum, raw), pct(p.rest, raw), pct(p.total - j.not_kept, raw)]);
  }
  out.push(`### ${data}`, '');
  table(['Index', 'Stored', 'Stored, zstd 9', 'Pieces: lists', 'Pieces: positions', 'Pieces: word lists', 'Inline: lists', 'Inline: positions', 'Inline: word lists', 'Recipes', 'Search fields', 'Words fields', 'Rest', 'Sum (with the words fields)'], lines);
}

// ---------- 3. the words fields ----------
out.push('## 3. The words fields alone', '',
  'Bytes of `w_in` + `w_out`: the span lists (one entry for each different word of a text kept as pieces, on its span) and the word lists. "Today\'s lists": the span lists of `input` + `output` of the control, which also hold a count for each entry. "Entries / today": list entries of the words fields against the list entries of today\'s two text fields.', '');
table(['Data set', 'Index', 'Span lists, bytes', 'Word lists, bytes', 'Sum, % of raw', 'List entries', 'Bytes per entry', 'Today\'s lists, % of raw', 'Entries / today'],
  sets.flatMap(([data]) => RUNS.filter(([run]) => runs[data][run]).map(([run, name]) => {
    const r = runs[data][run], raw = r.raw_bytes, w = r.pieces_index.parts.words_fields, tf = r.pieces_index.text_fields, a = runs[data].all.today_index;
    const lists = w.w_in.span_lists + w.w_out.span_lists, words = w.w_in.word_lists + w.w_out.word_lists, entries = tf.w_in.span_list_entries + tf.w_out.span_list_entries;
    const todayLists = (a.tantivy.span_lists.input || 0) + (a.tantivy.span_lists.output || 0), todayEntries = a.text_fields.input.span_list_entries + a.text_fields.output.span_list_entries;
    return [data, name, num(lists), num(words), pct(w.sum, raw), num(entries), entries ? (lists / entries).toFixed(2) : 'n/a', pct(todayLists, raw), (entries / todayEntries).toFixed(3)];
  })));

// ---------- 4. inline or pieces ----------
out.push('## 4. Where the text is: inline or pieces', '',
  'Shares of the text bytes (input + output of every span). "Short": texts under 256 bytes. "Long, inline": texts of 256 bytes or more that stay on the span because too little of them is a repeat (R). "Their bytes seen before": the bytes of those inline texts that were in pieces the trace had seen: pieces would have kept them once. "Stored twice": bytes of pieces whose text was first stored in an inline text. "New in pieces": the bytes of the pieces made, of the text kept as pieces (the rest of that text is a repeat and costs a recipe value).', '');
table(['Data set', 'Index', 'Short, inline', 'Long, inline', 'As pieces', 'Long texts inline / as pieces', 'Their bytes seen before, % of text', 'Stored twice, % of text', 'Pieces', 'Piece bytes, % of text', 'New in pieces'],
  sets.flatMap(([data]) => RUNS.filter(([run]) => runs[data][run]).map(([run, name]) => {
    const c = runs[data][run].counts, t = c.text_bytes;
    return [data, name, `${pct(c.inline_bytes, t)}%`, `${pct(c.bytes_of_long_texts_that_stay_inline, t)}%`, `${pct(c.bytes_of_texts_with_a_recipe, t)}%`, `${num(c.long_texts_that_stay_inline)} / ${num(c.texts_with_a_recipe)}`,
      pct(c.their_bytes_in_pieces_seen_before, t), pct(c.piece_bytes_first_seen_in_an_inline_text, t), num(c.pieces), pct(c.piece_bytes, t), c.bytes_of_texts_with_a_recipe ? `${(100 * (1 - c.share_of_text_in_pieces_that_is_a_repeat)).toFixed(1)}%` : 'n/a'];
  })));

// ---------- 5. counted steps ----------
out.push('## 5. Counted steps of a search: with pieces / today', '',
  'Steps = list entries + positions + words of word lists walked + piece column values + piece list entries + scan list entries + recipe values, summed over the needles of a kind (the rule is at the top of `bench/magpie/src/pieces/join.rs`). A look-up of a word in a word list is not a step. Under each index: config `new` (the search of step 1b), `w`, `w+filter`. "1b, its file": config `new` in `results/pieces-1b-*.json`; the first `new` column must give the same number (same needles, same rule, same pieces). **A step is not a time**: the timed runs of step 1b gave 2 to 9 times for phrases whose counted steps were 1.0 to 1.4 times.', '',
  'The needles of step 1b are the same here; the last kind is new (40 phrases of three words, each from another sample text).', '');
const head5 = ['Kind of needle', 'Needles', 'Steps today', '1b, its file', ...RUNS.flatMap(([, name]) => CONFIGS.map(c => `${name === 'every long text as pieces' ? 'All' : name}: \`${c}\``))];
for (const [data] of sets) {
  const a = runs[data].all, k = a.queries.work_by_kind;
  const old = have(`pieces-1b-${data}-zstd3-b16384.json`) ? read(`pieces-1b-${data}-zstd3-b16384.json`).queries.work_by_kind : {};
  out.push(`### ${data}`, '', `${a.queries.answers.needles} needles. Segments of the index with every long text as pieces: ${a.queries.segments.pieces}.`, '');
  table(head5, KINDS.filter(kind => k[kind]).map(kind => {
    const t = k[kind].today.steps;
    const o = old[kind] ? times(ratio(old[kind].configs.new.steps, old[kind].today.steps)) + (old[kind].configs.new.steps === k[kind].configs.new.steps && old[kind].today.steps === t ? '' : ' (**differs**)') : 'none';
    return [kind, k[kind].needles, num(t), o, ...RUNS.flatMap(([run]) => CONFIGS.map(c => { const v = runs[data][run]?.queries.work_by_kind[kind]; return v ? times(ratio(v.configs[c].steps, v.today.steps)) : 'n/a'; }))];
  }));
}

// ---------- 6. the first filter ----------
out.push('## 6. The first filter of a phrase', '',
  'Config `w+filter` against `w`, for the phrase kinds, on two indexes. "No step": the needles for which the filter left no span in any segment, so the pieces search ran no step 1 and no step 2 (it opened no piece list and no column); the query then is the inline phrase query and the filter. "Tested one by one": needles where step 2 tested the spans of the filter and read no list "piece -> spans". Steps as in section 5; look-ups are look-ups of a word in a word list.', '');
table(['Data set', 'Index', 'Kind', 'Needles', 'No step', 'Tested one by one', 'Steps `w` / today', 'Steps `w+filter` / today', 'Look-ups: today / `w` / `w+filter`'],
  sets.flatMap(([data]) => ['all', 'repeat50'].filter(run => runs[data][run]).flatMap(run => PHRASES.filter(kind => runs[data][run].queries.work_by_kind[kind]).map(kind => {
    const q = runs[data][run].queries, v = q.work_by_kind[kind], rows = q.needles.filter(n => n.group === kind);
    const f = n => n.work_with_pieces['w+filter'];
    return [data, RUNS.find(r => r[0] === run)[1], kind, v.needles, rows.filter(n => f(n).step1_segments === 0).length, rows.filter(n => f(n).first_filter_segments_where_step_2_tested_its_spans > 0).length,
      times(ratio(v.configs.w.steps, v.today.steps)), times(ratio(v.configs['w+filter'].steps, v.today.steps)), `${num(v.today.word_list_lookups)} / ${num(v.configs.w.word_list_lookups)} / ${num(v.configs['w+filter'].word_list_lookups)}`];
  }))));

// ---------- 7. checks ----------
out.push('## 7. The checks', '',
  'Every answer of every config was compared with a scan of the raw texts. "One word, steps = today": the needles of one plain word, and how many of them read another number of steps with the words fields than today (each span of today\'s list must be once in the inline list or once in the list of the words field). "Inline and pieces": needles with a span found in a long text that stays inline and a span found in a text kept as pieces (all needles / phrases).', '');
table(['Data set', 'Index', 'Texts cut', 'Words or positions differ (C1)', 'Middle pieces under 8 positions (C2)', 'Recipes that differ after the merges', 'Piece lengths checked / differ', 'Texts read back / differ', 'Needles x configs', 'Wrong answers, pieces', 'Wrong answers, today', 'One word: needles / steps not today\'s', 'Inline and pieces: needles / phrases', 'Benchmark checks', 'Stop'],
  sets.flatMap(([data]) => RUNS.filter(([run]) => runs[data][run]).map(([run, name]) => {
    const r = runs[data][run], q = r.queries, m = r.merge_check, w = q.answers.where_the_matches_are;
    return [data, name, num(r.cut_check.texts_checked), r.cut_check.texts_whose_words_or_positions_differ, r.cut_check.middle_pieces_under_8_positions, m.after.spans_whose_recipe_differs,
      `${num(m.piece_lengths.pieces_checked)} / ${m.piece_lengths.pieces_whose_length_differs}`, `${m.texts_read_back.spans_with_a_recipe_read} / ${m.texts_read_back.texts_that_differ}`,
      `${q.answers.needles} x ${q.answers.configs}`, q.answers.needle_runs_with_a_wrong_answer_with_pieces, q.answers.needles_with_a_wrong_answer_today,
      `${q.answers.words.needles_of_one_word} / ${q.answers.words.needles_of_one_word_whose_steps_with_the_words_fields_are_not_the_steps_of_today}`,
      `${w.needles_with_spans_of_both_kinds} / ${w.phrases_with_spans_of_both_kinds}`,
      Object.entries(q.benchmark).map(([k, v]) => `${k} ${v.ok ? 'ok' : 'FAIL'}`).join(', ') || 'none', r.stop.length ? r.stop.join('; ') : 'none'];
  })));

out.push('The bytes with zstd 9 and 1 MB blocks are the stored documents written again, not a built index. The same sum on the files of step 1b against the indexes that step 1b built with zstd 9 and 1 MB blocks:', '');
table(['Data set', 'Built with zstd 9 (step 1b)', 'From the zstd 3 index, written again', 'Difference', 'Difference, % of raw'],
  DATA.filter(([data]) => have(`pieces-1b-${data}-zstd3-b16384.json`) && have(`pieces-1b-${data}-zstd9-b1048576.json`)).map(([data]) => {
    const a = read(`pieces-1b-${data}-zstd3-b16384.json`), b = read(`pieces-1b-${data}-zstd9-b1048576.json`), p = a.pieces_index;
    const again = p.bytes - p.files.store + p.stored.written_again.find(x => x.zstd_level === 9).all_in_the_order_of_the_index;
    return [data, num(b.pieces_index.bytes), num(again), num(again - b.pieces_index.bytes), ((again - b.pieces_index.bytes) / a.raw_bytes * 100).toFixed(3)];
  }));
out.push('The index without the words fields is the index minus the bytes that Tantivy reports for `w_in` and `w_out`; it was not built. On `real-lmcache-new`, that number for the index with every long text as pieces against the index that step 1b built with no words fields:', '');
if (runs['real-lmcache-new']?.all && have('pieces-1b-real-lmcache-new-zstd3-b16384.json')) {
  const a = runs['real-lmcache-new'].all.pieces_index, b = read('pieces-1b-real-lmcache-new-zstd3-b16384.json').pieces_index;
  table(['Built without the words fields (step 1b)', 'Index minus the words fields', 'Difference'], [[num(b.bytes_without_the_fields_not_kept), num(a.bytes_without_the_words_fields_and_the_fields_not_kept), num(a.bytes_without_the_words_fields_and_the_fields_not_kept - b.bytes_without_the_fields_not_kept)]]);
}

if (have('pieces-planted-bugs-step1c.jsonl')) {
  const lines = fs.readFileSync(path.join(here, 'pieces-planted-bugs-step1c.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l));
  const none = lines.find(l => l.bug === 'none');
  out.push('Planted bugs (`bench/magpie/pieces-planted1c.sh`, on `dev` with its segments in time order and commits inside traces; `results/pieces-planted-bugs-step1c.jsonl`). Each bug ran on two indexes: every long text as pieces, and R 0.5. The bugs of steps 1 and 1b were planted again, because the cutter was changed for R.', '');
  const wrong = w => Object.entries(w).sort().map(([c, n]) => `${c} ${n}`).join(', ') || '-';
  table(['Bug', 'Rule', 'Caught', 'By', 'All as pieces: needles with a wrong answer, by config', 'R 0.5: needles with a wrong answer, by config'],
    lines.map(l => [`\`${l.bug}\``, l.bug.startsWith('words-') ? 'W' : l.bug.startsWith('prefilter-') ? 'the first filter' : l.bug.startsWith('repeat-') ? 'R: inline or pieces' : l.bug === 'none' ? '-' : 'steps 1 and 1b',
      l.caught == null ? `no bug: exit ${l.all.exit} and ${l.repeat50.exit}` : l.caught ? 'yes' : '**NO**',
      [l.all.exit || l.repeat50.exit ? 'the run' : null, l.test.includes('failed') ? `the test \`${l.test.split(' ')[0]}\`` : null].filter(Boolean).join(', ') || '-',
      wrong(l.all.needles_with_a_wrong_answer_by_config), wrong(l.repeat50.needles_with_a_wrong_answer_by_config)]));
  if (none) {
    out.push('The kinds of needle that the new rules need, as the run with no bug made them on `dev` (the script fails under 12; "letters inside a word" has 6 or 7 needles, as in steps 1 and 1b):', '');
    table(['Kind', 'All as pieces', 'R 0.5'], Object.keys(none.all.kinds).map(k => [k.replaceAll('_', ' '), none.all.kinds[k], none.repeat50.kinds[k]]));
  }
}

console.log(out.join('\n'));
