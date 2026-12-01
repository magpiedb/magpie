// Tables of ANU-72 step 1d: a new piece stays in the span that brings it; only a piece that an earlier span of the
// trace holds is a pointer. Next to today, step 1b and W of step 1c. Reads result files only. Bytes and counts.
// No times.
//   node bench/magpie/pieces-table1d.mjs > results/pieces-1d-TABLES.md
// Reads results/pieces-1d-*.json (bench/magpie/pieces1d.sh), results/pieces-1c-*-all.json (step 1b and W),
// results/disk-parts-*.json (the traces index of today's store) and results/pieces-planted-bugs-step1d.jsonl.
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
const points = x => `${x >= 0 ? '+' : ''}${(100 * x).toFixed(1)}`;

const DATA = [
  ['heavy', 'heavy'], ['small', 'small'], ['real-swe-smith', 'real-swe-smith'], ['real-wildchat', 'real-wildchat'],
  ['real-lmcache-new', 'real-lmcache-new'], ['real-lmcache', 'real-lmcache'], ['real-swe-smith-full-history', 'real-swe-smith'],
];
const FEW = ['small', 'real-swe-smith', 'real-wildchat', 'real-lmcache-new'];
const SETTINGS = [[3, 16384, '', 'zstd 3, 16 KB blocks'], [9, 1048576, '-zstd9-b1048576', 'zstd 9, 1 MB blocks']];
const out = [];
const table = (head, lines) => out.push(`| ${head.join(' | ')} |`, `|${head.map(() => '---').join('|')}|`, ...lines.map(l => `| ${l.join(' | ')} |`), '');

const d1 = {}, c1 = {};
for (const [data] of DATA) {
  if (have(`pieces-1d-${data}.json`)) d1[data] = read(`pieces-1d-${data}.json`);
  if (have(`pieces-1c-${data}-all.json`)) c1[data] = read(`pieces-1c-${data}-all.json`);
}
const sets = DATA.filter(d => d1[d[0]]);
const other = (v, level) => v.bytes_with_other_doc_store_settings.find(x => x.zstd_level === level).bytes;

out.push('# A new piece stays in the span that brings it (ANU-72, step 1d)', '',
  'Made by `node bench/magpie/pieces-table1d.mjs` from `results/pieces-1d-*.json` (runs of `bench/magpie/pieces1d.sh`) and, for step 1b and W, from `results/pieces-1c-*-all.json`. One machine. Bytes and counts; **no time was measured**.',
  'The index of step 1d is a throw-away Tantivy index (the store was not changed). "Today" is the control: the same program with every text on its span.', '',
  '- **Step 1b**: every text of 256 bytes or more is kept as pieces, and a piece is a document of its own; every search goes from pieces to spans.',
  '- **W** (step 1c): step 1b, and a span also has the words of its pieced texts in a list with span ids only; a word search reads span lists only.',
  '- **Step 1d**: the cut is the same. A piece that is new in its trace and hour stays in the span that brings it: it is one value of `input` / `output`, stored and indexed with positions as today. A piece that an earlier span of the trace and hour holds is a pointer: the span has its number as a term (`r_piece`), and its words that are not in the span\'s own text of that field in the words list (`w_in`, `w_out`). There are no piece documents. A word search is `input:w OR output:w OR w_in:w OR w_out:w`. A phrase is the plain phrase query on the span\'s own text and, next to it, the search of the pointers (`bench/magpie/src/pieces/stay.rs`): it runs only in a segment where a span has a pointer.', '');

// ---------- 1. bytes ----------
out.push('## 1. Store bytes / raw bytes', '',
  'A total is the span index plus the traces index of today\'s store of the same data (`disk-parts-*.json`, as the tables of steps 1 to 1c). The zstd 9 rows are not a second index: the stored documents of the index were written again with zstd 9 and 1 MB blocks through Tantivy\'s `StoreWriter`, and replace its `.store` files (checked against built indexes in `results/pieces-1c-TABLES.md`, section 7). "Today" is the control of the run of step 1d; step 1b and W are from the files of step 1c (their control has the same bytes or the cell says so). The last two columns are in points of raw (1 point = 0.01).', '');
const rows1 = [];
for (const [data, store] of sets) {
  for (const [level, , suffix, label] of SETTINGS) {
    const r = d1[data], raw = r.raw_bytes, c = c1[data];
    const parts = have(`disk-parts-${store}${suffix}.json`) ? read(`disk-parts-${store}${suffix}.json`) : null;
    const traces = parts ? sum(parts.files.traces) : 0;
    const of = x => (x + traces) / raw;
    const today = of(other(r.today_index, level)), stay = of(other(r.index, level));
    let b = null, w = null, same = '';
    if (c) {
      const p = c.pieces_index, all = other(p, level) - p.parts.join_fields.not_kept;
      [b, w] = [of(all - p.parts.words_fields.sum), of(all)];
      if (r3(of(other(c.today_index, level))) !== r3(today)) same = ` (today of step 1c: ${r3(of(other(c.today_index, level)))})`;
    }
    rows1.push([data, label, r3(today), r3(b) + same, r3(w), `**${r3(stay)}**`, points(stay - today), w == null ? 'n/a' : points(stay - w)]);
  }
}
table(['Data set', 'Settings', 'Today', 'Step 1b', 'W', 'Step 1d', '1d - today, points', '1d - W, points'], rows1);
out.push(`The aim of step 1d: within 1 point of today on the four data sets with few repeats (${FEW.map(x => `\`${x}\``).join(', ')}), and close to W on the three others.`, '');

// ---------- 2. by part ----------
out.push('## 2. The span index by part, % of the raw bytes', '',
  'Zstd 3 and 16 KB blocks, as built; "stored, zstd 9" is the stored documents written again with zstd 9 and 1 MB blocks. "Text index": the lists, positions and word lists of `input` and `output` (today: all text; W: only the texts that are not cut; step 1d: the new pieces and the texts that are not cut). "Pieces" (W only): the index of the piece documents (`p_text`). "Words fields": `w_in`, `w_out`. "Recipes": `r_in`, `r_out`. "Search fields": W: `p_num`, `p_len`, `p_trace`, `r_piece`; step 1d: the piece tables (`o_in`, `o_out`, `p_first`) and `r_piece`. "Rest": the other fields of a span, file ends.', '');
for (const [data] of sets) {
  const r = d1[data], raw = r.raw_bytes, t = r.today_index, p = r.index.parts;
  const three = (u, f) => ['span_lists', 'positions', 'word_lists'].map(k => u[k][f] || 0);
  const add = (a, b) => a.map((x, i) => x + b[i]);
  const z9 = v => other(v, 9) - (v.bytes - (v.files.store || 0));
  const tt = add(three(t.tantivy, 'input'), three(t.tantivy, 'output'));
  const lines = [['today', pct(t.files.store, raw), pct(z9(t), raw), ...tt.map(x => pct(x, raw)), '-', '-', '-', '-', pct(t.bytes - t.files.store - sum(tt), raw), pct(t.bytes, raw)]];
  if (c1[data]) {
    const cp = c1[data].pieces_index, q = cp.parts, ii = q.inline_text_index, pi = q.pieces_index, j = q.join_fields;
    const z9c = cp.stored.written_again.find(x => x.zstd_level === 9).all_in_the_order_of_the_index;
    const inl = ['span_lists', 'positions', 'word_lists'].map(k => ii.input[k] + ii.output[k]);
    lines.push(['W (step 1c)', pct(q.stored_documents, raw), pct(z9c, raw), ...inl.map(x => pct(x, raw)), pct(pi.span_lists + pi.positions + pi.word_lists, raw), pct(q.words_fields.sum, raw),
      pct(q.recipe_columns.r_in + q.recipe_columns.r_out, raw), pct(j.sum - j.not_kept, raw), pct(q.rest, raw), pct(q.total - j.not_kept, raw)]);
  }
  const own = add(three(r.index.tantivy, 'input'), three(r.index.tantivy, 'output'));
  lines.push(['**step 1d**', pct(p.stored_documents, raw), pct(z9(r.index), raw), ...own.map(x => pct(x, raw)), '-', pct(p.words_fields.sum, raw), pct(p.recipe_columns.sum, raw), pct(p.piece_tables.sum + p.pointer_terms.sum, raw), pct(p.rest, raw), pct(p.total, raw)]);
  out.push(`### ${data}`, '');
  table(['Index', 'Stored', 'Stored, zstd 9', 'Text index: lists', 'Text index: positions', 'Text index: word lists', 'Pieces', 'Words fields', 'Recipes', 'Search fields', 'Rest', 'Sum'], lines);
}
out.push('The new fields of step 1d alone, in bytes and in % of raw:', '');
table(['Data set', 'Piece tables (`o_in`, `o_out`, `p_first`)', 'Pointer terms (`r_piece`)', 'Recipes', 'Words fields', 'End marks and gap marks (inside the text index)', 'All, % of raw'],
  sets.map(([data]) => {
    const r = d1[data], p = r.index.parts, raw = r.raw_bytes, m = p.marks;
    const marks = m.end_mark.list_bytes + m.end_mark.position_bytes + m.gap_mark.list_bytes + m.gap_mark.position_bytes;
    return [data, `${num(p.piece_tables.sum)} (${pct(p.piece_tables.sum, raw)})`, `${num(p.pointer_terms.sum)} (${pct(p.pointer_terms.sum, raw)})`, `${num(p.recipe_columns.sum)} (${pct(p.recipe_columns.sum, raw)})`,
      `${num(p.words_fields.sum)} (${pct(p.words_fields.sum, raw)})`, `${num(marks)} (${pct(marks, raw)})`, pct(p.piece_tables.sum + p.pointer_terms.sum + p.recipe_columns.sum + p.words_fields.sum + marks, raw)];
  }));

// ---------- 3. what is where ----------
out.push('## 3. New pieces and pointers', '',
  '"Pointer share": the share of the bytes of the texts that are cut that a pointer stands for (the repeat share of steps 1 to 1c). "Pieces pointed to": the new pieces that some span names as a pointer. "Spans that step 1 reads": the spans with a pointer or with a piece that is pointed to; the search of the pointers reads the rarest word of a phrase only in these. "Gaps": places where pointer pieces are between two runs of new pieces of one text.', '');
table(['Data set', 'Spans', 'Texts cut', 'New pieces', 'Pointers named', 'Pointer share', 'Pieces pointed to', 'Texts with a pointer', 'Spans that step 1 reads', 'Gaps', 'Words in the words fields', 'Segments / with a pointer'],
  sets.map(([data]) => {
    const r = d1[data], c = r.counts, q = r.queries;
    return [data, num(c.spans), num(c.texts_cut), num(c.new_pieces), num(c.pointers_named_by_recipes), `${(100 * c.share_of_cut_text_that_is_a_pointer).toFixed(1)}%`, `${num(c.pieces_that_a_span_points_to)} (${pct(c.pieces_that_a_span_points_to, c.new_pieces)}%)`,
      num(c.texts_with_a_pointer), `${num(c.spans_that_step_1_of_a_phrase_reads)} (${pct(c.spans_that_step_1_of_a_phrase_reads, c.spans)}%)`, num(c.gaps_between_two_runs_of_new_pieces), num(c.words_in_the_words_fields), q ? `${q.segments['1d']} / ${q.segments['1d_with_a_pointer']}` : 'n/a'];
  }));

// ---------- 4. reading a text back ----------
out.push('## 4. Reading one span\'s text back', '',
  'Every text of every span was built again from the index and compared with the file. "Other span documents": the documents of other spans that hold a piece of the span (its own document is not counted). No times. With step 1b a span reads one document for each piece it names; here a span reads one document for each OWNER.', '');
table(['Data set', 'Spans read', 'Texts that differ', 'Pieces not found', 'Owner not of the same trace and hour', 'Pieces named', 'Pointer pieces read', 'Other span documents: median', 'p90', 'p99', 'max', 'mean', 'Spans that need none'],
  sets.map(([data]) => {
    const b = d1[data].index_check.texts_read_back, o = b.other_span_documents_a_span_needs;
    return [data, num(b.spans_read), b.texts_that_differ, b.pieces_not_found, b.pointer_pieces_whose_owner_is_not_of_the_same_trace_and_hour, num(b.pieces_named), num(b.pointer_pieces_read), o.median, o.p90, o.p99, o.max, o.mean, `${num(o.spans_that_need_none)} (${pct(o.spans_that_need_none, b.spans_read)}%)`];
  }));

// ---------- 5. counted steps ----------
out.push('## 5. Counted steps of a search, and look-ups of a word in a word list', '',
  'Steps = list entries + positions + words of word lists walked + column values of pieces + trace list entries + piece list entries + scan list entries + recipe values, summed over the needles of a kind (the rule is at the top of `bench/magpie/src/pieces/join.rs`). A look-up of a word in a word list is not a step: it is a column of its own (F51: a count without it misled us). "1b" and "W": the configs `new` and `w` of `results/pieces-1c-*-all.json`, on the same needles (the cell says when the kind has another number of needles there). The kinds that start with `1d:` are new. Two bit sets that a reader of step 1d makes once (the pieces pointed to, the spans that step 1 reads) are not counted. **A step is not a time.**', '');
const KINDS = [
  'word: rare (under 0.1% of spans)', 'word: common (0.1% to 50%)', 'word: in most spans (50% or more)', 'two words', 'letters inside a word',
  'phrase: every match inside a piece or inline', 'phrase: some matches over a border', 'phrase: found only over a border in some span', 'phrase: not in the data',
  'phrase: over a cut, one word changed (new in step 1b)', 'phrase: three words from three texts (new in step 1c)',
];
for (const [data] of sets) {
  const q = d1[data].queries;
  if (!q) continue;
  const k = q.work_by_kind, old = c1[data]?.queries.work_by_kind ?? {};
  const kinds = [...KINDS.filter(x => k[x]), ...Object.keys(k).filter(x => x.startsWith('1d:')).sort()];
  out.push(`### ${data}`, '', `${q.answers.needles} needles. Segments: ${q.segments['1d']}, with a pointer: ${q.segments['1d_with_a_pointer']}.`, '');
  table(['Kind of needle', 'Needles', 'Steps today', 'Steps: 1b', 'Steps: W', 'Steps: 1d', '1d: needles where the pointer search ran no step', 'Look-ups today', 'Look-ups: 1b', 'Look-ups: W', 'Look-ups: 1d'],
    kinds.map(kind => {
      const v = k[kind], o = old[kind], t = v.today.steps;
      const same = o && o.needles === v.needles && o.today.steps === t;
      const cell = (c, f) => !o ? '-' : f(o.configs[c]) + (same ? '' : ` (${o.needles} needles)`);
      return [kind, v.needles, num(t), cell('new', x => times(ratio(x.steps, o.today.steps))), cell('w', x => times(ratio(x.steps, o.today.steps))), `**${times(ratio(v['1d'].steps, t))}**`, v.needles_for_which_no_step_of_part_2_ran,
        num(v.today.word_list_lookups), cell('new', x => num(x.word_list_lookups)), cell('w', x => num(x.word_list_lookups)), `**${num(v['1d'].word_list_lookups)}**`];
    }));
}

// ---------- 6. the new needle kinds ----------
out.push('## 6. The needles of the new search rules', '',
  'New needles, taken from the real cut of a share of the traces of each file (`stay_needles` in `bench/magpie/src/pieces.rs`), after all the needles of steps 1 to 1c. "Matches by where they are": every match of every phrase needle of the run, from the scan of the raw texts: in the span\'s own text (the plain query finds it) / inside one pointer piece / across two pointer pieces / from an own piece into a pointer piece / from a pointer piece into an own piece / across three pieces or more with a pointer. "Spans found only through pointers": the spans in the answers of the phrase needles that have no match in their own text.', '');
const NEW = ['1d: three words from inside a pointer piece', '1d: over the border of two pointer pieces', '1d: from an own piece into a pointer piece', '1d: from a pointer piece into an own piece',
  '1d: the end of one own run and the start of the next (pointer pieces are between them)', '1d: over a whole own piece, with an own piece on one side and a pointer piece on the other'];
const CASES = ['in the span\'s own text (inline, or own pieces only)', 'inside one pointer piece', 'across two pointer pieces', 'from an own piece into a pointer piece', 'from a pointer piece into an own piece', 'across three pieces or more, with a pointer piece'];
table(['Data set', ...NEW.map(n => `Needles: ${n.slice(4)}`), 'Matches by where they are', 'Spans found only through pointers', 'Spans in the answers of the needles "the end of one own run and the start of the next" (the phrase is not in the text it was taken from; other texts can have it)'],
  sets.filter(([data]) => d1[data].queries).map(([data]) => {
    const q = d1[data].queries, k = Object.values(q.work_by_kind), phrases = Object.entries(q.work_by_kind).filter(([name]) => name.startsWith('phrase') || name.startsWith('1d:')).map(x => x[1]);
    return [data, ...NEW.map(n => q.answers.needles_of_the_new_kinds[n] ?? 0), CASES.map(c => num(phrases.reduce((a, v) => a + v.matches_by_where_they_are[c], 0))).join(' / '),
      num(k.reduce((a, v) => a + v.spans_with_no_match_in_their_own_text, 0)), num(q.work_by_kind[NEW[4]]?.spans_in_the_answers ?? 0)];
  }));

// ---------- 7. checks ----------
out.push('## 7. The checks', '',
  'Every answer was compared with a scan of the raw texts. "One word: list entries": the needles of one plain word, and how many of them read another number of list entries than today (each span of today\'s list must be once in the list of the span\'s own text or once in the list of the words field: then a count with no deletes is a sum of list lengths). "Gaps": the positions of the gap marks in the index against the piece tables.', '');
table(['Data set', 'Texts cut', 'Words or positions differ (C1)', 'Middle pieces under 8 positions (C2)', 'Recipes that differ after the merges', 'Texts with a gap / gap places that differ', 'Spans read back / texts that differ', 'Needles', 'Wrong answers, 1d', 'Wrong answers, today', 'One word: needles / list entries not today\'s', 'Benchmark checks', 'Stop'],
  sets.map(([data]) => {
    const r = d1[data], q = r.queries, c = r.index_check;
    return [data, num(r.cut_check.texts_checked), r.cut_check.texts_whose_words_or_positions_differ, r.cut_check.middle_pieces_under_8_positions, c.recipes_after.spans_whose_recipe_differs,
      `${num(c.gaps.texts_with_a_gap)} / ${c.gaps.texts_whose_gap_places_differ}`, `${num(c.texts_read_back.spans_read)} / ${c.texts_read_back.texts_that_differ}`,
      q ? q.answers.needles : 'n/a', q ? q.answers.needles_with_a_wrong_answer_1d : 'n/a', q ? q.answers.needles_with_a_wrong_answer_today : 'n/a',
      q ? `${q.answers.needles_of_one_word} / ${q.answers.needles_of_one_word_whose_list_entries_are_not_those_of_today}` : 'n/a',
      q ? Object.entries(q.benchmark).map(([k, v]) => `${k} ${v.ok ? 'ok' : 'FAIL'}`).join(', ') || 'none' : 'n/a', r.stop.length ? r.stop.join('; ') : 'none'];
  }));

if (have('pieces-planted-bugs-step1d.jsonl')) {
  const lines = fs.readFileSync(path.join(here, 'pieces-planted-bugs-step1d.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l));
  const none = lines.find(l => l.bug === 'none');
  out.push('Planted bugs (`bench/magpie/pieces-planted1d.sh`; `results/pieces-planted-bugs-step1d.jsonl`). Each bug ran on two indexes: **a**: `dev` with its segments in time order and commits inside traces; **b**: the first 120 spans of `dev` with one segment for each span (the owner of a piece is in another segment than the spans that point to it). The bugs of steps 1 to 1c whose rule is still in the path of step 1d were planted again.', '');
  table(['Bug', 'Rule', 'Caught', 'By', 'a: needles with a wrong answer', 'b: needles with a wrong answer', 'Other checks that failed'],
    lines.map(l => [`\`${l.bug}\``, l.bug.startsWith('stay-') ? 'step 1d' : l.bug === 'none' ? '-' : 'steps 1 to 1c',
      l.caught == null ? `no bug: exit ${l.a.exit} and ${l.b.exit}` : l.caught ? 'yes' : '**NO**',
      [l.a.exit ? 'run a' : null, l.b.exit ? 'run b' : null, l.test.includes('failed') ? `the test \`${l.test.split(' ')[0]}\`` : null].filter(Boolean).join(', ') || '-',
      l.a.needles_with_a_wrong_answer, l.b.needles_with_a_wrong_answer,
      [...new Set(l.a.stop.concat(l.b.stop).filter(s => !s.includes('needle runs') && !s.includes('benchmark')).map(s => s.replace(/: \d+$/, '').replace(/^\d+ /, '')))].join('; ').slice(0, 160) || '-']));
  if (none) {
    out.push(`The run with no bug on \`dev\` (a): ${none.a.needles} needles, ${none.a.segments} segments; (b): ${none.b.needles} needles, ${none.b.segments} segments, ${none.b.segments_with_a_pointer} of them with a pointer. Needles of the new kinds in (a): ${Object.values(none.a.needles_of_the_new_kinds).join(', ')}. Matches of all phrases in (a) by where they are (${CASES.map(c => c.split(' (')[0]).join(' / ')}): ${CASES.map(c => none.a.matches_of_all_phrases_by_where_they_are[c]).join(' / ')}. The script fails when one of these is under 12.`, '');
  }
}

console.log(out.join('\n'));
