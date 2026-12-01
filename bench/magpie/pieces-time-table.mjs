// The table of the timed pieces searches (ANU-72): results/pieces-time-<data>-<run>.json -> markdown on stdout.
// usage: node bench/magpie/pieces-time-table.mjs > results/pieces-time-TABLES.md
import fs from 'node:fs'
//        node bench/magpie/pieces-time-table.mjs 1c > results/pieces-time-1c-TABLES.md   (step 1c: the search of step 1b, W, W with the first filter)
const DATA = ['heavy', 'small', 'real-swe-smith', 'real-wildchat', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
const C = process.argv[2] === '1c'
const RUNS = C ? ['all-1b', 'all-w', 'all-w-filter'] : ['auto-r1', 'auto-r2', 'piece', 'scan']
const load = (d, r) => { try { return JSON.parse(fs.readFileSync(`results/pieces-time-${C ? '1c-' : ''}${d}-${r}.json`, 'utf8')) } catch { return null } }
const ms = (g, side) => g ? (g[`${side}_ms_sum`] / g.needles).toFixed(3) : '-'
const ratio = g => g ? String(g.pieces_per_today_of_the_sums) : '-'
//        node bench/magpie/pieces-time-table.mjs 1d > results/pieces-time-1d-TABLES.md   (step 1d next to step 1b and W)
if (process.argv[2] === '1d') {
  const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
  const runs = Object.fromEntries(DATA.map(d => [d, [get(`pieces-time-1c-${d}-all-1b.json`), get(`pieces-time-1c-${d}-all-w.json`), get(`pieces-time-1d-${d}.json`)]]))
  const have = DATA.filter(d => runs[d][2])
  let wrong = 0
  for (const d of have) wrong += runs[d][2].runs_with_a_wrong_answer ?? 0
  const kinds = [...new Set(have.flatMap(d => Object.keys(runs[d][2].by_group)))].sort()
  const cell = g => g ? String(g.pieces_per_today_of_the_sums) : '-'
  const out = [
    '# Search times of step 1d against today, next to step 1b and W (ANU-72, step 1d)',
    '',
    'Made by `node bench/magpie/pieces-time-table.mjs 1d` from `results/pieces-time-1d-*.json` (runs of `bench/magpie/pieces1d-time.sh`) and, for step 1b and W, from `results/pieces-time-1c-*-all-1b.json` and `-all-w.json`.',
    'One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.',
    'A cell: time with pieces / time today, for `step 1b` / `W of step 1c` / `step 1d`. Above 1: slower than today. Each ratio has the "today" of its own session: the first two are from the session of step 1c, so compare them with the third with care (AGENTS.md, rule 2). The kinds that start with `1d:` are new needles: only step 1d has them.',
    '',
  ]
  for (const [kind, title] of [['spans', 'The 50 newest spans that match'], ['count', 'The count of the spans that match'], ['traces', 'The count and the 50 newest traces with a span that matches']]) {
    out.push(`## ${title}`, '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
    for (const k of kinds) out.push(`| ${k} | ${have.map(d => runs[d].map(r => cell(r?.by_group?.[k]?.[kind])).join(' / ')).join(' | ')} |`)
    out.push('')
  }
  out.push('## Step 1d: ms for one needle (the 50 newest spans), today and with step 1d', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
  for (const k of kinds) out.push(`| ${k} | ${have.map(d => { const g = runs[d][2].by_group[k]?.spans; return g ? `${ms(g, 'today')} / ${ms(g, 'pieces')}` : '-' }).join(' | ')} |`)
  out.push('', `Runs with a wrong answer, all files of step 1d: ${wrong}.`, '')
  console.log(out.join('\n'))
  process.exit(0)
}
//        node bench/magpie/pieces-time-table.mjs 1f > results/pieces-1f-time-TABLES.md   (step 1f next to step 1e, one session)
//        node bench/magpie/pieces-time-table.mjs 1f rough > results/pieces-1f-rough-time-TABLES.md   (the same from runs on a busy machine: NOT timed results)
if (process.argv[2] === '1f') {
  const pre = process.argv[3] === 'rough' ? 'pieces-1f-rough' : 'pieces-1f'
  const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
  // [the index and the search of step 1e, the index and the search of step 1f], of one session
  const runs = Object.fromEntries(DATA.map(d => [d, [get(`${pre}-time-${d}-index-1e.json`), get(`${pre}-time-${d}.json`)]]))
  const words = Object.fromEntries(DATA.map(d => [d, get(`${pre}-words-${d}.json`)]))
  const have = DATA.filter(d => runs[d][1])
  let wrong = 0
  for (const d of have) wrong += (runs[d][1].runs_with_a_wrong_answer ?? 0) + (runs[d][0]?.runs_with_a_wrong_answer ?? 0) + (words[d]?.runs_with_a_wrong_answer ?? 0)
  const busy = have.filter(d => String(runs[d][1].timed_result).startsWith('NO'))
  const kinds = [...new Set(have.flatMap(d => Object.keys(runs[d][1].by_group)))].sort()
  const cell = g => g ? String(g.pieces_per_today_of_the_sums) : '-'
  const out = [
    `# Search times of step 1f against today, next to step 1e (ANU-72, step 1f)${busy.length ? ': ROUGH CLOCKS, NOT TIMED RESULTS' : ''}`,
    '',
    `Made by \`node bench/magpie/pieces-time-table.mjs 1f${pre.endsWith('rough') ? ' rough' : ''}\` from \`results/${pre}-time-*.json\` and \`results/${pre}-words-*.json\` (runs of \`bench/magpie/pieces1f-time.sh\`).`,
    busy.length ? `**A busy machine: other programs were running (the files say so in \`timed_result\`). These numbers are for the direction of the work only. Do not quote them as times.** Data sets: ${busy.join(', ')}.` : 'One machine, AC power, nothing else running, one thread, throw-away indexes (not a store).',
    'Each time is the median of the warm runs of one needle; a cell is from the sums over the needles of a kind.',
    'A cell: time with pieces / time today, for `the index and the search of step 1e (a stitch of 8 positions for every seam)` / `the index and the search of step 1f`. Above 1: slower than today. Both are of one session, each with its own control index (the two controls are the same spans). The kinds that start with `1f:` are needles of step 1f; the index of step 1e has them too in this run (`kinds-1f`).',
    '',
  ]
  for (const [kind, title] of [['spans', 'The 50 newest spans that match'], ['count', 'The count of the spans that match'], ['traces', 'The count and the 50 newest traces with a span that matches']]) {
    out.push(`## ${title}`, '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
    for (const k of kinds) out.push(`| ${k} | ${have.map(d => runs[d].map(r => cell(r?.by_group?.[k]?.[kind])).join(' / ')).join(' | ')} |`)
    out.push('')
  }
  out.push('## Step 1f: ms for one needle (the 50 newest spans), today and with step 1f', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
  for (const k of kinds) out.push(`| ${k} | ${have.map(d => { const g = runs[d][1].by_group[k]?.spans; return g ? `${ms(g, 'today')} / ${ms(g, 'pieces')}` : '-' }).join(' | ')} |`)
  const phrase = k => k.startsWith('phrase:') || /^1[def]:/.test(k)
  const worst = (i, kind) => have.map(d => { const v = kinds.filter(phrase).map(k => [runs[d][i]?.by_group?.[k]?.[kind]?.pieces_per_today_of_the_sums, k]).filter(x => x[0] != null).sort((a, b) => b[0] - a[0])[0]; return v ? `${v[0]} (${v[1]})` : '-' })
  out.push('', '## The slowest phrase kind of each data set', '', `| | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`,
    `| the 50 newest spans, step 1e | ${worst(0, 'spans').join(' | ')} |`, `| the 50 newest spans, step 1f | ${worst(1, 'spans').join(' | ')} |`, `| the count, step 1e | ${worst(0, 'count').join(' | ')} |`, `| the count, step 1f | ${worst(1, 'count').join(' | ')} |`)
  const hw = have.filter(d => words[d])
  if (hw.length) {
    out.push('', '## One word, and letters inside a word: the query of steps 1d and 1e, and the query of step 1f, back to back on the index of step 1f', '',
      'A cell: time / time today, for `the query of steps 1d and 1e` / `the query of step 1f`; in brackets the ms of today, summed over the needles. One word, steps 1d and 1e: the union of four lists. Step 1f (`Word`): the same union, but the lengths of the lists say when every span of a segment has the word (today Tantivy does that for a list as long as its segment), and when the count is a sum of two lengths. Letters inside a word, steps 1d and 1e: four regex queries. Step 1f (`Inside`): one walk of the word list of each text field. `step 1f on the control`: the query of step 1f on the index of today: the same walk of two word lists as today, but with the keys (Tantivy asks for none), and a look-up in an empty words field for each word with the letters.',
      '', `| | ${hw.join(' | ')} |`, `|---|${hw.map(() => '---').join('|')}|`)
    const groups = [...new Set(hw.flatMap(d => Object.keys(words[d].one_word)))].sort()
    for (const g of groups) for (const [key, title] of [['count_ms_sum', 'the count'], ['newest_50_spans_ms_sum', 'the 50 newest spans']]) {
      out.push(`| ${g}, ${title} | ${hw.map(d => { const v = words[d].one_word[g]?.[key]; return v ? `${v.four_lists_per_today ?? '-'} / ${v.step_1f_per_today ?? '-'} (${v.today})` : '-' }).join(' | ')} |`)
    }
    out.push(`| word: in most spans: needles / of them, today has a list as long as the segment in every segment / the two lists of the pieces index sum to it | ${hw.map(d => { const v = words[d].one_word['word: in most spans (50% or more)']; return v ? `${v.needles} / ${v.needles_for_which_a_list_of_today_is_as_long_as_the_segment_in_every_segment} / ${v.needles_for_which_the_two_lists_of_a_text_field_sum_to_the_segment_in_every_segment}` : '-' }).join(' | ')} |`)
    const L = d => words[d].letters_inside_a_word
    out.push(`| letters inside a word, the count | ${hw.map(d => `${L(d).count_ms_sum.four_regex_queries_per_today} / ${L(d).count_ms_sum.step_1f_per_today} (${L(d).count_ms_sum.today})`).join(' | ')} |`,
      `| letters inside a word: step 1f on the control / today | ${hw.map(d => L(d).count_ms_sum.step_1f_on_the_control_per_today).join(' | ')} |`,
      `| letters inside a word, the walk of the word lists alone, ms: 2 fields of the control / 4 fields of the pieces index / 2 fields of the pieces index | ${hw.map(d => { const w = L(d).walk_alone_ms_sum; return `${w.input_and_output_of_the_control} / ${w.the_four_fields_of_the_pieces_index} / ${w.input_and_output_of_the_pieces_index}` }).join(' | ')} |`,
      `| words of the words fields of all segments / of them, only the words field of their segment has them | ${hw.map(d => `${L(d).words_of_the_words_fields_of_all_segments.toLocaleString('en-US')} / ${L(d).of_which_only_the_words_field_of_their_segment_has.toLocaleString('en-US')}`).join(' | ')} |`)
  }
  out.push('', `Runs with a wrong answer, all files: ${wrong}.`, '')
  console.log(out.join('\n'))
  process.exit(0)
}
//        node bench/magpie/pieces-time-table.mjs 1e > results/pieces-time-1e-TABLES.md   (step 1e next to step 1d)
if (process.argv[2] === '1e') {
  const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
  // [step 1d in its own session (F54), step 1d on the index of step 1e in the session of step 1e, step 1e]
  const runs = Object.fromEntries(DATA.map(d => [d, [get(`pieces-time-1d-${d}.json`), get(`pieces-time-1e-${d}-search-1d.json`), get(`pieces-time-1e-${d}.json`)]]))
  const have = DATA.filter(d => runs[d][2])
  let wrong = 0
  for (const d of have) wrong += (runs[d][2].runs_with_a_wrong_answer ?? 0) + (runs[d][1]?.runs_with_a_wrong_answer ?? 0)
  const kinds = [...new Set(have.flatMap(d => Object.keys(runs[d][2].by_group)))].sort()
  const cell = g => g ? String(g.pieces_per_today_of_the_sums) : '-'
  const out = [
    '# Search times of step 1e against today, next to step 1d (ANU-72, step 1e)',
    '',
    'Made by `node bench/magpie/pieces-time-table.mjs 1e` from `results/pieces-time-1e-*.json` (runs of `bench/magpie/pieces1e-time.sh`) and `results/pieces-time-1d-*.json` (F54).',
    'One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.',
    'A cell: time with pieces / time today, for `step 1d in its own session (F54, the index with no stitches)` / `the search of step 1d on the index of step 1e, in the session of step 1e` / `step 1e`. Above 1: slower than today. Compare the second with the third: they have the "today" of one session (AGENTS.md, rule 2). The kinds that start with `1e:` are new needles: the files of F54 do not have them.',
    '',
  ]
  for (const [kind, title] of [['spans', 'The 50 newest spans that match'], ['count', 'The count of the spans that match'], ['traces', 'The count and the 50 newest traces with a span that matches']]) {
    out.push(`## ${title}`, '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
    for (const k of kinds) out.push(`| ${k} | ${have.map(d => runs[d].map(r => cell(r?.by_group?.[k]?.[kind])).join(' / ')).join(' | ')} |`)
    out.push('')
  }
  out.push('## Step 1e: ms for one needle (the 50 newest spans), today and with step 1e', '', `| Kind of search | ${have.join(' | ')} |`, `|---|${have.map(() => '---').join('|')}|`)
  for (const k of kinds) out.push(`| ${k} | ${have.map(d => { const g = runs[d][2].by_group[k]?.spans; return g ? `${ms(g, 'today')} / ${ms(g, 'pieces')}` : '-' }).join(' | ')} |`)
  // The targets of step 1e, for the list of the 50 newest spans.
  const HISTORY = ['real-lmcache', 'real-swe-smith-full-history']
  const over = []
  for (const d of have) for (const k of kinds) {
    const [, same, e] = runs[d].map(r => r?.by_group?.[k]?.spans?.pieces_per_today_of_the_sums)
    if (e == null) continue
    const isNew = k.startsWith('1d:') || k.startsWith('1e:'), phrase = isNew || k.startsWith('phrase:')
    const limit = !phrase ? null : HISTORY.includes(d) ? 2 : isNew ? 2 : 1.3
    if (limit != null && e > limit) over.push(`- \`${d}\`, ${k}: ${e} (target: at most ${limit})`)
    if (phrase && !isNew && HISTORY.includes(d) && same != null && e > same * 1.05) over.push(`- \`${d}\`, ${k}: ${e}, the search of step 1d in the same session: ${same} (target: not slower)`)
  }
  out.push('', '## The targets of step 1e (the list of the 50 newest spans)', '',
    'On `heavy`, `small`, `real-swe-smith`, `real-wildchat`, `real-lmcache-new`: a phrase kind of the earlier steps (`phrase: ...`) at most 1.3 times today, a new kind (`1d: ...`, `1e: ...`) at most 2 times. On `real-lmcache` and `real-swe-smith-full-history`: no phrase kind above 2 times, and a kind of the earlier steps not slower than the search of step 1d (here: more than 5% over it in the same session).',
    '', over.length ? 'Not met:' : 'All met in these files.', ...over)
  out.push('', `Runs with a wrong answer, all files of step 1e: ${wrong}.`, '')
  console.log(out.join('\n'))
  process.exit(0)
}
if (C) {
  // Step 1c: one table for each kind of answer; a cell is `1b / W / W with the filter`, time with pieces / time today.
  let wrong = 0
  const runs = Object.fromEntries(DATA.map(d => [d, RUNS.map(r => load(d, r))]))
  for (const d of DATA) for (const r of runs[d]) wrong += r?.runs_with_a_wrong_answer ?? 0
  const kinds = [...new Set(DATA.flatMap(d => Object.keys(runs[d][0]?.by_group ?? {})))].sort()
  const out = [
    '# Search times with pieces against today: step 1b, W, W with the first filter (ANU-72, step 1c)',
    '',
    'Made by `node bench/magpie/pieces-time-table.mjs 1c` from `results/pieces-time-1c-*.json` (runs of `bench/magpie/pieces1c-time.sh` with `RUNS=all`: every long text as pieces; script and order of the runs: `results/pieces-time-1c-run.sh`, `-run.log`).',
    'One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.',
    'A cell: time with pieces / time today, for `the search of step 1b` / `W` (the words of the pieced texts in a list on the span) / `W with the first filter of a phrase`. Above 1: slower than today.',
    '',
  ]
  for (const [kind, title] of [['spans', 'The 50 newest spans that match'], ['count', 'The count of the spans that match'], ['traces', 'The count and the 50 newest traces with a span that matches']]) {
    out.push(`## ${title}`, '', `| Kind of search | ${DATA.join(' | ')} |`, `|---|${DATA.map(() => '---').join('|')}|`)
    for (const k of kinds) out.push(`| ${k} | ${DATA.map(d => runs[d].map(r => ratio(r?.by_group?.[k]?.[kind])).join(' / ')).join(' | ')} |`)
    out.push('')
  }
  out.push(`Runs with a wrong answer, all files: ${wrong}.`, '')
  console.log(out.join('\n'))
  process.exit(0)
}
let wrong = 0
const out = [
  '# Search times with pieces against today (ANU-72, step 1b)',
  '',
  'Made by `node bench/magpie/pieces-time-table.mjs` from `results/pieces-time-*.json` (runs of `magpie-bench pieces-time`; the order of the runs: `results/pieces-time-run.log`).',
  'One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is the sum over the needles of a kind.',
  'Ratio = time with pieces / time today: above 1, pieces are slower. `auto` is the rule of step 1b (two rounds); `piece` and `scan` are the two ways of step 2, each forced.',
  'Count: the number of spans that match. Spans: the 50 newest spans that match. Traces: the count and the 50 newest traces with a span that matches.',
  '',
]
for (const d of DATA) {
  const runs = RUNS.map(r => load(d, r))
  if (!runs[0]) continue
  for (const r of runs) wrong += r?.runs_with_a_wrong_answer ?? 0
  const s = runs[0].settings
  out.push(`## ${d}`, '', `${s.docs_today} spans, ${s.traces} traces, ${s.segments_today} segments today, ${s.segments_pieces} with pieces, ${runs[0].needles} needles.`, '',
    '| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |',
    '|---|---|---|---|---|---|---|---|---|---|')
  for (const k of Object.keys(runs[0].by_group).sort()) {
    const g = runs.map(r => r?.by_group?.[k])
    const two = kind => `${ratio(g[0]?.[kind])} / ${ratio(g[1]?.[kind])}`
    out.push(`| ${k} | ${g[0].spans.needles} | ${ms(g[0].spans, 'today')} | ${ms(g[0].spans, 'pieces')} | ${two('count')} | ${two('spans')} | ${two('traces')} | ${ratio(g[2]?.spans)} | ${ratio(g[3]?.spans)} | ${g[0].spans.pieces_per_today_worst_needle} |`)
  }
  out.push('')
}
// One table over all data sets: the ratio of the list of spans and, in brackets, of the count (round 1).
const kinds = [...new Set(DATA.flatMap(d => Object.keys(load(d, 'auto-r1')?.by_group ?? {})))].sort()
out.push('## All data sets: spans list ratio (count ratio), round 1 of `auto`', '', `| Kind of search | ${DATA.join(' | ')} |`, `|---|${DATA.map(() => '---').join('|')}|`)
for (const k of kinds) out.push(`| ${k} | ${DATA.map(d => { const g = load(d, 'auto-r1')?.by_group?.[k]; return g ? `${ratio(g.spans)} (${ratio(g.count)})` : '-' }).join(' | ')} |`)
out.push('', `Runs with a wrong answer, all files: ${wrong}.`, '')
console.log(out.join('\n'))
