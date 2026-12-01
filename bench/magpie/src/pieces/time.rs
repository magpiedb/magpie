// `magpie-bench pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window]
//                           [words] [filter] [only=<part of a group name>] [max=<needles>]`
// `words` (W) and `filter` (the first filter of a phrase) need indexes built with `words` (step 1c, join.rs).
// R is not a switch here: it is in the indexes (`pieces ... repeat=<share>`).
// Step 1d is not a switch either: on indexes built with `stay` the search is `Mode::STAY` (join.rs, stay.rs).
// `search=1e`: on indexes built with `stay`, the phrase search of step 1e (one.rs) in place of that of step 1d.
// `split [rows]`: not the timed run: where the time of a phrase goes (`split_main`).
//
// The needles of `magpie-bench pieces` with a clock, on the two indexes that a run with `keep` left in its work
// folder: the control (the queries of today) and the pieces index (`PieceJoin`, join.rs). For each needle:
//   count    the count of the spans that match                        (`Store::count`: a search with `Count`)
//   spans    the 50 newest spans that match, no count                 (`Store::search_query`)
//   traces   the count and the 50 newest traces with a span that matches   (`Store::find_traces` with `anySpan`:
//            the trace number of each span that matches, then the summaries of those traces by time)
//   traces, short way   with pieces and one word only: the traces of the pieces that match (design 3.7)
// One cold run, then `runs` warm runs; the median of the warm runs. Every run's answer is compared with the scan
// of the raw texts (count, ids in order). A wrong answer is a FAIL and the program ends with 1.
//
// The list code is a copy of `Store::top_by_time` and `TopByTime` (crates/core/src/query.rs) without the cursor:
// segments from the newest on, a stop when 50 are kept and no segment left can hold a newer one, the time read
// before the ids. One thread (the store uses up to 8 for a search over 50,000 documents in 2 segments or more).
// The store was not changed: these are times of the bench's indexes, not of a store with pieces.
//
// Run it with nothing else running, on AC power (AGENTS.md, rule 2).
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};
use tantivy::collector::Count;
use tantivy::query::{ConstScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{BitSet, DocId, Index, Score, Searcher, SegmentReader};

use super::index::{self, Idx};
use super::join::{self, Join, Mode, Work};
use super::{shown, Side};

/// The best `limit` documents by time (newest first; ties by id, then by id2), and the count of all matches when
/// `count` is set. Returns (count, (time, id, id2) in order, segments whose matches were read for the list).
fn newest(s: &Searcher, q: &dyn Query, id: &str, id2: Option<&str>, limit: usize, count: bool) -> (u64, Vec<(i64, String, String)>, usize) {
    let weight = q.weight(EnableScoring::disabled_from_searcher(s)).unwrap();
    // (newest time, oldest time, segment). A segment with no time has no row of the list: it is only counted.
    let (mut order, mut no_rows) = (Vec::new(), Vec::new());
    for (ord, seg) in s.segment_readers().iter().enumerate() {
        let col = seg.fast_fields().i64("started_at").unwrap();
        if col.values.num_vals() == 0 {
            no_rows.push(ord);
        } else {
            order.push((col.max_value(), col.min_value(), ord));
        }
    }
    order.sort_unstable_by_key(|x| Reverse((x.0, x.2)));
    // (time, !id ordinal, !id2 ordinal, segment, document): bigger is better.
    let mut cands: Vec<(i64, u64, u64, usize, DocId)> = Vec::new();
    let (mut n, mut kept): (u64, Vec<i64>) = (0, Vec::new());
    let (mut i, mut step) = (0, order.iter().take_while(|x| x.0 >= order[0].1).count().max(1));
    while limit > 0 && i < order.len() {
        if kept.len() >= limit && order[i].0 < kept[limit - 1] {
            break;
        }
        let part = &order[i..(i + step).min(order.len())];
        for &(_, _, ord) in part {
            let seg = s.segment_reader(ord as u32);
            let ff = seg.fast_fields();
            let time = ff.i64("started_at").unwrap();
            let ids = ff.str(id).unwrap().map(|c| c.ords().clone());
            let ids2 = id2.and_then(|f| ff.str(f).unwrap()).map(|c| c.ords().clone());
            let mut heap: BinaryHeap<Reverse<(i64, u64, u64, DocId)>> = BinaryHeap::new();
            let mut seen = 0u64;
            weight
                .for_each_no_score(seg, &mut |docs| {
                    seen += docs.len() as u64;
                    for &doc in docs {
                        let rank = time.first(doc).unwrap_or(0);
                        // Most documents lose on the time alone: their ids are not read.
                        let full = heap.len() >= limit;
                        if full && heap.peek().is_some_and(|worst| rank < worst.0 .0) {
                            continue;
                        }
                        let o1 = ids.as_ref().map_or(0, |c| c.first(doc).unwrap_or(0));
                        let o2 = ids2.as_ref().map_or(0, |c| c.first(doc).unwrap_or(0));
                        let key = (rank, !o1, !o2, doc);
                        if !full {
                            heap.push(Reverse(key));
                        } else if key > heap.peek().unwrap().0 {
                            heap.pop();
                            heap.push(Reverse(key));
                        }
                    }
                })
                .unwrap();
            n += seen;
            kept.extend(heap.iter().map(|x| x.0 .0));
            cands.extend(heap.into_iter().map(|Reverse((t, a, b, doc))| (t, a, b, ord, doc)));
        }
        kept.sort_unstable_by(|a, b| b.cmp(a));
        kept.truncate(limit);
        (i, step) = (i + part.len(), step * 2);
    }
    if count {
        for ord in order[i..].iter().map(|x| x.2).chain(no_rows) {
            n += weight.count(s.segment_reader(ord as u32)).unwrap() as u64;
        }
    }
    // Everything better than the time at the cut is in. Ties at the cut are decided by the id strings.
    cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    if cands.len() > limit {
        let cut = cands[limit - 1].0;
        cands.retain(|c| c.0 >= cut);
    }
    let mut hits: Vec<(i64, String, String)> = cands
        .into_iter()
        .map(|(t, a, b, ord, _)| {
            let ff = s.segment_reader(ord as u32).fast_fields();
            let (mut x, mut y) = (String::new(), String::new());
            if let Some(c) = ff.str(id).unwrap() {
                c.ord_to_str(!a, &mut x).unwrap();
            }
            if let Some(c) = id2.and_then(|f| ff.str(f).unwrap()) {
                c.ord_to_str(!b, &mut y).unwrap();
            }
            (t, x, y)
        })
        .collect();
    hits.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| (&a.1, &a.2).cmp(&(&b.1, &b.2))));
    hits.truncate(limit);
    (if count { n } else { 0 }, hits, i)
}

/// The trace numbers of the documents that match, as bits (`DistinctNum` of the store).
fn trace_numbers(s: &Searcher, q: &dyn Query) -> Vec<u64> {
    let weight = q.weight(EnableScoring::disabled_from_searcher(s)).unwrap();
    let mut words: Vec<u64> = Vec::new();
    for seg in s.segment_readers() {
        let col = seg.fast_fields().u64("trace_num").unwrap();
        let mut last = u64::MAX;
        weight
            .for_each_no_score(seg, &mut |docs| {
                for &doc in docs {
                    if let Some(n) = col.first(doc).filter(|n| *n != last) {
                        last = n;
                        let at = (n >> 6) as usize;
                        if at >= words.len() {
                            words.resize(at + 1, 0);
                        }
                        words[at] |= 1 << (n & 63);
                    }
                }
            })
            .unwrap();
    }
    words
}

/// The trace documents whose number is in the set (`InNumSet` of the store: a pass over the column).
#[derive(Clone, Debug)]
struct InSet(Arc<Vec<u64>>);

impl Query for InSet {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for InSet {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let col = seg.fast_fields().u64("trace_num")?;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        for doc in 0..seg.max_doc() {
            if col.first(doc).is_some_and(|n| self.0.get((n >> 6) as usize).is_some_and(|w| w & 1 << (n & 63) != 0)) {
                docs.insert(doc);
            }
        }
        Ok(Box::new(ConstScorer::new(tantivy::query::BitSetDocSet::from(docs), boost)))
    }
    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("trace number in set", 1.0))
    }
}

/// The count and the 50 newest of the traces that have a document that matches `q`.
fn newest_traces(s: &Searcher, traces: &Searcher, q: &dyn Query) -> (u64, Vec<String>) {
    let set = InSet(Arc::new(trace_numbers(s, q)));
    let (n, hits, _) = newest(traces, &set, "trace_id", None, 51, true);
    (n, hits.into_iter().take(50).map(|h| h.1).collect())
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

/// One cold run and `runs` warm runs of `f`; `f` gives true when its answer is right. (cold ms, median warm ms, right).
fn timed(runs: usize, mut f: impl FnMut() -> bool) -> (f64, f64, bool) {
    let t = Instant::now();
    let mut ok = f();
    let cold = ms(t);
    let mut warm: Vec<f64> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            ok &= f();
            ms(t)
        })
        .collect();
    warm.sort_by(|a, b| a.total_cmp(b));
    (cold, warm[warm.len() / 2], ok)
}

pub fn main(args: &[String]) {
    let usage = "pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window] [words] [filter] [only=<part of a group name>] [max=<needles>] [search=1d|1e] [split [rows]]";
    let [work, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let (mut runs, mut mode, mut only, mut max, mut split, mut search, mut with_rows) = (7usize, Mode::NEW, String::new(), usize::MAX, false, "1d".to_string(), false);
    for a in &args[2..] {
        match a.split_once('=').unwrap_or((a, "")) {
            ("runs", v) => runs = v.parse().unwrap(),
            ("join", v) => mode.join = match v { "auto" => Join::Auto, "piece" => Join::Piece, "scan" => Join::Scan, "trace" => Join::Trace, _ => panic!("join={v}") },
            ("scan-over", v) => mode.scan_over = v.parse().unwrap(),
            ("no-window", _) => mode.window = false,
            ("words", _) => mode.words = true,
            ("filter", _) => mode.prefilter = true,
            ("only", v) => only = v.to_string(),
            ("max", v) => max = v.parse().unwrap(),
            ("split", _) => split = true,
            ("rows", _) => with_rows = true,
            ("search", v) => search = v.to_string(),
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    let work = Path::new(&work);
    let side = Side::load(work);
    assert!(side.words || !(mode.words || mode.prefilter), "`words` and `filter` need indexes built with `words`");
    if side.stay {
        mode = Mode { window: mode.window, ..match search.as_str() { "1d" => Mode::STAY, "1e" => Mode::E, _ => panic!("search={search}: 1d or 1e") } };
    }
    assert!(side.stay || search == "1d", "search=1e needs indexes built with `stay`");
    let (schema, f) = index::schema(side.run_bits, side.words, side.stay, side.stitch);
    let (pieces, today) = (Idx::open(&work.join("pieces"), &schema, side.stay), Idx::open(&work.join("today"), &schema, false));
    let traces = Index::open_in_dir(work.join("traces")).unwrap().reader().unwrap().searcher();
    let (ps, ts) = (&pieces.searcher, &today.searcher);
    let ctx = join::Ctx::new(ps, &f);
    let ids = |hits: Vec<(i64, String, String)>| -> Vec<String> { hits.into_iter().take(50).map(|h| h.1).collect() };
    if split {
        return split_main(&side, &f, &ctx, ps, ts, mode, runs, &only, max, &out, with_rows);
    }

    const OPS: [&str; 4] = ["count", "spans", "traces", "traces_short_way"];
    let mut rows = Vec::new();
    let mut failed = 0u64;
    // group -> for each op: (needles, sum of medians today, with pieces, the ratio of each needle)
    let mut groups: BTreeMap<String, [(u64, f64, f64, Vec<f64>); 4]> = BTreeMap::new();
    let mut done = 0;
    for (needle, want) in side.needles.iter().zip(&side.want) {
        // A long phrase is the bad case of step 1 (a pair of queries for each border place): a group of its own.
        let long = needle.one_phrase() && needle.parts[0].len >= 10;
        if !only.is_empty() && !want.group.contains(&only) || done >= max {
            continue;
        }
        done += 1;
        let (tq, pq) = (|| join::today_query(&f, needle), || join::pieces_query(&ctx, needle, mode, None));
        let n = want.spans.len() as u64;
        let mut ops: Vec<(&str, (f64, f64, bool), (f64, f64, bool))> = vec![
            ("count", timed(runs, || ts.search(&*tq(), &Count).unwrap() as u64 == n), timed(runs, || ps.search(&*pq(), &Count).unwrap() as u64 == n)),
            (
                "spans",
                timed(runs, || ids(newest(ts, &*tq(), "span_id", Some("trace_id"), 51, false).1) == want.newest_spans),
                timed(runs, || ids(newest(ps, &*pq(), "span_id", Some("trace_id"), 51, false).1) == want.newest_spans),
            ),
        ];
        let right = (want.traces, want.newest_traces.clone());
        let today_traces = timed(runs, || newest_traces(ts, &traces, &*tq()) == right);
        ops.push(("traces", today_traces, timed(runs, || newest_traces(ps, &traces, &*pq()) == right)));
        if join::pieces_trace_query(&f, needle).is_some() {
            ops.push(("traces_short_way", today_traces, timed(runs, || newest_traces(ps, &traces, &*join::pieces_trace_query(&f, needle).unwrap()) == right)));
        }
        // Not timed: what the list of spans read, counted (segments of the list, of step 1, of step 2).
        let stats = Arc::new(Mutex::new(Work::default()));
        let visited = newest(ps, &*join::pieces_query(&ctx, needle, mode, Some(&stats)), "span_id", Some("trace_id"), 51, false).2;
        let (visited_today, w) = (newest(ts, &*tq(), "span_id", Some("trace_id"), 51, false).2, *stats.lock().unwrap());
        let mut row = json!({
            "needle": shown(side.hide, &needle.why, &needle.text), "kind": needle.kind, "why": needle.why, "group": want.group, "phrase_of_10_positions_or_more": long,
            "spans": n, "traces": want.traces,
            "the_list_of_spans_counted": {"segments": ps.segment_readers().len(), "segments_read_for_the_list_today": visited_today, "segments_read_for_the_list_with_pieces": visited,
                "segments_read_by_step_1": w.step1_segments, "segments_read_by_step_2": w.step2_segments, "steps_with_pieces": w.steps()},
        });
        for (op, t, p) in ops {
            let ok = t.2 && p.2;
            failed += !ok as u64;
            row[op] = json!({"today_cold_ms": t.0, "today_ms": t.1, "pieces_cold_ms": p.0, "pieces_ms": p.1, "pieces_per_today": if t.1 > 0.0 { json!((p.1 / t.1 * 100.0).round() / 100.0) } else { Value::Null }, "answers_right": ok});
            let k = OPS.iter().position(|o| *o == op).unwrap();
            for group in [Some(want.group.clone()), long.then(|| "phrase: 10 positions or more (the bad case of step 1)".to_string())].into_iter().flatten() {
                let g = &mut groups.entry(group).or_default()[k];
                (g.0, g.1, g.2) = (g.0 + 1, g.1 + t.1, g.2 + p.1);
                if t.1 > 0.0 {
                    g.3.push(p.1 / t.1);
                }
            }
        }
        rows.push(row);
        if done % 25 == 0 {
            eprintln!("  {done} needles");
        }
    }
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let by_group: serde_json::Map<String, Value> = groups
        .into_iter()
        .map(|(group, ops)| {
            let v: serde_json::Map<String, Value> = OPS
                .iter()
                .zip(ops)
                .filter(|(_, g)| g.0 > 0)
                .map(|(op, (n, t, p, mut each))| {
                    each.sort_by(|a, b| a.total_cmp(b));
                    (op.to_string(), json!({"needles": n, "today_ms_sum": r2(t * 10.0) / 10.0, "pieces_ms_sum": r2(p * 10.0) / 10.0, "pieces_per_today_of_the_sums": if t > 0.0 { json!(r2(p / t)) } else { Value::Null },
                        "pieces_per_today_median_of_a_needle": each.get(each.len() / 2).map(|r| r2(*r)), "pieces_per_today_worst_needle": each.last().map(|r| r2(*r))}))
                })
                .collect();
            (group, Value::Object(v))
        })
        .collect();
    println!("\n{}: pieces / today, median of the warm runs (sum over the needles of a group; median and worst needle)", side.data);
    for (group, v) in &by_group {
        for (op, x) in v.as_object().unwrap() {
            println!("  {:58} {:17} {:>4} needles   today {:>10} ms   pieces {:>10} ms   x{:<7} median x{:<7} worst x{}", group, op, x["needles"], x["today_ms_sum"], x["pieces_ms_sum"], x["pieces_per_today_of_the_sums"], x["pieces_per_today_median_of_a_needle"], x["pieces_per_today_worst_needle"]);
        }
    }
    let report = json!({
        "what": "magpie-bench pieces-time (bench/magpie/src/pieces/time.rs): the needles of `magpie-bench pieces` on its two indexes, with a clock. today: the queries of today on the control index. pieces: `PieceJoin` next to the queries of the inline texts, on the pieces index. count: a search with Count. spans: the 50 newest spans, no count (a copy of the store's list code: segments from the newest on, with its early stop). traces: the trace number of each span that matches, then the count and the 50 newest of those traces from a small index of one document for each trace. traces_short_way: with pieces, for one word: the traces of the pieces that match, no step 2. One cold run (the first of the process for that query), then the warm runs; `_ms` is the median of the warm runs. One thread. Every answer of every run is compared with the scan of the raw texts.",
        "limits": "One machine. The bench's indexes, not a store: no write log, no deletes, 2 to 19 segments, segments that all overlap in time on these data sets (so a list reads every segment, today and with pieces). The cold run is the first run of that query in the process; the files can be in the page cache.",
        "data": side.data, "work_dir": work.display().to_string(),
        "settings": {"warm_runs": runs, "search": if !side.stay { "pieces as documents (steps 1b, 1c)" } else if mode.e { "1e" } else { "1d" }, "stitch_positions_on_each_side_of_a_seam": side.stitch, "mode": format!("{mode:?}"), "words_fields_in_the_index": side.words, "repeat_share_of_the_index": side.repeat, "new_pieces_stay_on_their_span": side.stay, "segments_pieces": ps.segment_readers().len(), "segments_today": ts.segment_readers().len(), "docs_pieces": ps.num_docs(), "docs_today": ts.num_docs(), "traces": traces.num_docs()},
        "needles": rows.len(), "runs_with_a_wrong_answer": failed,
        "by_group": by_group,
        "rows": rows,
    });
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    if failed > 0 {
        eprintln!("FAIL: {failed} timed queries gave a wrong answer");
        std::process::exit(1);
    }
}

/// `split`: where the time of a phrase goes. Not a result: a tool for the direction of the work, and its clocks
/// are inside the search (they cost time themselves). For each needle that is one phrase, the count of its spans:
///   today      the query of today on the control
///   plain      on the pieces index, the plain phrase query on `input` and `output` alone (no pointer search)
///   pointers   on the pieces index, the pointer search alone (`PieceJoin`), and inside it the clocks `join::CLOCKS`
///   full       on the pieces index, the whole query
/// The median of `runs` warm runs each; the clocks are the mean of the runs. Sums by kind of needle on stdout, one
/// row for each needle in the file (the needle of a real data set as a hash).
#[allow(clippy::too_many_arguments)]
fn split_main(side: &Side, f: &index::F, ctx: &Arc<join::Ctx>, ps: &Searcher, ts: &Searcher, mode: Mode, runs: usize, only: &str, max: usize, out: &str, with_rows: bool) {
    use tantivy::query::BooleanQuery;
    let mode = Mode { clock: true, ..mode };
    #[derive(Default)]
    struct G {
        n: u64,
        ms: [f64; 4],
        ns: [u64; 6],
        w: Work,
    }
    let mut groups: BTreeMap<String, G> = BTreeMap::new();
    let names = if mode.e { super::one::CLOCKS } else { join::CLOCKS };
    let (mut rows, mut failed, mut done, mut answers) = (Vec::new(), 0u64, 0usize, 0u64);
    for (needle, want) in side.needles.iter().zip(&side.want) {
        if !needle.one_phrase() || !only.is_empty() && !want.group.contains(only) || done >= max {
            continue;
        }
        done += 1;
        let part = &needle.parts[0];
        let n = want.spans.len() as u64;
        let plain = || -> Box<dyn Query> { Box::new(BooleanQuery::union(vec![join::text_query(f.input, part), join::text_query(f.output, part)])) };
        let stats = Arc::new(Mutex::new(Work::default()));
        let today = timed(runs, || ts.search(&*join::today_query(f, needle), &Count).unwrap() as u64 == n);
        let pl = timed(runs, || ps.search(&*plain(), &Count).unwrap() as u64 <= n);
        let po = timed(runs, || ps.search(&*join::pointer_query(ctx, part, mode, if mode.e { None } else { Some(&stats) }), &Count).unwrap() as u64 <= n);
        let full = timed(runs, || ps.search(&*join::pieces_query(ctx, needle, mode, if mode.e { Some(&stats) } else { None }), &Count).unwrap() as u64 == n);
        let w = *stats.lock().unwrap();
        let per = (runs + 1) as u64;
        failed += !(today.2 && pl.2 && po.2 && full.2) as u64;
        let g = groups.entry(want.group.clone()).or_default();
        g.n += 1;
        for (k, t) in [today.1, pl.1, po.1, full.1].into_iter().enumerate() {
            g.ms[k] += t;
        }
        (0..6).for_each(|k| g.ns[k] += w.ns[k] / per);
        let mut one = w;
        for x in one.all() {
            *x /= per;
        }
        g.w.add(&one);
        answers += n;
        rows.push(json!({"needle": shown(true, &needle.why, &needle.text), "group": want.group, "words": part.words.len(), "len": part.len, "spans": n,
            "today_ms": today.1, "plain_ms": pl.1, "pointers_ms": po.1, "full_ms": full.1, "right": today.2 && pl.2 && po.2 && full.2,
            "clocks_ms": names.iter().zip(w.ns).map(|(k, v)| (k.to_string(), json!((v / per) as f64 / 1e6))).collect::<serde_json::Map<String, Value>>(), "work": one.json(true)}));
    }
    println!("\n{}: the count of a phrase, ms summed over the needles of a kind (busy machine: for direction only)", side.data);
    println!("  {:92} {:>3} {:>9} {:>9} {:>9} {:>9} {:>7} | {} | candidates, tested, traces", "kind", "n", "today", "plain", if mode.e { "pass" } else { "pointers" }, "full", "full/t", names.join(" "));
    let mut by = serde_json::Map::new();
    for (k, g) in &groups {
        let clocks: Vec<String> = g.ns.iter().map(|v| format!("{:.2}", *v as f64 / 1e6)).collect();
        println!("  {:92} {:>3} {:>9.3} {:>9.3} {:>9.3} {:>9.3} {:>7.2} | {} | {} {} {}", k, g.n, g.ms[0], g.ms[1], g.ms[2], g.ms[3], g.ms[3] / g.ms[0].max(1e-9), clocks.join(" "), g.w.filter_spans, g.w.spans_tested, g.w.traces);
        by.insert(k.clone(), json!({"needles": g.n, "today_ms": g.ms[0], "plain_ms": g.ms[1], "pointers_ms": g.ms[2], "full_ms": g.ms[3],
            "clocks_ms": names.iter().zip(g.ns).map(|(k, v)| (k.to_string(), json!(v as f64 / 1e6))).collect::<serde_json::Map<String, Value>>(), "work": g.w.json(true)}));
    }
    let mut report = json!({"what": "magpie-bench pieces-time ... split (bench/magpie/src/pieces/time.rs): where the time of a phrase goes. For each needle that is one phrase, the COUNT of its spans, the median of the warm runs, in ms summed over the needles of a kind: `today_ms` (the query of today on the control index), `plain_ms` (on the pieces index: Tantivy's plain phrase query on `input` and `output` alone), `pointers_ms` (search=1d: the pointer search `PieceJoin` alone; search=1e: the pass alone, with no candidate tested and no piece list read), `full_ms` (the whole query on the pieces index). `clocks_ms`: clocks inside the search, the mean of the runs (1d: the clocks are of the pointer search alone; 1e: of the whole query). `work`: the counted work of the same query, for one run. NOT a timed result: the clocks are inside the search, and the machine was NOT quiet (other programs were running). For the direction of the work only.",
        "data": side.data, "search": if mode.e { "1e" } else { "1d" }, "stitch_positions_on_each_side_of_a_seam": side.stitch, "mode": format!("{mode:?}"), "warm_runs": runs, "needles": rows.len(), "spans_in_all_answers": answers,
        "needle_runs_with_a_wrong_count": failed, "by_group": by});
    if with_rows {
        report["rows"] = json!(rows);
    }
    fs::write(out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    if failed > 0 {
        eprintln!("FAIL: {failed} needles with a wrong answer");
        std::process::exit(1);
    }
}
