// `magpie-bench pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window]
//                           [words] [filter] [only=<part of a group name>] [max=<needles>]`
// `words` (W) and `filter` (the first filter of a phrase) need indexes built with `words` (step 1c, join.rs).
// R is not a switch here: it is in the indexes (`pieces ... repeat=<share>`).
// Step 1d is not a switch either: on indexes built with `stay` the search is `Mode::STAY` (join.rs, stay.rs).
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
    let usage = "pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window] [words] [filter] [only=<part of a group name>] [max=<needles>]";
    let [work, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let (mut runs, mut mode, mut only, mut max) = (7usize, Mode::NEW, String::new(), usize::MAX);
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
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    let work = Path::new(&work);
    let side = Side::load(work);
    assert!(side.words || !(mode.words || mode.prefilter), "`words` and `filter` need indexes built with `words`");
    if side.stay {
        mode = Mode { window: mode.window, ..Mode::STAY };
    }
    let (schema, f) = index::schema(side.run_bits, side.words, side.stay);
    let (pieces, today) = (Idx::open(&work.join("pieces"), &schema, side.stay), Idx::open(&work.join("today"), &schema, false));
    let traces = Index::open_in_dir(work.join("traces")).unwrap().reader().unwrap().searcher();
    let (ps, ts) = (&pieces.searcher, &today.searcher);
    let ctx = join::Ctx::new(ps, &f);
    let ids = |hits: Vec<(i64, String, String)>| -> Vec<String> { hits.into_iter().take(50).map(|h| h.1).collect() };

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
        "settings": {"warm_runs": runs, "mode": format!("{mode:?}"), "words_fields_in_the_index": side.words, "repeat_share_of_the_index": side.repeat, "new_pieces_stay_on_their_span": side.stay, "segments_pieces": ps.segment_readers().len(), "segments_today": ts.segment_readers().len(), "docs_pieces": ps.num_docs(), "docs_today": ts.num_docs(), "traces": traces.num_docs()},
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
