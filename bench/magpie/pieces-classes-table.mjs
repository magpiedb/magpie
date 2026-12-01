// ANU-72 step 1f, the measurement before a rule: results/pieces-1f-classes-*.json (counts of
// `magpie-bench pieces-classes`) with the bytes of step 1e (results/pieces-1e-*.json) -> markdown on stdout.
// usage: node bench/magpie/pieces-classes-table.mjs > results/pieces-1f-classes-TABLES.md
import fs from 'node:fs'
const DATA = ['heavy', 'small', 'real-swe-smith', 'real-wildchat', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
const get = f => { try { return JSON.parse(fs.readFileSync(`results/${f}`, 'utf8')) } catch { return null } }
const n = x => Number(x).toLocaleString('en-US')
const out = [
  '# Pieces, step 1f: what the pointers and the seams of step 1e cost, by class (ANU-72)',
  '',
  'Made by `node bench/magpie/pieces-classes-table.mjs` from `results/pieces-1f-classes-*.json` (counts of `magpie-bench pieces-classes`: one pass over each data file with the cutter, no index) and the bytes of `results/pieces-1e-*.json` (the index of step 1e: a stitch of 8 positions for every seam).',
  '',
  '**The bytes here are ESTIMATES**: a count of words times the mean bytes of one word in that part of the index of step 1e. They say where to look. The rules that came from them are measured with real indexes (`results/pieces-1f-TABLES.md`). The recipe values of a pointer are not in the estimate (all recipes together are 0.05 to 0.38% of the raw bytes in step 1e). Two more things this estimate does not hold, both found by the real indexes: (1) the stored text that a pointer saves (with zstd 9 and 1 MB blocks a repeat inside a block costs little: 4.5% of its bytes on `small`); (2) the cost of a GAP on the positions: a pointer run between two own pieces makes a gap of 4,096 positions, and every word after it then has a large position (on `small`: 0.8% of the raw bytes for 13,683 gaps).',
  '',
  'A RUN is the pointer pieces of a text that follow each other with no own piece between them. A SEAM is two pieces that follow each other in a text and are not next to each other in the own text of one span. A seam is FIRST when no earlier text of the trace and hour has the same two pieces one after the other.',
  '',
  '## 1. Seams: how many are the first of their two pieces',
  '',
  '| Data set | Seams | First seams | Share | Between two pointer pieces: all / first | From a pointer piece to an own piece: all / first | From an own piece to a pointer piece: all / first | Words of the stitches, 8 positions: all seams | first seams | 4 positions, first seams |',
  '|---|---|---|---|---|---|---|---|---|---|',
]
const C = Object.fromEntries(DATA.map(d => [d, get(`pieces-1f-classes-${d}.json`)]))
const E = Object.fromEntries(DATA.map(d => [d, get(`pieces-1e-${d}.json`)]))
const have = DATA.filter(d => C[d] && E[d])
for (const d of have) {
  const s = C[d].seams, a = s.all
  const k = x => `${n(x.seams)} / ${n(x.first_seams)}`
  out.push(`| ${d} | ${n(a.seams)} | ${n(a.first_seams)} | ${(a.first_seams / a.seams * 100).toFixed(1)}% | ${k(s.between_two_pointer_pieces)} | ${k(s.from_a_pointer_piece_to_an_own_piece)} | ${k(s.from_an_own_piece_to_a_pointer_piece)} | ${n(a.stitch_words_by_size['8'])} | ${n(a.stitch_words_of_the_first_seams_by_size['8'])} | ${n(a.stitch_words_of_the_first_seams_by_size['4'])} |`)
}
out.push('', 'The seam counts are those of step 1e (`results/pieces-1e-TABLES.md`). A seam that is not the first is a repeat of a seam that an earlier span has: its stitch has the same words. In a trace where each call holds its history, call n has the seams of call n - 1 again.', '',
  '## 2. Mean bytes of one word in the index of step 1e (zstd 3 and 16 KB blocks for the store; the index parts do not depend on that)', '',
  '| Data set | One word of own text (span list and position) | One word of a words field (span list) | One word of a stitch (span list and position) | One pointer term (list and word list) |', '|---|---|---|---|---|')
const unit = {}
for (const d of have) {
  const e = E[d], p = e.index.parts, tf = e.index.text_fields
  const own = (p.own_text_index.input.span_lists + p.own_text_index.input.positions + p.own_text_index.output.span_lists + p.own_text_index.output.positions) / (tf.input.positions + tf.output.positions)
  const w = (p.words_fields.w_in.span_lists + p.words_fields.w_out.span_lists) / (tf.w_in.span_list_entries + tf.w_out.span_list_entries)
  const x = (p.stitches.x_in.span_lists + p.stitches.x_in.positions + p.stitches.x_out.span_lists + p.stitches.x_out.positions) / (tf.x_in.positions + tf.x_out.positions)
  const term = p.pointer_terms.sum / e.counts.pointers_named_by_recipes
  unit[d] = { own, w, x, term }
  out.push(`| ${d} | ${own.toFixed(2)} | ${w.toFixed(2)} | ${x.toFixed(2)} | ${term.toFixed(2)} |`)
}
out.push('', '## 3. The pointer runs by class: what a class saves in the index and what it costs, in % of the raw bytes (estimate)', '',
  '`saves`: the words of the runs, which the index of today has with positions. `costs`: their words in the words field, their pointer terms, and the stitches of their seams (8 positions; `first seams only`: with a stitch for a first seam only). `net`: saves minus costs, with a stitch for every seam / for the first seams only. A class with a net under 0 loses bytes as pointers (bold). Classes with under 0.005% on every side are left out.', '')
for (const d of have) {
  const raw = E[d].raw_bytes, u = unit[d], pct = x => (x / raw * 100).toFixed(2)
  out.push(`### ${d}`, '', '| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |', '|---|---|---|---|---|---|---|---|---|---|---|---|---|')
  const tot = { save: 0, w: 0, t: 0, s: 0, s1: 0 }
  for (const c of C[d].pointer_runs_by_class) {
    const save = c.words_with_positions_that_are_not_indexed * u.own, w = c.words_in_the_words_field * u.w, t = c.pointer_terms * u.term
    const s = c.seams.stitch_words_by_size['8'] * u.x, s1 = c.seams.stitch_words_of_the_first_seams_by_size['8'] * u.x
    tot.save += save; tot.w += w; tot.t += t; tot.s += s; tot.s1 += s1
    const net = save - w - t - s, net1 = save - w - t - s1
    if (Math.max(save, w, s) / raw < 0.00005) continue
    const b = (x, v) => v < 0 ? `**${x}**` : x
    out.push(`| ${c.where} | ${c.pieces_in_the_run} | ${c.bytes_of_the_run} | ${n(c.runs)} | ${(c.bytes / 1e6).toFixed(1)} | ${pct(save)} | ${pct(w)} | ${pct(t)} | ${pct(s)} | ${pct(s1)} | ${b(pct(net), net)} | ${b(pct(net1), net1)} | ${b((net / c.runs).toFixed(0), net)} / ${b((net1 / c.runs).toFixed(0), net1)} |`)
  }
  out.push(`| **all runs** | | | | | ${pct(tot.save)} | ${pct(tot.w)} | ${pct(tot.t)} | ${pct(tot.s)} | ${pct(tot.s1)} | ${pct(tot.save - tot.w - tot.t - tot.s)} | ${pct(tot.save - tot.w - tot.t - tot.s1)} | |`, '')
}
out.push('## 4. What it says', '',
  '- Many stitches of step 1e are repeats. The first seams are 27% (`heavy`) and 46% (`small`) of all seams, 82% to 98% on the three real data sets where a call holds its new messages only, and under 6% where each call holds its whole history. A stitch for the first seam only takes the rest away.',
  '- The words fields are the largest cost of the pointers on every data set. This step does not change them.',
  '- The classes that lose bytes as pointers are the runs of under 256 bytes at the end of a text and between two own pieces, and (with a stitch for every seam) some runs of under 512 bytes at the start of a text. They are few bytes in this estimate. The real indexes say more: a run between two own pieces also makes a gap (see the note at the top).', '')
console.log(out.join('\n'))
