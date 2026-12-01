// The tables of ANU-72 step 1f: results/pieces-1f-*.json -> markdown on stdout.
// usage: node bench/magpie/pieces-table1f.mjs > results/pieces-1f-TABLES.md
// Reads: pieces-1f-<data set>.json (bench/magpie/pieces1f.sh), pieces-1e-<data set>.json (step 1e and step 1d, F57),
// pieces-1f-sweep-<data set>-<rule>.json (bytes of other rules: bench/magpie/pieces1f-sweep.sh),
// pieces-1f-stitch-<K>-<data set>*.json (bench/magpie/pieces1f-stitch.sh), pieces-1f-planted-bugs.jsonl.
import fs from 'node:fs'
const DATA = ['heavy', 'small', 'real-swe-smith', 'real-wildchat', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
const F = Object.fromEntries(DATA.map(d => [d, get(`pieces-1f-${d}.json`)]))
const E = Object.fromEntries(DATA.map(d => [d, get(`pieces-1e-${d}.json`)]))
const have = DATA.filter(d => F[d] && E[d])
const n = x => x == null ? '-' : Number(x).toLocaleString('en-US')
const z9 = x => x.bytes_with_other_doc_store_settings.find(y => y.zstd_level === 9).bytes
const pct = (a, b, digits = 2) => (a / b * 100).toFixed(digits)
const rule = r => { const s = r.settings; return `a stitch of ${s.stitch_positions_on_each_side_of_a_seam} positions${s.a_stitch_only_for_the_first_seam_of_two_pieces_in_a_trace_and_hour ? ' for the first seam only' : ' for every seam'}${s.a_run_of_pointer_pieces_under_these_bytes_stays_own_text ? `, a run of pointer pieces under ${n(s.a_run_of_pointer_pieces_under_these_bytes_stays_own_text)} bytes stays own text` : ''}` }
const out = [
  '# Pieces, step 1f: one stitch for a seam of a trace, small repeats stay own text (ANU-72)',
  '',
  'Made by `node bench/magpie/pieces-table1f.mjs` from `results/pieces-1f-*.json` and `results/pieces-1e-*.json` (step 1e, F57).',
  'Throw-away indexes built by `magpie-bench pieces ... stay`, not a store. Bytes, counts and checked answers. **No timed results here**: the timed run is `results/pieces-1f-time-run.sh`.',
  '',
  have.length ? `The rule of the files \`results/pieces-1f-<data set>.json\`: ${rule(F[have[0]])}.` : '',
  '',
  '## 1. Bytes: store bytes / raw bytes, zstd 9 and 1 MB blocks',
  '',
  '`today`: the control index of the run of step 1f (the same spans with their whole texts). `step 1d` and `step 1e`: from the run of step 1e (F57): the index with a stitch of 8 positions for every seam, and that index minus its stitches. `kept`: the share of the gain of step 1d (today minus step 1d) that step 1f has.',
  '',
  '| Data set | Today | Step 1d | Step 1e | **Step 1f** | 1f minus today, points | 1e minus today, points | Kept of the gain of step 1d | The same rule with a stitch of 4 positions | minus today, points | kept | Stitches, % of raw: 1e | 1f | Seams of 1f | Stitches of 1f | Repeated pieces that stay own text | Gaps: 1e | 1f |',
  '|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|',
]
for (const d of have) {
  const r = F[d], e = E[d], raw = r.raw_bytes
  const today = z9(r.today_index) / raw, e1 = z9(e.index) / e.raw_bytes, d1 = e1 - e.index.parts.stitches.sum / e.raw_bytes, f1 = z9(r.index) / raw
  // The second option: from its run with all checks, or from the run for its bytes alone.
  const four = get(`pieces-1f-stitch-4-${d}.json`) ?? get(`pieces-1f-sweep-${d}-s4f-o512.json`)
  const f4 = four ? z9(four.index) / four.raw_bytes : null
  out.push(`| ${d} | ${today.toFixed(3)} | ${d1.toFixed(3)} | ${e1.toFixed(3)} | **${f1.toFixed(3)}** | ${((f1 - today) * 100).toFixed(1)} | ${((e1 - z9(e.today_index) / e.raw_bytes) * 100).toFixed(1)} | ${((today - f1) / (today - d1) * 100).toFixed(0)}% | ${f4 == null ? '-' : f4.toFixed(3)} | ${f4 == null ? '-' : ((f4 - today) * 100).toFixed(1)} | ${f4 == null ? '-' : ((today - f4) / (today - d1) * 100).toFixed(0) + '%'} | ${pct(e.index.parts.stitches.sum, e.raw_bytes)} | ${pct(r.index.parts.stitches.sum, raw)} | ${n(r.counts.seams)} | ${n(r.counts.stitches)} | ${n(r.counts.repeated_pieces_that_stay_own_text)} | ${n(e.counts.gaps_between_two_runs_of_new_pieces)} | ${n(r.counts.gaps_between_two_runs_of_new_pieces)} |`)
}
{
  // The control of this run against the control of the run of step 1e: the same index, but for the data sets with empty texts.
  const other = have.filter(d => F[d].today_index.bytes !== E[d].today_index.bytes).map(d => `\`${d}\`: ${n(E[d].today_index.bytes - F[d].today_index.bytes)} bytes (${((E[d].today_index.bytes - F[d].today_index.bytes) / F[d].raw_bytes * 100).toFixed(4)}% of raw)`)
  out.push('', other.length ? `The control index of this run is smaller than the control of the run of step 1e on: ${other.join(', ')}. On the other data sets the two controls have the same bytes. The cause was looked for on \`real-lmcache-new\` only: the stored documents of the control are 20,172 bytes smaller before compression and every other file of the control has the same size; the data set has spans with an empty text; the index of step 1e built again with this code has the same bytes and the same counted work in all 22 kinds of needle as its file. That an empty text no longer has a stored value in the control is a guess from these numbers, not a thing that was looked up.` : 'The control index of this run has the same bytes as the control of the run of step 1e on every data set.')
}
out.push('', 'The parts of the index of step 1f, % of raw (the store with zstd 9 and 1 MB blocks; the other parts do not depend on the doc store settings), next to step 1e in brackets:', '',
  '| Data set | Stored documents | Own text: span lists | Own text: positions | Words fields | Recipes, tables, pointer terms | Stitches | Rest |', '|---|---|---|---|---|---|---|---|')
for (const d of have) {
  const cell = x => { const p = x.index.parts, raw = x.raw_bytes, own = p.own_text_index
    const store9 = z9(x.index) - (p.total - p.stored_documents)
    return [store9, own.input.span_lists + own.output.span_lists, own.input.positions + own.output.positions, p.words_fields.sum, p.recipe_columns.sum + p.piece_tables.sum + p.pointer_terms.sum, p.stitches.sum, p.rest + own.input.word_lists + own.output.word_lists].map(v => pct(v, raw)) }
  const [a, b] = [cell(F[d]), cell(E[d])]
  out.push(`| ${d} | ${a.map((v, i) => `${v} (${b[i]})`).join(' | ')} |`)
}

// 2. Other rules.
const sweep = {}
for (const f of fs.readdirSync('results')) {
  const m = /^pieces-1f-sweep-(.+)-s(\d+)(f?)(?:-o(\d+))?\.json$/.exec(f)
  if (m && DATA.includes(m[1])) (sweep[m[1]] ??= []).push({ k: +m[2], first: m[3] === 'f', own: +(m[4] ?? 0), r: get(f) })
}
const sets = DATA.filter(d => sweep[d] && E[d])
if (sets.length) {
  const rules = [...new Set(sets.flatMap(d => sweep[d].map(x => `${x.first ? 1 : 0} ${String(x.own).padStart(5, '0')} ${x.k}`)))].sort()
  out.push('', '## 2. The bytes of other rules (runs with no control index and no queries: `bench/magpie/pieces1f-sweep.sh`)', '',
    'A cell: store bytes / raw bytes with zstd 9 and 1 MB blocks, and in brackets the points under today (today is the control of step 1e: the same index). Every text of every run was read back from the index and compared with the file.', '',
    `| Stitches for | A run under these bytes stays own text | Positions of a stitch | ${sets.join(' | ')} |`, `|---|---|---|${sets.map(() => '---').join('|')}|`)
  let differ = 0
  for (const key of rules) {
    const [first, own, k] = key.split(' ').map(Number)
    out.push(`| ${first ? 'the first seam' : 'every seam'} | ${own ? n(own) : 'none'} | ${k} | ${sets.map(d => { const x = sweep[d].find(x => x.first === !!first && x.own === own && x.k === k); if (!x) return '-'; const e = E[d]; differ += x.r.index_check.texts_read_back.texts_that_differ + x.r.stop.length
      const v = z9(x.r.index) / x.r.raw_bytes; return `${v.toFixed(4)} (${((z9(e.today_index) / e.raw_bytes - v) * 100).toFixed(2)})` }).join(' | ')} |`)
  }
  out.push('', `Texts that read back wrong, and runs that stopped on a check, in all these runs: ${differ}.`, '',
    'Gaps and positions of the own text for the rules with a stitch of 4 positions for the first seam (a gap is 4,096 positions between two runs of own pieces of one text; every word after it has a large position, and Tantivy packs the positions of a word in blocks of 128 with the bits of the largest):', '',
    `| A run under these bytes stays own text | ${sets.map(d => `${d}: gaps / own text positions, % of raw / stitches, % of raw`).join(' | ')} |`, `|---|${sets.map(() => '---').join('|')}|`)
  for (const own of [...new Set(sets.flatMap(d => sweep[d].filter(x => x.first && x.k === 4).map(x => x.own)))].sort((a, b) => a - b)) {
    out.push(`| ${own ? n(own) : 'none'} | ${sets.map(d => { const x = sweep[d].find(x => x.first && x.k === 4 && x.own === own); if (!x) return '-'; const p = x.r.index.parts
      return `${n(x.r.counts.gaps_between_two_runs_of_new_pieces)} / ${pct(p.own_text_index.input.positions + p.own_text_index.output.positions, x.r.raw_bytes)} / ${pct(p.stitches.sum, x.r.raw_bytes)}` }).join(' | ')} |`)
  }
}

// 3. Checks.
out.push('', '## 3. Checks of the runs of step 1f', '',
  '| Data set | Spans | Texts read back that differ | Needles | Wrong answers: today | search of step 1d | search of step 1f | Wrong counts, search of step 1f | Needles of the kinds of step 1f | Segments | STOP |', '|---|---|---|---|---|---|---|---|---|---|---|')
for (const d of have) {
  const r = F[d], a = r.queries.answers
  out.push(`| ${d} | ${n(r.counts.spans)} | ${r.index_check.texts_read_back.texts_that_differ} | ${a.needles} | ${a.needles_with_a_wrong_answer_today} | ${a.needles_with_a_wrong_answer_1d} | ${a.needles_with_a_wrong_answer_1e} | ${a.needles_with_a_wrong_count_1e} | ${Object.values(a.needles_of_the_kinds_of_step_1f).join(' + ')} | ${r.queries.segments['1d']} | ${r.stop.length ? r.stop.join('; ') : 'none'} |`)
}
out.push('', 'Every answer (the set of spans) and every count is compared with a scan of the raw texts. The search of step 1d runs on the same index and does not read the stitches. The search of step 1f: a phrase by `one.rs` (`seam_pass` for 9 positions or fewer), one word by `Word`, letters inside a word by `Inside` (join.rs).', '')

// 4. Counted work.
const kinds = [...new Set(have.flatMap(d => Object.keys(F[d].queries.work_by_kind)))].sort()
const phrase = k => k.startsWith('phrase:') || /^1[def]:/.test(k)
out.push('## 4. Counted work: steps / steps of today, `step 1e (F57)` / `step 1f`', '',
  'Steps = list entries + positions + column values + recipe values + piece list entries + words of word lists walked. A look-up of a word in a word list is not a step. The first number is from the files of step 1e (its index, its search, its needles). The needles of the kinds `phrase:`, `word:`, `two words` and `letters` are the same texts in both runs (a needle can be in another kind: the kind comes from where its matches are). The needles of the kinds `1d:` and `1e:` are taken from the cut of each run, and the rule of step 1f changes which pieces are pointers: they are other needles of the same kind. The kinds `1f:` are new. A count is not a time: with a stitch of 4 positions the counted steps of the kinds `1f:` were under today and the rough clocks were 1.3 to 2.8 times today (section 5).',
  '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds) out.push(`| ${k} | ${have.map(d => `${E[d].queries.work_by_kind[k]?.['1e']?.steps_ratio ?? '-'} / ${F[d].queries.work_by_kind[k]?.['1e']?.steps_ratio ?? '-'}`).join(' | ')} |`)
out.push('', 'What the search of step 1f did for the phrases, sums over all phrase kinds: matches in the stitches and candidates of the phrases of 10 positions or more / tests (of those candidates; with a stitch of under 8 positions also of the words that a stitch does not hold) / lists "piece -> spans" read / recipe values read. The recipe values are the cost of a span that has a seam and no stitch for it: its recipe is read to see that the two pieces follow each other. Where each call holds its whole history the recipes are long:', '',
  `| | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
{
  const sum = (d, f) => kinds.filter(phrase).reduce((a, k) => a + (f(F[d].queries.work_by_kind[k]?.['1e']) ?? 0), 0)
  out.push(`| step 1f | ${have.map(d => `${n(sum(d, v => v?.candidates_of_the_long_phrases))} / ${n(sum(d, v => v?.candidates_tested))} / ${n(sum(d, v => v?.work?.piece_terms_asked))} / ${n(sum(d, v => v?.work?.recipe_values))}`).join(' | ')} |`)
}
out.push('', 'Look-ups of a word in a word list, look-ups / look-ups of today, `step 1e (F57)` / `step 1f`:', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
for (const k of kinds.filter(phrase)) out.push(`| ${k} | ${have.map(d => `${E[d].queries.work_by_kind[k]?.['1e']?.word_list_lookups_ratio ?? '-'} / ${F[d].queries.work_by_kind[k]?.['1e']?.word_list_lookups_ratio ?? '-'}`).join(' | ')} |`)

// 5. The size of a stitch.
const stitch = {}
for (const f of fs.readdirSync('results')) {
  const m = /^pieces-1f-stitch-(\d+)(-every-seam)?-(.+?)(-time|-time-seams)?\.json$/.exec(f)
  if (m && DATA.includes(m[3])) ((stitch[m[3]] ??= {})[`${m[1]}${m[2] ?? ''}`] ??= {})[m[4] ?? 'index'] = get(f)
}
for (const d of DATA.filter(d => stitch[d] && Object.values(stitch[d]).filter(x => x.index).length >= 3)) {
  const cols = Object.keys(stitch[d]).filter(c => stitch[d][c].index).sort((a, b) => (a.includes('every') ? 1 : 0) - (b.includes('every') ? 1 : 0) || parseInt(a) - parseInt(b))
  const name = c => c.includes('every') ? `${parseInt(c)} positions, EVERY seam, search of step 1e` : `${parseInt(c)} positions`
  const busy = cols.some(c => String(stitch[d][c]['-time']?.timed_result).startsWith('NO'))
  out.push('', `## 5. The size of a stitch on \`${d}\` (bench/magpie/pieces1f-stitch.sh)`, '',
    `Each column is an index of its own, with the rule of section 1 but for the size of a stitch. The last column is the index of step 1e with a stitch of 4 positions for every seam and the search of step 1e (F57 named this case with no file).${busy ? ' **The clocks are of a busy machine: NOT timed results.**' : ''}`, '',
    `| | ${cols.map(name).join(' | ')} |`, `|---|${cols.map(() => '---').join('|')}|`,
    `| store bytes / raw bytes (zstd 9, 1 MB) | ${cols.map(c => (z9(stitch[d][c].index.index) / stitch[d][c].index.raw_bytes).toFixed(4)).join(' | ')} |`,
    `| stitches, % of raw | ${cols.map(c => pct(stitch[d][c].index.index.parts.stitches.sum, stitch[d][c].index.raw_bytes)).join(' | ')} |`,
    `| wrong answers + wrong counts | ${cols.map(c => { const a = stitch[d][c].index.queries.answers; return a.needles_with_a_wrong_answer_1e + a.needles_with_a_wrong_count_1e }).join(' | ')} |`)
  const ks = [...new Set(cols.flatMap(c => Object.keys(stitch[d][c].index.queries.work_by_kind)))].filter(k => /^1[ef]:/.test(k) || k.startsWith('phrase:')).sort()
  for (const k of ks) out.push(`| ${k}: steps / steps of today | ${cols.map(c => stitch[d][c].index.queries.work_by_kind[k]?.['1e']?.steps_ratio ?? '-').join(' | ')} |`)
  for (const k of ks.filter(k => k.startsWith('1f:'))) out.push(`| ${k}: tests of the words that a stitch does not hold | ${cols.map(c => n(stitch[d][c].index.queries.work_by_kind[k]?.['1e']?.candidates_tested)).join(' | ')} |`)
  for (const [op, title] of [['spans', 'the 50 newest spans'], ['count', 'the count']]) for (const k of ks) {
    const cell = c => (stitch[d][c]['-time-seams']?.by_group?.[k] ?? stitch[d][c]['-time']?.by_group?.[k])?.[op]?.pieces_per_today_of_the_sums ?? '-'
    out.push(`| ${k}: ${title}, time / time today${busy ? ' (busy machine)' : ''} | ${cols.map(cell).join(' | ')} |`)
  }
}

// 6. What the gap costs.
{
  const rows = []
  const posOf = x => x.index.parts.own_text_index.input.positions + x.index.parts.own_text_index.output.positions
  const row = (d, r, how) => rows.push(`| ${d} | ${n(r.settings.gap_positions)} | ${r.settings.a_run_of_pointer_pieces_under_these_bytes_stays_own_text ? n(r.settings.a_run_of_pointer_pieces_under_these_bytes_stays_own_text) : 'none'} | ${n(r.counts.gaps_between_two_runs_of_new_pieces)} | ${(z9(r.index) / r.raw_bytes).toFixed(4)} | ${pct(posOf(r), r.raw_bytes)} | ${r.index_check.texts_read_back.texts_that_differ + r.stop.length} | ${how} |`)
  for (const d of DATA) {
    const gaps = fs.readdirSync('results').map(f => new RegExp(`^pieces-1f-gap-(\\d+)(-own-under-0)?-${d}\\.json$`).exec(f)).filter(Boolean)
    if (!gaps.length) continue
    if (gaps.some(m => !m[2]) && F[d]) row(d, F[d], 'the run of section 1')
    if (gaps.some(m => m[2]) && get(`pieces-1f-sweep-${d}-s8f.json`)) row(d, get(`pieces-1f-sweep-${d}-s8f.json`), 'a run of section 2')
    for (const m of gaps.sort((a, b) => (a[2] ? 1 : 0) - (b[2] ? 1 : 0) || b[1] - a[1])) row(d, get(m[0]), '`PIECES_GAP`: a measurement only')
  }
  if (rows.length) out.push('', '## 6. What the gap of 4,096 positions costs', '',
    'Between two runs of own pieces of one text the index has a gap of 4,096 positions (`stay::GAP`; the schema of the store has the same number), so that no phrase matches across text that is not there. Every word after a gap has a position that is 4,096 larger, and Tantivy packs the positions of a word in blocks of 128 with the bits of the largest. Measured: the same index (a stitch of 8 positions for the first seam) with another gap (`PIECES_GAP=<positions>`), bytes only, every text read back. **A smaller gap is not a result of the design**: a phrase of that many positions or more would then not be exact (the store refuses a phrase of 4,096 positions or more for this reason). The numbers say what the limit of 4,096 costs.', '',
    '| Data set | Gap, positions | A run under these bytes stays own text | Gaps | Store bytes / raw bytes (zstd 9, 1 MB) | Own text positions, % of raw | Texts that read back wrong + checks that stopped | From |', '|---|---|---|---|---|---|---|---|', ...rows)
}

// 7. Planted bugs.
try {
  const bugs = fs.readFileSync('results/pieces-1f-planted-bugs.jsonl', 'utf8').trim().split('\n').map(l => JSON.parse(l))
  out.push('', '## 7. Planted bugs (bench/magpie/pieces-planted1f.sh, on `dev`)', '',
    'Each bug on five indexes: a (`dev`, a stitch of 4, runs under 512 bytes own), b (the first 120 spans, one segment for each span), g (`dev` with forks), k (a stitch of 8, every repeat a pointer), m (a stitch of 3). Needles with a wrong answer + with a wrong count, search of step 1f.', '',
    '| Bug | Caught | a | b | g | k | m |', '|---|---|---|---|---|---|---|')
  for (const b of bugs) out.push(`| ${b.bug} | ${b.must_pass ? 'must pass: ' + (Object.values(b.runs).every(r => r.exit === 0) ? 'passes' : 'FAILS') : b.caught ? 'yes' : '**NO**'} | ${['a', 'b', 'g', 'k', 'm'].map(r => b.runs[r].no_result_file ? 'no file' : `${b.runs[r].needles_with_a_wrong_answer_1f} + ${b.runs[r].needles_with_a_wrong_count_1f}`).join(' | ')} |`)
} catch { /* not run yet */ }
out.push('')
console.log(out.join('\n'))
