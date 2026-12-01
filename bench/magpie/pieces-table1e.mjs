// The tables of ANU-72 step 1e: results/pieces-1e-*.json (bench/magpie/pieces1e.sh), next to step 1d
// (results/pieces-1d-*.json), and the time splits results/pieces-1e-split-*.json -> markdown on stdout.
// usage: node bench/magpie/pieces-table1e.mjs > results/pieces-1e-TABLES.md
import fs from 'node:fs'
const DATA = ['heavy', 'small', 'real-swe-smith', 'real-wildchat', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
const E = Object.fromEntries(DATA.map(d => [d, get(`pieces-1e-${d}.json`)]))
const D1 = Object.fromEntries(DATA.map(d => [d, get(`pieces-1d-${d}.json`)]))
const have = DATA.filter(d => E[d])
const n = x => x == null ? '-' : Number(x).toLocaleString('en-US')
const z9 = x => x.bytes_with_other_doc_store_settings.find(y => y.zstd_level === 9).bytes
const share = (a, b, digits = 3) => (a / b).toFixed(digits)
const pct = (a, b) => (a / b * 100).toFixed(2)
const out = [
  '# Pieces, step 1e: stitches at the seams, and the phrase search in one pass (ANU-72)',
  '',
  'Made by `node bench/magpie/pieces-table1e.mjs` from `results/pieces-1e-*.json` (runs of `bench/magpie/pieces1e.sh`), `results/pieces-1d-*.json` (step 1d, F54) and `results/pieces-1e-split-*.json`.',
  'Throw-away indexes built by `magpie-bench pieces ... stay stitch=8`, not a store. Bytes, counts and checked answers. The only times here are in section 5, and they are NOT timed results (a busy machine, clocks inside the search): the timed run is `bench/magpie/pieces1e-time.sh`.',
  '',
  'The index of step 1e is the index of step 1d with one more part: for each SEAM of a text of a span (two pieces that follow each other in the recipe and are not next to each other in the own text of one span), a STITCH: the words of the 8 positions before the seam and of the 8 after it, with positions, in the fields `x_in` / `x_out`, not stored.',
  '',
  '## 1. Bytes: store bytes / raw bytes, zstd 9 and 1 MB blocks',
  '',
  '`today`, `step 1d` and `step 1e` are from the control index and the pieces index of each run (the stored documents written again with zstd 9, as in F54). The control of the two runs is the same index. The stitches do not depend on the doc store settings.',
  '',
  '| Data set | Today | Step 1d (F54) | Step 1e | 1e minus today, points | Stitches, % of raw | of which span lists / positions / word lists, % of raw | Seams | Stitches | Bytes of index for one stitch |',
  '|---|---|---|---|---|---|---|---|---|---|',
]
for (const d of have) {
  const r = E[d], raw = r.raw_bytes, p = r.index.parts.stitches
  const part = k => p.x_in[k] + p.x_out[k]
  const d1 = D1[d] ? share(z9(D1[d].index), D1[d].raw_bytes) : '-'
  out.push(`| ${d} | ${share(z9(r.today_index), raw)} | ${d1} | **${share(z9(r.index), raw)}** | ${((z9(r.index) - z9(r.today_index)) / raw * 100).toFixed(1)} | ${pct(p.sum, raw)} | ${pct(part('span_lists'), raw)} / ${pct(part('positions'), raw)} / ${pct(part('word_lists'), raw)} | ${n(r.counts.seams)} | ${n(r.counts.stitches)} | ${(p.sum / Math.max(1, r.counts.stitches)).toFixed(1)} |`)
}
out.push('',
  '## 2. Checks', '',
  '| Data set | Spans | Texts read back that differ | Stitches whose words alone are not the words of the text | Needles | Wrong answers: today | step 1d search | step 1e search | Segments | STOP |',
  '|---|---|---|---|---|---|---|---|---|---|')
for (const d of have) {
  const r = E[d], a = r.queries.answers
  out.push(`| ${d} | ${n(r.counts.spans)} | ${r.index_check.texts_read_back.texts_that_differ} | ${r.counts.stitches_whose_words_alone_are_not_the_words_of_the_text} | ${a.needles} | ${a.needles_with_a_wrong_answer_today} | ${a.needles_with_a_wrong_answer_1d} | ${a.needles_with_a_wrong_answer_1e} | ${r.queries.segments['1d']} | ${r.stop.length ? r.stop.join('; ') : 'none'} |`)
}
out.push('', 'Every answer is compared with a scan of the raw texts (the set of spans). Both searches run on the index with stitches; the search of step 1d does not read the stitches.', '')

// 3. Counted work.
const kinds = [...new Set(have.flatMap(d => Object.keys(E[d].queries.work_by_kind)))].sort()
const phrase = k => k.startsWith('phrase:') || k.startsWith('1d:') || k.startsWith('1e:')
out.push('## 3. Counted work of a phrase: steps / steps of today, `step 1d search` / `step 1e search`', '',
  'Steps = list entries + positions + column values + recipe values + piece list entries, as F54 counted them. A look-up of a word in a word list is not a step (next table). Step 1e counts every step inside its query; for step 1d the plain query was counted by a second walk of its lists with the rule of join.rs. So the two are not counted in the same way to the last step: read the size of the difference, not the last digit. A count is not a time.',
  '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds.filter(phrase)) out.push(`| ${k} | ${have.map(d => { const v = E[d].queries.work_by_kind[k]; return v ? `${v['1d'].steps_ratio} / **${v['1e'].steps_ratio}**` : '-' }).join(' | ')} |`)
out.push('', '### Look-ups of a word in a word list: today / step 1d search / step 1e search (sum over the needles of a kind)', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds.filter(phrase)) out.push(`| ${k} | ${have.map(d => { const v = E[d].queries.work_by_kind[k]; return v ? `${n(v.today.word_list_lookups)} / ${n(v['1d'].word_list_lookups)} / **${n(v['1e'].word_list_lookups)}**` : '-' }).join(' | ')} |`)
out.push('', '### Step 1e: where the phrases went', '',
  'A cell: needles of the kind / of them by `Short` (9 positions or fewer) / by `Phrase` (more positions) / needles for which nothing but the plain matches was read (no piece list, no candidate) / candidates of `Phrase` tested / piece lists read.',
  '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds.filter(phrase)) out.push(`| ${k} | ${have.map(d => { const v = E[d].queries.work_by_kind[k]; if (!v) return '-'; const e = v['1e']; return `${v.needles} / ${e.phrases_of_9_positions_or_fewer} / ${e.phrases_of_more_positions} / ${e.phrases_for_which_only_the_plain_matches_were_read} / ${n(e.candidates_tested)} / ${n(e.work.piece_terms_asked)}` }).join(' | ')} |`)
out.push('', '### Words: steps / steps of today with the step 1e index (a word search is the search of step 1d)', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds.filter(k => !phrase(k))) out.push(`| ${k} | ${have.map(d => { const v = E[d].queries.work_by_kind[k]; return v ? `${v['1e'].steps_ratio ?? '-'}` : '-' }).join(' | ')} |`)

// 4. Reader state.
out.push('', '## 4. What a reader keeps in memory for the phrase search (bytes)', '',
  'Made once when the reader opens; not counted in the work of a query. `results/pieces-1e-*.json`, `queries.reader_state` says what each is and what a commit must do to keep it right.',
  '', '| Data set | Step 1d: pieces that a span points to | Step 1d: spans that step 1 reads | Step 1e: pieces that the spans of a segment point to | Step 1e: spans that bring a pointed piece | Step 1e: numbers for each segment | Segments | of them with piece numbers in the order of the documents | Step 1e: sorted owner lists |',
  '|---|---|---|---|---|---|---|---|---|')
for (const d of have) {
  const s = E[d].queries.reader_state
  out.push(`| ${d} | ${n(s['1d_pieces_that_a_span_points_to_bytes'])} | ${n(s['1d_spans_that_step_1_reads_bytes'])} | ${n(s['1e_pieces_that_its_spans_point_to_bytes'])} | ${n(s['1e_spans_that_bring_a_pointed_piece_bytes'])} | ${n(s['1e_numbers_for_each_segment_bytes'])} | ${s.segments} | ${s.segments_whose_piece_numbers_grow_with_the_document_number} | ${n(s['1e_sorted_owner_lists_bytes'])} |`)
}

// 5. The time splits.
const S = Object.fromEntries(DATA.map(d => [d, { before: get(`pieces-1e-split-${d}-1d.json`), only: get(`pieces-1e-split-${d}-search-only.json`), e: get(`pieces-1e-split-${d}-1e.json`) }]))
const sd = DATA.filter(d => S[d].before)
if (sd.length) {
  const sum = (r, key) => Object.values(r.by_group).reduce((a, g) => a + (typeof key === 'function' ? key(g) : g[key]), 0)
  const f1 = x => x.toFixed(1)
  out.push('', '## 5. Where the time of a phrase goes (NOT timed results)', '',
    'From `magpie-bench pieces-time <work dir> <out> split search=1d|1e`: the COUNT of the spans of each phrase needle, median of 5 warm runs, ms summed over all phrase needles of the data set. **The machine was not quiet (other programs were building) and the clocks are inside the search.** Use these for the split and the direction, not as times: the ratios move by tens of percent from run to run.',
    '', '### Before the change: the search of step 1d on the index of step 1d', '',
    '`plain`: Tantivy\'s plain phrase query on the index of step 1d alone. `pointer search`: `PieceJoin` alone, and its parts by its own clocks: `step 1` (the list of the rarest word with positions, in every span that has a pointer or is pointed to), `borders` (the pieces before and after a piece at a border, in the spans of its trace), `step 2` (the lists "piece -> spans" and the recipe tests), `rest` (the order of the words, the sets).',
    '', '| Data set | Phrase needles | Today, ms | Plain on the 1d index, ms | Plain / today | Pointer search, ms | of it: step 1 / borders / step 2 / rest, % | Whole query / today |',
    '|---|---|---|---|---|---|---|---|')
  for (const d of sd) {
    const r = S[d].before, T = sum(r, 'today_ms'), P = sum(r, 'plain_ms'), J = sum(r, 'pointers_ms'), F = sum(r, 'full_ms')
    const c = k => sum(r, g => g.clocks_ms[k]), all = ['order', 'step1_one', 'step1_borders', 'found_sets', 'step2'].reduce((a, k) => a + c(k), 0)
    out.push(`| ${d} | ${r.needles} | ${f1(T)} | ${f1(P)} | ${(P / T).toFixed(2)} | ${f1(J)} | ${(c('step1_one') / all * 100).toFixed(0)} / ${(c('step1_borders') / all * 100).toFixed(0)} / ${(c('step2') / all * 100).toFixed(0)} / ${((c('order') + c('found_sets')) / all * 100).toFixed(0)} | ${(F / T).toFixed(2)} |`)
  }
  out.push('', '### The two outliers of F54, before the change (the kind "the end of one own run and the start of the next")', '',
    '| Data set | Needles | Today, ms | Pointer search, ms | step 1 / borders / step 2, ms | Pieces found | Trace list entries | Word list look-ups |', '|---|---|---|---|---|---|---|---|')
  for (const d of ['heavy', 'real-lmcache-new'].filter(d => S[d].before)) {
    const g = Object.entries(S[d].before.by_group).find(x => x[0].startsWith('1d: the end of one own run'))?.[1]
    if (g) out.push(`| ${d} | ${g.needles} | ${g.today_ms.toFixed(2)} | ${g.pointers_ms.toFixed(1)} | ${f1(g.clocks_ms.step1_one)} / ${f1(g.clocks_ms.step1_borders)} / ${f1(g.clocks_ms.step2)} | ${n(g.work.pieces_found)} | ${n(g.work.trace_list_entries)} | ${n(g.work.word_list_lookups)} |`)
  }
  out.push('', '### Tried and dropped: step 1e with no stitches (every phrase by `Phrase`, the candidates), on the index of step 1d', '',
    'A candidate is a span with a pointer that has every word of the phrase (in its own text or in the words of its pointer pieces). Each candidate is tested against the pieces of its recipe.',
    '', '| Data set | Today, ms | The pass alone, ms | Whole query, ms | Whole query / today | of it the tests of the candidates, ms | Candidates tested (one run of each needle) | Spans in all answers |',
    '|---|---|---|---|---|---|---|---|')
  for (const d of sd.filter(d => S[d].only)) {
    const r = S[d].only, T = sum(r, 'today_ms')
    out.push(`| ${d} | ${f1(T)} | ${f1(sum(r, 'pointers_ms'))} | ${f1(sum(r, 'full_ms'))} | ${(sum(r, 'full_ms') / T).toFixed(2)} | ${f1(sum(r, g => g.clocks_ms.long_candidate_tests))} | ${n(sum(r, g => g.work.spans_tested))} | ${n(r.spans_in_all_answers)} |`)
  }
  out.push('', '### After the change: the search of step 1e on the index with stitches', '',
    '`own text`, `stitches`, `piece lists`: the clocks of `Short` (the plain match on `input` / `output` with the pieces of each match; the plain match on `x_in` / `x_out`; the lists "piece -> spans"). `long`: the clocks of `Phrase`, for the phrases of 10 positions or more (its pass, and the tests of its candidates).',
    '', '| Data set | Phrase needles | Today, ms | Plain on the index, ms | Whole query, ms | Whole query / today | own text / stitches / piece lists, ms | long: pass / tests of candidates, ms | Piece lists read | Candidates tested |',
    '|---|---|---|---|---|---|---|---|---|---|')
  for (const d of sd.filter(d => S[d].e)) {
    const r = S[d].e, T = sum(r, 'today_ms'), c = k => sum(r, g => g.clocks_ms[k])
    out.push(`| ${d} | ${r.needles} | ${f1(T)} | ${f1(sum(r, 'plain_ms'))} | ${f1(sum(r, 'full_ms'))} | ${(sum(r, 'full_ms') / T).toFixed(2)} | ${f1(c('own_text'))} / ${f1(c('stitches'))} / ${f1(c('piece_lists'))} | ${f1(c('long_pass'))} / ${f1(c('long_candidate_tests'))} | ${n(sum(r, g => g.work.piece_terms_asked))} | ${n(sum(r, g => g.work.spans_tested))} |`)
  }
  const ek = [...new Set(sd.filter(d => S[d].e).flatMap(d => Object.keys(S[d].e.by_group)))].sort()
  const cols = sd.filter(d => S[d].e)
  out.push('', '### By kind: whole query / today, `step 1d search before` / `step 1e`', '',
    'The first number is from the index of step 1d, the second from the index with stitches: two runs, each with its own "today", on a busy machine. The kinds `1e:` are only in the second.',
    '', `| Kind of search | ${cols.join(' | ')} |`, `|---|${cols.map(() => '---').join('|')}|`)
  for (const k of ek) out.push(`| ${k} | ${cols.map(d => { const b = S[d].before.by_group[k], e = S[d].e.by_group[k]; const x = g => g && g.today_ms > 0 ? (g.full_ms / g.today_ms).toFixed(2) : '-'; return `${x(b)} / **${x(e)}**` }).join(' | ')} |`)
}
out.push('')
console.log(out.join('\n'))
