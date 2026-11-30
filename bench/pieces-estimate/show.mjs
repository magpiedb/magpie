import fs from 'node:fs';
for (const f of process.argv.slice(2)) {
  const r = JSON.parse(fs.readFileSync(f));
  const mb = n => (n / 1e6).toFixed(1);
  console.log(`\n=== ${f}  spans ${r.spans} traces ${r.traces} file ${mb(r.file_bytes)} MB text ${mb(r.text_bytes)} MB texts ${r.texts}; in pieces: ${r.texts_with_pieces} texts ${mb(r.bytes_in_pieces)} MB; words: positions ${r.positions} entries ${r.entries}`);
  console.log(' inline', Object.entries(r.inline).map(([k, v]) => `<${k}: ${v.texts} texts ${mb(v.bytes)} MB`).join('; '));
  console.log(' simple:', r.simple_alternative.blocks.map(z => `z${z.zstd_level}/${z.block_bytes >> 10}K${z.long_window_log ? '/long' : ''}=${mb(z.bytes)}`).join(' '), `perTrace z9/long27=${mb(r.simple_alternative.per_trace_zstd9_long27.bytes)} z3/long27=${mb(r.simple_alternative.per_trace_zstd3_long27.bytes)}`);
  for (const x of r.rules) {
    console.log(` ${x.rule.padEnd(9)} recipes ${x.recipes} refs ${x.refs} runs ${x.runs} glueMB ${mb(x.end_bytes_kept_in_recipes)} tails ${x.pieces_made_by_the_end_of_a_text} matched ${x.pieces_found_by_their_start} biggest ${x.biggest_piece}`);
    for (const s of ['trace_and_hour', 'trace', 'hour', 'day', 'store']) {
      const t = x[s];
      console.log(`    ${s.padEnd(15)} pieces ${String(t.pieces).padStart(8)} MB ${mb(t.bytes).padStart(8)} repeat ${t.share_of_text_in_pieces_that_is_a_repeat} pos ${t.positions} ent ${t.span_list_entries} ${t.after_zstd ? t.after_zstd.map(z => `z${z.zstd_level}/${z.block_bytes >> 10}K=${mb(z.bytes)}`).join(' ') : ''}`);
    }
  }
  const fo = r.fan_out;
  console.log(' fan-out (word: spans today | pieces | start | end | traces | spans of traces | uses)');
  fo.words.forEach((w, k) => console.log(`    ${w.word.padEnd(14)} ${fo.spans_today[k]} | ${fo.pieces[k]} | ${fo.pieces_that_start_with[k]} | ${fo.pieces_that_end_with[k]} | ${fo.traces[k]} | ${fo.spans_of_those_traces[k]} | ${fo.uses_of_those_pieces[k]}   (${w.why})`));
}
