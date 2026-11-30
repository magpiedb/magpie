// What a list of the 50 newest spans reads, counted: from result files of `magpie-bench pieces-time`, the counts
// only (segments read for the list today and with pieces, by step 1 and by step 2). The times are left out.
//   node bench/magpie/pieces-list-counts.mjs <name>=<pieces-time.json> ... > results/pieces-1b-list-counts-<data>.json
import fs from 'node:fs';
const out = { what: 'Counts from `magpie-bench pieces-time` (the times are left out): for the list of the 50 newest spans of each needle, the segments whose matches the list read (today, with pieces), and the segments that step 1 and step 2 of the pieces search read. Sums over the needles of a group. A needle with under 50 spans reads every segment, today and with pieces.', runs: {} };
for (const arg of process.argv.slice(2)) {
  const [name, file] = arg.split('=');
  const d = JSON.parse(fs.readFileSync(file, 'utf8'));
  const groups = {};
  for (const r of d.rows) {
    const c = r.the_list_of_spans_counted, g = groups[r.group] ??= { needles: 0, segments_of_the_index_times_needles: 0, segments_read_for_the_list_today: 0, segments_read_for_the_list_with_pieces: 0, segments_read_by_step_1: 0, segments_read_by_step_2: 0, steps_with_pieces: 0 };
    g.needles++;
    g.segments_of_the_index_times_needles += c.segments;
    for (const k of ['segments_read_for_the_list_today', 'segments_read_for_the_list_with_pieces', 'segments_read_by_step_1', 'segments_read_by_step_2', 'steps_with_pieces']) g[k] += c[k];
  }
  out.runs[name] = { data: d.data, mode: d.settings.mode, segments: d.settings.segments_pieces, needles: d.needles, runs_with_a_wrong_answer: d.runs_with_a_wrong_answer, by_group: Object.fromEntries(Object.entries(groups).sort()) };
}
console.log(JSON.stringify(out, null, 2));
