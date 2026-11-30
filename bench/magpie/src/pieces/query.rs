// The counted queries of `magpie-bench pieces`: each needle on the control index with the queries of today, and on
// the pieces index with `PieceJoin` (join.rs) in each of its ways (`CONFIGS`). Every answer is compared with the
// scan of the raw texts; the work is counted with one rule for both indexes (the top of join.rs). No times.
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tantivy::collector::DocSetCollector;
use tantivy::query::Query;
use tantivy::SegmentOrdinal;

use super::index::{self, Idx, Seg};
use super::join::{self, Join, Mode, Work};
use super::{shown, Side, NONE};

/// The ways of the search that are counted, each on the same index and the same needles.
pub const CONFIGS: [(&str, &str, Mode); 8] = [
    ("step1", "ANU-72 step 1 as it was counted: one trace list for pieces and spans, two column values for each piece, a pair of queries for each border place, step 2 by trace with every recipe read whole", Mode::STEP1),
    ("a", "step 1 with change (a) alone: the trace term of spans in a field of its own, so step 2 reads spans only", Mode { one_trace_list: false, ..Mode::STEP1 }),
    ("b", "step 1 with change (b) alone: the border of a phrase from its rarest word", Mode { anchor: true, ..Mode::STEP1 }),
    ("a+b", "(a) and (b)", Mode { one_trace_list: false, anchor: true, ..Mode::STEP1 }),
    ("trace", "(a), (b), and a recipe test that stops at the first value that decides it", Mode { join: Join::Trace, two_columns: true, window: false, ..Mode::NEW }),
    ("piece", "(b); step 1 reads one column value for each piece (its number); step 2 by piece: the list `piece -> spans` (r_piece) of each piece that matches", Mode { join: Join::Piece, window: false, ..Mode::NEW }),
    ("scan", "as `piece`, but step 2 by scan: every span of each segment, its recipe tested until a value decides", Mode { join: Join::Scan, window: false, ..Mode::NEW }),
    ("new", "the proposal: step 2 by piece, or by scan when the lists of the pieces that match would be longer than 3 values for each span; step 1 only in the segments that overlap in time", Mode::NEW),
];

fn ratio(a: u64, b: u64) -> Value {
    if b == 0 {
        Value::Null
    } else {
        let r = a as f64 / b as f64;
        json!(if r >= 10.0 { (r * 10.0).round() / 10.0 } else { (r * 1000.0).round() / 1000.0 })
    }
}

/// The spans (their numbers in the file, sorted) that a query finds.
fn seqs(idx: &Idx, segs: &[Seg], q: &dyn Query) -> Vec<u32> {
    let mut v: Vec<u32> = idx.searcher.search(q, &DocSetCollector).unwrap().into_iter().map(|a| segs[a.segment_ord as usize].seq[a.doc_id as usize]).collect();
    assert!(v.iter().all(|s| *s != NONE), "a text query found a piece");
    v.sort_unstable();
    let n = v.len();
    v.dedup();
    assert!(v.len() == n, "a query gave a span twice");
    v
}

#[derive(Default)]
struct Kind {
    needles: u64,
    today: Work,
    /// For each config: the work, and the ratio of steps of each needle.
    configs: Vec<(Work, Vec<f64>)>,
    /// A query for traces (`anySpan` with one word): steps today, with pieces through the spans, with pieces the
    /// short way. Only for the needles of one word.
    traces: [u64; 3],
}

pub fn run(work: &Path) -> Value {
    let side = Side::load(work);
    let (schema, f) = index::schema(side.run_bits);
    let (pieces, today) = (Idx::open(&work.join("pieces"), &schema), Idx::open(&work.join("today"), &schema));
    let (psegs, tsegs) = (pieces.segs(&side.by_id), today.segs(&side.by_id));
    let all = |idx: &Idx| -> Vec<SegmentOrdinal> { (0..idx.searcher.segment_readers().len() as SegmentOrdinal).collect() };
    let (all_p, all_t) = (all(&pieces), all(&today));
    let ctx = join::Ctx::new(&pieces.searcher, &f);
    let mut rows = Vec::new();
    let mut differences = Vec::new();
    let (mut wrong_p, mut wrong_t) = (0u64, 0u64);
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    let mut scans = 0u64;
    for (i, needle) in side.needles.iter().enumerate() {
        let want = &side.want[i];
        let text = shown(side.hide, &needle.why, &needle.text);
        let mut diff = |got: &[u32], which: String| -> bool {
            if got == &want.spans[..] {
                return true;
            }
            let (g, w): (HashSet<u32>, HashSet<u32>) = (got.iter().copied().collect(), want.spans.iter().copied().collect());
            let first = |a: &HashSet<u32>, b: &HashSet<u32>| -> Vec<u32> {
                let mut v: Vec<u32> = a.difference(b).copied().collect();
                v.sort_unstable();
                v.truncate(20);
                v
            };
            if differences.len() < 200 {
                differences.push(json!({"index": which, "needle": text, "kind": needle.kind, "why": needle.why, "want": want.spans.len(), "got": got.len(),
                    "spans_not_found": w.difference(&g).count(), "spans_too_many": g.difference(&w).count(),
                    "first_lines_of_the_file_not_found": first(&w, &g), "first_lines_of_the_file_too_many": first(&g, &w)}));
            }
            false
        };
        // Today.
        let mut wt = Work::default();
        for part in &needle.parts {
            for field in [f.input, f.output] {
                join::count_text(&today.searcher, &all_t, field, part, &mut wt);
            }
        }
        let today_ok = diff(&seqs(&today, &tsegs, &*join::today_query(&f, needle)), "today".into());
        wrong_t += !today_ok as u64;
        // With pieces. The texts that stay on the span cost the same in every config.
        let mut inline = Work::default();
        for part in &needle.parts {
            for field in [f.input, f.output] {
                join::count_text(&pieces.searcher, &all_p, field, part, &mut inline);
            }
        }
        let kind = kinds.entry(want.group.clone()).or_default();
        kind.configs.resize_with(CONFIGS.len(), Default::default);
        kind.needles += 1;
        kind.today.add(&wt);
        let (mut steps, mut lookups, mut right, mut full) = (serde_json::Map::new(), serde_json::Map::new(), serde_json::Map::new(), serde_json::Map::new());
        let mut new = Work::default();
        for (ci, (name, _, mode)) in CONFIGS.iter().enumerate() {
            let stats = Arc::new(Mutex::new(Work::default()));
            let got = seqs(&pieces, &psegs, &*join::pieces_query(&ctx, needle, *mode, Some(&stats)));
            let mut w = *stats.lock().unwrap();
            w.add(&inline);
            let ok = diff(&got, format!("pieces, {name}"));
            wrong_p += !ok as u64;
            kind.configs[ci].0.add(&w);
            if wt.steps() > 0 {
                kind.configs[ci].1.push(w.steps() as f64 / wt.steps() as f64);
            }
            steps.insert(name.to_string(), json!(w.steps()));
            lookups.insert(name.to_string(), json!(w.lookups));
            right.insert(name.to_string(), json!(ok));
            if ["step1", "a+b", "piece", "new"].contains(name) {
                full.insert(name.to_string(), w.json(true));
            }
            if *name == "new" {
                (new, scans) = (w, scans + (w.scan_entries > 0) as u64);
            }
        }
        let mut row = json!({
            "needle": text, "kind": needle.kind, "why": needle.why, "group": want.group,
            "parts": needle.parts.iter().map(|x| json!({"words": x.words.len(), "positions": x.len})).collect::<Vec<_>>(),
            "spans": want.spans.len(), "share_of_spans": (want.spans.len() as f64 / side.spans as f64 * 1e5).round() / 1e5,
            "answer_today_is_right": today_ok, "answer_with_pieces_is_right": right,
            "work_today": wt.json(false), "steps_with_pieces": steps, "word_list_lookups_with_pieces": lookups, "work_with_pieces": full,
            "steps_ratio": ratio(new.steps(), wt.steps()),
        });
        if needle.one_phrase() {
            row["spans_by_fewest_borders_a_match_crosses"] = json!({"0": want.span_cross[0], "1": want.span_cross[1], "2_or_more": want.span_cross[2]});
            row["matches_by_borders_crossed"] = json!({"0": want.match_cross[0], "1": want.match_cross[1], "2_or_more": want.match_cross[2]});
        }
        if needle.parts.len() == 1 && needle.parts[0].words.len() == 1 {
            // A trace query reads the trace number of each span that matches. The short way with pieces: the trace
            // number of each piece that matches (counted in step 1) and of each span that matches inline.
            let n = want.spans.len() as u64;
            let t = [wt.steps() + n, new.steps() + n, new.steps() - new.step2() + inline.entries];
            row["steps_of_a_trace_query"] = json!({"today": t[0], "with_pieces_through_the_spans": t[1], "with_pieces_the_short_way": t[2]});
            (0..3).for_each(|k| kind.traces[k] += t[k]);
        }
        rows.push(row);
        if (i + 1) % 50 == 0 {
            eprintln!("  {} needles", i + 1);
        }
    }

    // The benchmark's checks, with the numbers of truth.json (not for full-history: its inputs are other texts).
    let mut bench = serde_json::Map::new();
    let dir = Path::new(&side.file).parent().unwrap();
    let read = |name: &str| fs::read(dir.join(name)).ok().map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let strs = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() };
    if !side.full {
        let find = |why: &str| side.needles.iter().position(|n| n.why == why);
        let mut check = |q: &str, tr: &Value, count_key: &str, list_key: Option<&str>| {
            let Some(i) = find(q) else { return };
            let want = &side.want[i];
            let count_ok = tr[count_key].as_u64() == Some(want.spans.len() as u64);
            let list_ok = side.retimed || list_key.is_none_or(|k| strs(&tr[k]) == want.newest_spans);
            let found = rows[i]["answer_with_pieces_is_right"].as_object().unwrap().values().all(|x| x == true);
            bench.insert(q.into(), json!({"ok": count_ok && list_ok && found, "needle": shown(side.hide, q, &side.needles[i].text), "want_spans": tr[count_key], "spans_of_the_scan": want.spans.len(), "every_config_gives_the_spans_of_the_scan": found, "newest_50_equal": list_key.map(|_| list_ok)}));
        };
        if let Some(tr) = read("truth.json") {
            for (q, count_key, list_key) in [("Q1", "q1_rare_spans", None), ("Q2", "q2_common_spans", Some("q2_newest50")), ("Q3", "q3_phrase_spans", None)] {
                check(q, &tr, count_key, list_key);
            }
        }
        if let Some(tr) = read("truth-extra.json") {
            check("Q12", &tr, "q12_spans", Some("q12_newest50"));
        }
    }

    let by_kind: serde_json::Map<String, Value> = kinds
        .into_iter()
        .map(|(kind, k)| {
            let configs: serde_json::Map<String, Value> = CONFIGS
                .iter()
                .zip(k.configs)
                .map(|((name, _, _), (w, mut each))| {
                    each.sort_by(|a, b| a.total_cmp(b));
                    let median = each.get(each.len() / 2).map(|r| (r * 1000.0).round() / 1000.0);
                    let mut v = json!({"steps": w.steps(), "steps_ratio": ratio(w.steps(), k.today.steps()), "median_steps_ratio_of_a_needle": median, "word_list_lookups": w.lookups,
                        "steps_if_sorted_runs": w.steps() - w.recipe_values + w.sorted_sim, "steps_of_a_count_with_list_lengths": w.steps() - w.count_skips, "work": w.json(true)});
                    if !["a", "b", "a+b"].contains(name) {
                        v.as_object_mut().unwrap().remove("steps_if_sorted_runs");
                    }
                    (name.to_string(), v)
                })
                .collect();
            let mut v = json!({"needles": k.needles, "today": k.today.json(false), "configs": configs});
            if k.traces[0] > 0 {
                v["trace_query"] = json!({"steps_today": k.traces[0], "steps_with_pieces_through_the_spans": k.traces[1], "steps_with_pieces_the_short_way": k.traces[2],
                    "ratio_through_the_spans": ratio(k.traces[1], k.traces[0]), "ratio_the_short_way": ratio(k.traces[2], k.traces[0])});
            }
            (kind, v)
        })
        .collect();
    let one_phrase: Vec<usize> = (0..side.needles.len()).filter(|i| side.needles[*i].one_phrase()).collect();
    let total = |f: &dyn Fn(&super::Want) -> u64| one_phrase.iter().map(|i| f(&side.want[*i])).sum::<u64>();
    json!({
        "what": "Each needle run on both indexes: on the control with the queries of today, on the pieces index with the query `PieceJoin` (bench/magpie/src/pieces/join.rs) next to the queries of the texts that stay on the span, once for each config. The truth of each needle is a scan of every raw text with the store's analyzer (bench/magpie/src/pieces.rs, `Truth`). An answer is right when its set of spans is the set of the scan. `steps` = list entries + positions + words of word lists walked + piece column values + trace list entries + piece list entries + scan list entries and trace numbers + recipe values. A look-up of a word in a word list is not a step: it is counted apart (`word_list_lookups`). `steps_if_sorted_runs` is not built: it is what the recipe tests would read if a span also kept its pieces as sorted runs. `steps_of_a_count_with_list_lengths`: a count does not read the list of a piece that is the only one of its trace that matches (not right when a span also has the word in an inline text). No times.",
        "data": side.data,
        "documents_in_the_pieces_index": pieces.searcher.num_docs(),
        "segments": {"pieces": all_p.len(), "today": all_t.len()},
        "configs": CONFIGS.iter().map(|(name, what, mode)| json!({"name": name, "what": what, "mode": format!("{mode:?}")})).collect::<Vec<_>>(),
        "needles_where_new_scans": scans,
        "answers": {
            "needles": side.needles.len(), "configs": CONFIGS.len(),
            "needle_runs_with_a_wrong_answer": wrong_p + wrong_t,
            "needle_runs_with_a_wrong_answer_with_pieces": wrong_p, "needles_with_a_wrong_answer_today": wrong_t,
            "spans_in_all_answers": side.want.iter().map(|w| w.spans.len() as u64).sum::<u64>(),
            "phrases": {
                "needles": one_phrase.len(),
                "needles_with_a_match_over_a_border": one_phrase.iter().filter(|i| side.want[**i].match_cross[1] + side.want[**i].match_cross[2] > 0).count(),
                "needles_with_a_match_over_two_borders_or_more": one_phrase.iter().filter(|i| side.want[**i].match_cross[2] > 0).count(),
                "spans_found_inside_a_piece_or_inline": total(&|w| w.span_cross[0]),
                "spans_found_only_over_one_border": total(&|w| w.span_cross[1]),
                "spans_found_only_over_two_borders_or_more": total(&|w| w.span_cross[2]),
                "matches_over_one_border": total(&|w| w.match_cross[1]),
                "matches_over_two_borders_or_more": total(&|w| w.match_cross[2]),
            },
            "differences": differences,
        },
        "benchmark": bench,
        "work_by_kind": by_kind,
        "needles": rows,
    })
}

/// A short table on stdout.
pub fn table(q: &Value) {
    let a = &q["answers"];
    println!("  answers: {} needles x {} configs, wrong with pieces: {}, wrong today: {}", a["needles"], a["configs"], a["needle_runs_with_a_wrong_answer_with_pieces"], a["needles_with_a_wrong_answer_today"]);
    println!("  steps with pieces / steps today, by kind of needle and config (look-ups of `new` / today in brackets):");
    println!("    {:46} {:>4} {}", "", "n", CONFIGS.iter().map(|c| format!("{:>8}", c.0)).collect::<String>());
    for (kind, v) in q["work_by_kind"].as_object().unwrap() {
        let cells: String = CONFIGS.iter().map(|c| format!("{:>8}", v["configs"][c.0]["steps_ratio"].as_f64().map_or("n/a".into(), |r| format!("{r:.2}")))).collect();
        println!("    {:46} {:>4} {}   [{} / {}]", kind, v["needles"], cells, v["configs"]["new"]["word_list_lookups"], v["today"]["word_list_lookups"]);
    }
}
