// Estimates of the store size with pieces, from the counts of cut.mjs and the measured result files. ESTIMATES.
import fs from 'node:fs';
const R = '/Users/anuragojha/.t3/worktrees/magpie/t3-55f1018f/results';
const j = f => JSON.parse(fs.readFileSync(f));
const PIECE_DOC = 20, RUN = 5, RECIPE = 2;
const rows = [];
for (const [name, parts, cutFile] of [['heavy', 'heavy', 'heavy'], ['small', 'small', 'small'], ['real-swe-smith', 'real-swe-smith', 'real-swe-smith'], ['real-wildchat', 'real-wildchat', 'real-wildchat'], ['swe-smith, full history', 'real-swe-smith', 'real-swe-smith-full-history']]) {
  if (!fs.existsSync(`/tmp/anu72/out/${cutFile}.json`)) continue;
  const c = j(`/tmp/anu72/out/${cutFile}.json`);
  const full = c.full_history;
  const asIs = full ? j('/tmp/anu72/out/real-swe-smith.json') : c;
  const z = (list, lv, bl) => list.find(x => x.zstd_level === lv && x.block_bytes === bl).bytes;
  for (const [label, file, lv, bl] of [['today', `${R}/disk-parts-${parts}.json`, 3, 16384], ['zstd 9, 1 MB', `${R}/disk-parts-${parts}-zstd9-b1048576.json`, 9, 1 << 20]]) {
    const a = j(file), t = a.tantivy.spans, tf = a.text_fields;
    const ent = tf.input.span_list_entries + tf.output.span_list_entries, pos = tf.input.positions + tf.output.positions;
    const lists = t.span_lists.input + t.span_lists.output, places = t.positions.input + t.positions.output;
    const bEnt = lists / ent, bPos = places / pos;
    const store = a.files.spans.store, total = a.disk_bytes;
    const rest = total - store - lists - places;
    const zAllAsIs = z(asIs.simple_alternative.blocks, lv, bl);
    const nonText = store - zAllAsIs; // ids, numbers, attributes of the stored spans
    // without pieces
    const raw = full ? a.raw.file_bytes - asIs.text_bytes + c.text_bytes : a.raw.file_bytes;
    const zAll = z(c.simple_alternative.blocks, lv, bl);
    const base = full
      ? { stored: zAll + nonText, lists: c.entries * bEnt, places: c.positions * bPos, rest }
      : { stored: store, lists, places, rest };
    base.total = base.stored + base.lists + base.places + base.rest;
    for (const rule of c.rules.filter(r => ['1k', '512', '2k'].includes(r.rule))) {
      const th = rule.trace_and_hour;
      const inl = c.inline['256'].bytes / c.text_bytes;
      const piecesStored = z(th.after_zstd, lv, bl);
      const storedRest = nonText + inl * zAll;
      const idxPieces = th.positions * bPos + th.span_list_entries * bEnt;
      const idxInline = inl * (c.entries * bEnt + c.positions * bPos);
      const recipes = rule.runs * RUN + rule.recipes * RECIPE + rule.end_bytes_kept_in_recipes * 0.5;
      const over = th.pieces * PIECE_DOC;
      const total = piecesStored + storedRest + idxPieces + idxInline + recipes + over + rest;
      rows.push({ data: name, settings: label, rule: rule.rule, raw, measured_or_base: +(base.total / raw).toFixed(4), base_measured: !full, with_pieces: +(total / raw).toFixed(4),
        parts_pct_of_raw: Object.fromEntries(Object.entries({ pieces_stored: piecesStored, pieces_lists: th.span_list_entries * bEnt, pieces_places: th.positions * bPos, recipes, piece_docs: over, inline_and_span_docs: storedRest + idxInline, rest }).map(([k, v]) => [k, +(100 * v / raw).toFixed(2)])),
        base_parts_pct: Object.fromEntries(Object.entries({ stored: base.stored, lists: base.lists, places: base.places, rest: base.rest }).map(([k, v]) => [k, +(100 * v / raw).toFixed(2)])),
        b_per_entry: +bEnt.toFixed(3), b_per_position: +bPos.toFixed(3), pieces: th.pieces, runs: rule.runs });
    }
  }
}
fs.writeFileSync('/tmp/anu72/out/estimates.json', JSON.stringify(rows, null, 1));
for (const r of rows) console.log(`${r.data.padEnd(24)} ${r.settings.padEnd(13)} ${r.rule.padEnd(4)} base ${r.measured_or_base}${r.base_measured ? '' : '(est)'} -> pieces ${r.with_pieces}  base ${JSON.stringify(r.base_parts_pct)}  pieces ${JSON.stringify(r.parts_pct_of_raw)}`);
