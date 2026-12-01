// `magpie-bench pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window]
//                           [words] [filter] [only=<part of a group name>] [max=<needles>]`
// `words` (W) and `filter` (the first filter of a phrase) need indexes built with `words` (step 1c, join.rs).
// R is not a switch here: it is in the indexes (`pieces ... repeat=<share>`).
// Step 1d is not a switch either: on indexes built with `stay` the search is `Mode::STAY` (join.rs, stay.rs).
// `search=1e`: on indexes built with `stay`, the phrase search of step 1e (one.rs) in place of that of step 1d.
// `search=1f`: the same, and one word and letters inside a word by the two queries of step 1f (join.rs, `Word`,
// `Inside`). On an index built with `first-seams`, the phrase search of both is the one of step 1f (the slots).
// `no-rows`: the result file has the sums of each group only. `busy`: the file says that it is not a timed result.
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
    let usage = "pieces-time <work dir> <out.json> [runs=7] [join=auto|piece|scan|trace] [scan-over=3] [no-window] [words] [filter] [only=<part of a group name>] [max=<needles>] [search=1d|1e|1f] [no-rows] [busy] [split [rows]]";
    let [work, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let (mut runs, mut mode, mut only, mut max, mut split, mut search, mut with_rows, mut no_rows, mut busy) = (7usize, Mode::NEW, String::new(), usize::MAX, false, "1d".to_string(), false, false, false);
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
            ("no-rows", _) => no_rows = true,
            ("busy", _) => busy = true,
            ("search", v) => search = v.to_string(),
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    let work = Path::new(&work);
    let side = Side::load(work);
    assert!(side.words || !(mode.words || mode.prefilter), "`words` and `filter` need indexes built with `words`");
    if side.stay {
        mode = Mode { window: mode.window, ..match search.as_str() { "1d" => Mode::STAY, "1e" => Mode::E, "1f" => Mode::F, _ => panic!("search={search}: 1d, 1e or 1f") } };
    }
    assert!(side.stay || search == "1d", "search=1e and search=1f need indexes built with `stay`");
    let (schema, mut f) = index::schema(side.run_bits, side.words, side.stay, side.stitch);
    f.seam_first = side.seam_first;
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
        "timed_result": if busy { json!("NO: a busy machine (other programs were running). For the direction of the work only.") } else { json!("yes, if the machine was quiet and on AC power (AGENTS.md, rule 2)") },
        "data": side.data, "work_dir": work.display().to_string(),
        "settings": {"warm_runs": runs, "search": if !side.stay { "pieces as documents (steps 1b, 1c)" } else if mode.f { "1f" } else if mode.e { "1e" } else { "1d" }, "stitch_positions_on_each_side_of_a_seam": side.stitch, "a_stitch_only_for_the_first_seam_of_two_pieces": side.seam_first, "mode": format!("{mode:?}"), "words_fields_in_the_index": side.words, "repeat_share_of_the_index": side.repeat, "new_pieces_stay_on_their_span": side.stay, "segments_pieces": ps.segment_readers().len(), "segments_today": ts.segment_readers().len(), "docs_pieces": ps.num_docs(), "docs_today": ts.num_docs(), "traces": traces.num_docs()},
        "needles": rows.len(), "runs_with_a_wrong_answer": failed,
        "by_group": by_group,
        // `no-rows`: only the sums of each group (a result file of step 1f has no row for each needle).
        "rows": if no_rows { Value::Null } else { json!(rows) },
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

/// `pieces-words <work dir> <out.json> [runs=7]`: step 1f, part B. Two kinds of search that step 1e left slower
/// than today, each with the way of step 1d / 1e and with the way of step 1f, on the indexes that a run of
/// `pieces ... stay keep` left. NOT a timed result when the machine is busy: the file says so in `what`.
///   one word           the count and the 50 newest spans: today; the union of the four lists (steps 1d, 1e);
///                      `join::Word` (step 1f). And the cause of the slow count: in how many segments today's
///                      list of a text field is as long as the segment (Tantivy then answers "all documents"
///                      and reads no list), and in how many the two lists of the pieces index sum to it.
///   letters in a word  the count: today (2 regex queries); 4 regex queries (steps 1d, 1e); `join::Inside`
///                      (step 1f); `join::Inside` on the control (how its walk compares with Tantivy's regex);
///                      and the walk of the word lists alone, with no list read.
/// Every answer of every run is compared with the scan. Sums for each kind of needle: no needle is written.
pub fn words_main(args: &[String]) {
    let usage = "pieces-words <work dir> <out.json> [runs=7] [busy]";
    let [work, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let (mut runs, mut busy) = (7usize, false);
    for a in &args[2..] {
        match a.split_once('=').unwrap_or((a, "")) {
            ("runs", v) => runs = v.parse().unwrap(),
            ("busy", _) => busy = true,
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    let work = Path::new(&work);
    let side = Side::load(work);
    assert!(side.stay, "pieces-words needs indexes built with `stay`");
    let (schema, mut f) = index::schema(side.run_bits, side.words, side.stay, side.stitch);
    f.seam_first = side.seam_first;
    let (pieces, today) = (Idx::open(&work.join("pieces"), &schema, true), Idx::open(&work.join("today"), &schema, false));
    let (ps, ts) = (&pieces.searcher, &today.searcher);
    let ctx = join::Ctx::new(ps, &f);
    let ids = |hits: Vec<(i64, String, String)>| -> Vec<String> { hits.into_iter().take(50).map(|h| h.1).collect() };
    let pairs = [(f.input, f.w_in.unwrap()), (f.output, f.w_out.unwrap())];
    let none_today: Arc<Vec<[Vec<Box<[u8]>>; 2]>> = Arc::new(ts.segment_readers().iter().map(|_| Default::default()).collect());
    // [today, the way of steps 1d and 1e, the way of step 1f] in ms, summed over the needles of a group.
    #[derive(Default)]
    struct Word {
        needles: u64,
        spans: u64,
        count: [f64; 3],
        list: [f64; 3],
        /// Needles for which, in EVERY segment, a list of today is as long as the segment; and the same from the
        /// sums of the two lists of the pieces index.
        all_today: u64,
        all_pieces: u64,
        /// Needles that are in one text field only in every segment (the count is the sum of two lengths).
        one_field: u64,
    }
    let mut words: BTreeMap<String, Word> = BTreeMap::new();
    #[derive(Default)]
    struct Letters {
        needles: u64,
        spans: u64,
        /// today (2 regex), pieces with 4 regex, pieces with `Inside`, today with `Inside`
        count: [f64; 4],
        /// The walk alone of the word lists of: input + output of the control; the four fields of the pieces
        /// index; input + output of the pieces index.
        walk: [f64; 3],
        words_walked: [u64; 3],
        words_with_the_letters: [u64; 3],
    }
    let mut letters = Letters::default();
    let mut failed = 0u64;
    let df = |s: &Searcher, o: usize, field, word: &str| s.segment_reader(o as u32).inverted_index(field).unwrap().doc_freq(&tantivy::Term::from_field_text(field, word)).unwrap();
    for (needle, want) in side.needles.iter().zip(&side.want) {
        let n = want.spans.len() as u64;
        let q = |mode: Mode| join::pieces_query(&ctx, needle, mode, None);
        if needle.kind == "word" {
            let w = words.entry(want.group.clone()).or_default();
            (w.needles, w.spans) = (w.needles + 1, w.spans + n);
            let word = &needle.parts[0].words[0].1;
            let runs_of: [(f64, f64, bool); 6] = [
                timed(runs, || ts.search(&*join::today_query(&f, needle), &Count).unwrap() as u64 == n),
                timed(runs, || ps.search(&*q(Mode::E), &Count).unwrap() as u64 == n),
                timed(runs, || ps.search(&*q(Mode::F), &Count).unwrap() as u64 == n),
                timed(runs, || ids(newest(ts, &*join::today_query(&f, needle), "span_id", Some("trace_id"), 51, false).1) == want.newest_spans),
                timed(runs, || ids(newest(ps, &*q(Mode::E), "span_id", Some("trace_id"), 51, false).1) == want.newest_spans),
                timed(runs, || ids(newest(ps, &*q(Mode::F), "span_id", Some("trace_id"), 51, false).1) == want.newest_spans),
            ];
            failed += runs_of.iter().filter(|r| !r.2).count() as u64;
            (0..3).for_each(|k| (w.count[k], w.list[k]) = (w.count[k] + runs_of[k].1, w.list[k] + runs_of[k + 3].1));
            let segs_t = ts.segment_readers().len();
            let segs_p = ps.segment_readers().len();
            w.all_today += (n > 0 && (0..segs_t).all(|o| pairs.iter().any(|(own, _)| df(ts, o, *own, word) == ts.segment_reader(o as u32).max_doc()))) as u64;
            w.all_pieces += (n > 0 && (0..segs_p).all(|o| pairs.iter().any(|(own, wf)| df(ps, o, *own, word) + df(ps, o, *wf, word) == ps.segment_reader(o as u32).max_doc()))) as u64;
            w.one_field += (n > 0 && (0..segs_p).all(|o| pairs.iter().any(|(own, wf)| df(ps, o, *own, word) + df(ps, o, *wf, word) == 0))) as u64;
        } else if needle.kind == "contains" {
            (letters.needles, letters.spans) = (letters.needles + 1, letters.spans + n);
            let part = &needle.parts[0];
            let inside_today = || join::Inside { letters: part.words[0].1.clone(), fields: pairs, w_only: none_today.clone() };
            let runs_of = [
                timed(runs, || ts.search(&*join::today_query(&f, needle), &Count).unwrap() as u64 == n),
                timed(runs, || ps.search(&*q(Mode::E), &Count).unwrap() as u64 == n),
                timed(runs, || ps.search(&*q(Mode::F), &Count).unwrap() as u64 == n),
                timed(runs, || ts.search(&inside_today(), &Count).unwrap() as u64 == n),
            ];
            failed += runs_of.iter().filter(|r| !r.2).count() as u64;
            (0..4).for_each(|k| letters.count[k] += runs_of[k].1);
            // The walk alone: every word of the word lists, tested for the letters; no list is read.
            let bytes = part.words[0].1.as_bytes();
            let walk = |s: &Searcher, fields: &[tantivy::schema::Field]| -> (u64, u64) {
                let (mut walked, mut with) = (0, 0);
                for r in s.segment_readers() {
                    for field in fields {
                        let inv = r.inverted_index(*field).unwrap();
                        let mut st = inv.terms().stream().unwrap();
                        while st.advance() {
                            walked += 1;
                            with += st.key().windows(bytes.len()).any(|x| x == bytes) as u64;
                        }
                    }
                }
                (walked, with)
            };
            for (k, (s, fields)) in [(ts, vec![f.input, f.output]), (ps, vec![f.input, f.output, pairs[0].1, pairs[1].1]), (ps, vec![f.input, f.output])].into_iter().enumerate() {
                let mut got = (0, 0);
                letters.walk[k] += timed(runs, || { got = walk(s, &fields); true }).1;
                (letters.words_walked[k], letters.words_with_the_letters[k]) = (letters.words_walked[k] + got.0, letters.words_with_the_letters[k] + got.1);
            }
        }
    }
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    let ratio = |a: f64, b: f64| if b > 0.0 { json!((a / b * 100.0).round() / 100.0) } else { Value::Null };
    let one_word: serde_json::Map<String, Value> = words.iter().map(|(group, w)| (group.clone(), json!({
        "needles": w.needles, "spans_in_the_answers": w.spans,
        "count_ms_sum": {"today": r3(w.count[0]), "four_lists_as_steps_1d_and_1e": r3(w.count[1]), "step_1f": r3(w.count[2]), "four_lists_per_today": ratio(w.count[1], w.count[0]), "step_1f_per_today": ratio(w.count[2], w.count[0])},
        "newest_50_spans_ms_sum": {"today": r3(w.list[0]), "four_lists_as_steps_1d_and_1e": r3(w.list[1]), "step_1f": r3(w.list[2]), "four_lists_per_today": ratio(w.list[1], w.list[0]), "step_1f_per_today": ratio(w.list[2], w.list[0])},
        "needles_for_which_a_list_of_today_is_as_long_as_the_segment_in_every_segment": w.all_today,
        "needles_for_which_the_two_lists_of_a_text_field_sum_to_the_segment_in_every_segment": w.all_pieces,
        "needles_that_are_in_one_text_field_only_in_every_segment": w.one_field,
    }))).collect();
    let w_only: usize = ctx.w_only.iter().flatten().map(Vec::len).sum();
    let w_words: usize = ps.segment_readers().iter().map(|r| pairs.iter().map(|(_, w)| r.inverted_index(*w).unwrap().terms().num_terms()).sum::<usize>()).sum();
    let report = json!({
        "what": "magpie-bench pieces-words (bench/magpie/src/pieces/time.rs, `words_main`): ANU-72 step 1f, part B. One word: the count and the 50 newest spans, today (control index), with the union of the four lists (the query of steps 1d and 1e), and with `join::Word` (step 1f: the lengths of the lists say when every span of a segment has the word, and when the count is a sum). Letters inside a word: the count, today (2 regex queries), with 4 regex queries (steps 1d and 1e), with `join::Inside` (step 1f: one walk of the word list of each text field, a look-up in the words field for each word with the letters, and the words that only the words field of a segment has from a list made at open), and `join::Inside` on the control (its walk is a stream of every word with a test of the letters; Tantivy's regex query walks with an automaton). `walk_alone_ms_sum`: every word of the word lists tested for the letters, no list read. Each time is the median of the warm runs of one needle, in ms, summed over the needles of a kind. One thread. Every answer of every run is compared with the scan of the raw texts.",
        "timed_result": if busy { json!("NO: a busy machine (other programs were running). For the direction of the work only.") } else { json!("yes, if the machine was quiet and on AC power (AGENTS.md, rule 2)") },
        "data": side.data, "warm_runs": runs, "stitch_positions_on_each_side_of_a_seam": side.stitch, "a_stitch_only_for_the_first_seam_of_two_pieces": side.seam_first,
        "segments_pieces": ps.segment_readers().len(), "segments_today": ts.segment_readers().len(), "spans": ps.num_docs(),
        "runs_with_a_wrong_answer": failed,
        "one_word": one_word,
        "letters_inside_a_word": {
            "needles": letters.needles, "spans_in_the_answers": letters.spans,
            "count_ms_sum": {"today": r3(letters.count[0]), "four_regex_queries_as_steps_1d_and_1e": r3(letters.count[1]), "step_1f": r3(letters.count[2]), "step_1f_on_the_control": r3(letters.count[3]),
                "four_regex_queries_per_today": ratio(letters.count[1], letters.count[0]), "step_1f_per_today": ratio(letters.count[2], letters.count[0]), "step_1f_on_the_control_per_today": ratio(letters.count[3], letters.count[0])},
            "walk_alone_ms_sum": {"input_and_output_of_the_control": r3(letters.walk[0]), "the_four_fields_of_the_pieces_index": r3(letters.walk[1]), "input_and_output_of_the_pieces_index": r3(letters.walk[2])},
            "words_walked": {"input_and_output_of_the_control": letters.words_walked[0], "the_four_fields_of_the_pieces_index": letters.words_walked[1], "input_and_output_of_the_pieces_index": letters.words_walked[2]},
            "words_with_the_letters": {"input_and_output_of_the_control": letters.words_with_the_letters[0], "the_four_fields_of_the_pieces_index": letters.words_with_the_letters[1], "input_and_output_of_the_pieces_index": letters.words_with_the_letters[2]},
            "words_of_the_words_fields_of_all_segments": w_words, "of_which_only_the_words_field_of_their_segment_has": w_only,
            "bytes_of_the_list_of_those_words_that_a_reader_keeps": ctx.w_only.iter().flatten().flatten().map(|x| x.len()).sum::<usize>(),
        },
    });
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    println!("\n{}: one word and letters inside a word, ms summed over the needles of a kind{}", side.data, if busy { " (busy machine: NOT a timed result)" } else { "" });
    for (group, v) in report["one_word"].as_object().unwrap() {
        println!("  {:36} {:>3}  count: today {:>9} four lists {:>9} 1f {:>9} | list: today {:>9} four lists {:>9} 1f {:>9} | all today {} pieces {} one field {}", group, v["needles"], v["count_ms_sum"]["today"], v["count_ms_sum"]["four_lists_as_steps_1d_and_1e"], v["count_ms_sum"]["step_1f"],
            v["newest_50_spans_ms_sum"]["today"], v["newest_50_spans_ms_sum"]["four_lists_as_steps_1d_and_1e"], v["newest_50_spans_ms_sum"]["step_1f"],
            v["needles_for_which_a_list_of_today_is_as_long_as_the_segment_in_every_segment"], v["needles_for_which_the_two_lists_of_a_text_field_sum_to_the_segment_in_every_segment"], v["needles_that_are_in_one_text_field_only_in_every_segment"]);
    }
    let l = &report["letters_inside_a_word"];
    println!("  letters inside a word {:>3}  count: {}", l["needles"], l["count_ms_sum"]);
    println!("    walk alone: {}   words walked: {}   w-only words: {} of {}", l["walk_alone_ms_sum"], l["words_walked"], w_only, w_words);
    if failed > 0 {
        eprintln!("FAIL: {failed} runs gave a wrong answer");
        std::process::exit(1);
    }
}
