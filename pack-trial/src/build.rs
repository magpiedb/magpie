//! Makes one layout: which traces are packed, the facts store, the two columns, the packs, and the size of everything.
use crate::runs::{Runs, Source};
use crate::util::*;
use crate::write::{SHAPE, Shape};
use magpiedb::{Options, Span, Store};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tantivy::TantivyDocument;
use tantivy::schema::{Document, FAST, Schema};

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Plan { pub packs: Vec<Vec<usize>>, pub stay: Vec<usize>, pub over: usize }
/// The newest `hot` percent of the traces stay live, and every trace over a limit. The others go to packs in the order of
/// their start, each whole; a pack is closed when it has `target` bytes of new text (0: one pack for all).
pub fn plan(runs: &Runs, target: u64, hot: u64) -> Plan {
    let mut at = 0;
    let traces: Vec<std::ops::Range<usize>> = runs.runs.chunk_by(|a, b| (a.epoch, &a.trace) == (b.epoch, &b.trace)).map(|t| { at += t.len(); at - t.len()..at }).collect();
    let old = traces.len() - (traces.len() as u64 * hot).div_ceil(100) as usize;
    let mut p = Plan { packs: vec![], stay: vec![], over: 0 };
    let (mut size, mut rows, mut epoch) = (0, 0, None);
    for (i, t) in traces.into_iter().enumerate() {
        let of = &runs.runs[t.clone()];
        let over = crate::runs::over(of);
        if i >= old || over { p.over += (i < old) as usize; p.stay.extend(t); continue }
        let n: usize = of.iter().map(|r| r.lines.len()).sum();
        if epoch != Some(of[0].epoch) || (target > 0 && size >= target) || rows + n > crate::format::MAX_PACK_ROWS { p.packs.push(vec![]); (size, rows, epoch) = (0, 0, Some(of[0].epoch)) }
        size += of.iter().map(crate::runs::Run::new_bytes).sum::<u64>();
        rows += n;
        p.packs.last_mut().expect("just made").extend(t);
    }
    p
}

type Key = (String, String, i64);
/// The stored fields of a document of the span index, but for the trace number that the writer adds.
fn stored(d: &TantivyDocument, schema: &Schema) -> Value {
    let mut v: Value = serde_json::from_str(&d.to_json(schema)).expect("JSON");
    v.as_object_mut().unwrap().retain(|k, _| k != "trace_num" && schema.get_field(k).is_ok_and(|f| schema.get_field_entry(f).is_stored()));
    v
}
/// The document that the writer makes of a span (span.rs `settle_cost`: a missing total is the sum of its parts).
fn document(mut s: Span, docs: &magpiedb::internals::SpanDocs, schema: &Schema) -> Res<Value> {
    if s.cost.is_none() && (s.input_cost.is_some() || s.output_cost.is_some()) {
        let nanos = |c: Option<f64>| c.map_or(0, |c| (c * 1e9).round() as u64);
        s.cost = Some((nanos(s.input_cost) + nanos(s.output_cost)) as f64 / 1e9);
    }
    Ok(stored(&docs.doc(s)?, schema))
}

/// The two columns as files: an index with the segments and the documents of the facts store, and `pk_pack`, `pk_row`
/// and nothing else. Its bytes are the bytes that the columns take. (`of`: which segment it goes with, one number.)
/// `replaced`: spans that were written again after the rows were packed.
fn references(dir: &str, runs: &Runs, packs: &[Vec<usize>], replaced: &[Span]) -> Res<u64> {
    let src = Source::open(&runs.source)?;
    let lines: Vec<(u64, u64, (u64, u32))> = packs.iter().enumerate().flat_map(|(p, l)| l.iter().flat_map(|r| runs.runs[*r].lines.iter()).enumerate().map(move |(row, l)| (p as u64, row as u64, *l))).collect();
    let keys = par(lines.len(), THREADS, |i| src.at(lines[i].2).map(|s| (s.trace_id, s.span_id, s.started_at)));
    let mut rows: HashMap<Key, Vec<usize>> = HashMap::with_capacity(lines.len());
    for (i, k) in keys.into_iter().enumerate() { rows.entry(k?).or_default().push(i) }
    let index = magpiedb::internals::open_index(format!("{dir}/facts"))?;
    let (s, schema) = (magpiedb::internals::searcher(&index)?, index.schema());
    let docs = magpiedb::internals::SpanDocs::new(&schema)?;
    // With copies outside the packs the ids do not say which copy a document is: its facts do.
    let twice = !runs.live.is_empty() || !replaced.is_empty() || runs.runs.iter().any(|r| r.epoch > 0);
    // Of a newer copy the facts alone: the engine keeps a text in several ways (whole, in pieces, a preview).
    let no_text = |mut v: Value| { v.as_object_mut().unwrap().retain(|k, _| k != "input" && k != "output" && !k.starts_with("pv_") && !k.starts_with("r_")); v };
    let newer: HashMap<(String, String), Value> = replaced.iter().map(|s| Ok(((s.trace_id.clone(), s.span_id.clone()), no_text(document(s.clone(), &docs, &schema)?)))).collect::<Res<_>>()?;
    let mut b = Schema::builder();
    let f = [b.add_u64_field("pk_pack", FAST), b.add_u64_field("pk_row", FAST), b.add_u64_field("of", FAST)];
    std::fs::create_dir_all(format!("{dir}/refs"))?;
    let refs = tantivy::Index::create_in_dir(format!("{dir}/refs"), b.build())?;
    let mut w = refs.writer_with_num_threads::<TantivyDocument>(1, 100 << 20)?;
    w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
    let (mut linked, mut alive, mut again) = (vec![false; lines.len()], HashSet::new(), HashSet::new());
    // The rows of a key with several copies that wait for their document, with what the document must hold.
    let mut copies: HashMap<Key, Vec<(usize, Value)>> = HashMap::new();
    for (i, seg) in s.segment_readers().iter().enumerate() {
        let ff = seg.fast_fields();
        let col = |n: &str| -> Res<Vec<String>> {
            let c = ff.str(n)?.ok_or("a column is missing")?;
            let mut all = vec![];
            let ords: Vec<u64> = (0..c.num_terms() as u64).collect();
            c.dictionary().sorted_ords_to_term_cb(&ords, |b| all.push(String::from_utf8_lossy(b).into_owned()))?;
            Ok((0..seg.max_doc()).map(|d| all[c.ords().first(d).unwrap_or(0) as usize].clone()).collect())
        };
        let (trace, span, start) = (col("trace_id")?, col("span_id")?, ff.i64("started_at")?);
        let store = seg.get_store_reader(1)?;
        for (doc, (t, id)) in trace.into_iter().zip(span).enumerate() {
            let doc = doc as u32;
            let dead = seg.alive_bitset().is_some_and(|a| a.is_deleted(doc));
            let key = (t, id, start.first(doc).unwrap_or(0));
            if !dead && !alive.contains(&key.0) { alive.insert(key.0.clone()); }
            let have = || -> Res<Value> { Ok(stored(&store.get::<TantivyDocument>(doc)?, &schema)) };
            let id = (key.0.clone(), key.1.clone());
            if !dead && let Some(n) = newer.get(&id) && *n == no_text(have()?) { again.insert(id); }
            let mut row = None;
            if let Some(l) = rows.get_mut(&key).filter(|_| !dead) {
                // The document in the row's own words: `.` where the text is packed. A live copy has its text.
                if !copies.contains_key(&key) && (l.len() > 1 || twice) { // one row and no copy outside the packs: the common case asks nothing
                    let made = l.iter().map(|r| -> Res<_> {
                        let mut s = src.at(lines[*r].2)?;
                        for t in [&mut s.input, &mut s.output] { if !t.is_empty() { *t = ".".into() } }
                        Ok((*r, document(s, &docs, &schema)?))
                    }).collect::<Res<Vec<_>>>()?;
                    copies.insert(key.clone(), made);
                }
                match copies.get_mut(&key) {
                    None => row = l.pop(),
                    Some(c) => { let have = have()?; if let Some(k) = c.iter().position(|x| x.1 == have) { row = Some(c.remove(k).0) } }
                }
            }
            let mut d = TantivyDocument::default();
            d.add_u64(f[2], i as u64);
            if let Some(r) = row { d.add_u64(f[0], lines[r].0); d.add_u64(f[1], lines[r].1); if std::mem::replace(&mut linked[r], true) { return bad("two documents take one row") } }
            w.add_document(d)?;
        }
        w.commit()?;
    }
    w.wait_merging_threads()?;
    // A row with no document is right only when its trace was deleted, or when a newer copy of its span is there: every
    // other one would be a lost answer. And with a newer copy no old one has a document.
    for (r, l) in lines.iter().enumerate() {
        if linked[r] && newer.is_empty() { continue }
        let s = src.at(l.2)?;
        let gone = !alive.contains(&s.trace_id) || again.contains(&(s.trace_id, s.span_id));
        if gone == linked[r] { return bad(format!("row {} of pack {} {}", l.1, l.0, if gone { "was replaced or deleted, and has a document" } else { "has no document, its trace lives, and its span has no newer copy" })) }
    }
    let mut size = 0;
    for e in std::fs::read_dir(format!("{dir}/refs"))? { let e = e?; if e.path().extension().is_some_and(|x| x == "fast") { size += e.metadata()?.len() } }
    Ok(size)
}

/// a: lists 2 to 8 with runs and one number; b: no list but the words; c: lists 2 to 8 with rows for the common keys.
fn shape(kind: &str) -> Res<Shape> {
    Ok(match kind { "a" => Shape { rows: false, ..SHAPE }, "b" => Shape { depth: 1, ..SHAPE }, "c" => SHAPE, _ => return bad("a kind is a, b or c") })
}
pub fn copy(from: &str, to: &str) -> Res<()> {
    if std::process::Command::new("cp").args(["-c", "-R", from, to]).status()?.success() { Ok(()) } else { bad("cp failed") }
}
pub fn replaced(dir: &str) -> Res<Vec<Span>> {
    let Ok(b) = std::fs::read(format!("{dir}/replaced.ndjson")) else { return Ok(vec![]) };
    b.split(|c| *c == b'\n').filter(|l| !l.is_empty()).map(|l| Ok(serde_json::from_slice(l)?)).collect()
}
pub fn upsert(s: &Store, l: &[Span]) -> Res<()> { if !l.is_empty() { s.upsert(l.to_vec())?; s.commit()?; } Ok(()) }

/// The same data set after some spans were written again: 1 in 200 of the source, with other token numbers and the same
/// text, another output, or a longer output. The runs are the ones of before.
pub fn replace(dir: &str, new: &str) -> Res<()> {
    std::fs::create_dir_all(new)?;
    for f in ["runs.bin", "runs.json", "live"] { copy(&format!("{dir}/{f}"), &format!("{new}/{f}"))? }
    let runs = Runs::read(dir)?;
    let src = Source::open(&runs.source)?;
    let r = &mut crate::synth::Rng(7);
    let (mut seen, mut list, mut other) = (HashSet::new(), vec![], String::from("no text of before"));
    for l in runs.runs.iter().flat_map(|r| &r.lines) {
        if !r.one_in(200) { continue }
        let mut s = src.at(*l)?;
        if !seen.insert((s.trace_id.clone(), s.span_id.clone())) { continue }
        let mine = s.output.clone();
        match r.below(3) { 0 => {} 1 => s.output = other, _ => s.output += " written again" }
        other = mine;
        s.input_tokens += 100; // never equal to an old copy, so it is never taken for the document of a row
        list.push(s);
    }
    let mut out = vec![];
    for s in &list { serde_json::to_writer(&mut out, s)?; out.push(b'\n') }
    std::fs::write(format!("{new}/replaced.ndjson"), out)?;
    let o = crate::stores::options(false);
    let s = Store::open(format!("{new}/live"), o.clone())?;
    upsert(&s, &list)?;
    s.close()?;
    crate::stores::settle(&format!("{new}/live"), o)?;
    println!("{}", json!({"spans_written_again": list.len()}));
    Ok(())
}

/// `how`: "like" (the facts store and the columns of the layout `of`, whose plan is the same) or "cluster" (the store
/// sorts its rows by trace and has 4 threads that write segments).
pub fn make(dir: &str, name: &str, target: u64, hot: u64, kind: &str, how: Option<&str>, of: Option<&str>) -> Res<()> {
    let runs = Runs::read(dir)?;
    let plan = plan(&runs, target, hot);
    let to = format!("{dir}/{name}");
    let _ = std::fs::remove_dir_all(&to); // an earlier make of this layout
    std::fs::create_dir_all(&to)?;
    let columns = if let (Some("like"), Some(of)) = (how, of) {
        let j: Value = serde_json::from_reader(std::fs::File::open(format!("{dir}/{of}/sizes.json"))?)?;
        if (j["target_new_text"].as_u64(), j["live_percent"].as_u64()) != (Some(target), Some(hot)) { return bad("the other layout has another plan") }
        for f in ["facts", "refs"] { copy(&format!("{dir}/{of}/{f}"), &format!("{to}/{f}"))? }
        j["two_columns"].as_u64().ok_or("sizes.json has no such number")?
    } else {
        let cluster = how == Some("cluster");
        let again = replaced(dir)?;
        facts(&to, &runs, &plan, |ro| Options { cluster_by_trace: cluster, indexing_threads: if cluster { 4 } else { 1 }, ..crate::stores::options(ro) }, &again, |_| Ok(()))?
    };
    let made = packs(dir, &to, &runs, &plan, shape(kind)?)?;
    let (b, live) = (crate::stores::bytes(&format!("{to}/facts"))?, crate::stores::bytes(&format!("{dir}/live"))?);
    let (raw, packs) = (runs.raw as f64, made.iter().map(|m| m.bytes).sum::<u64>());
    // The summaries and their previews of 200 characters do not change when a run is packed: the real index of the
    // live store counts, not the one of the facts store, whose previews are ".".
    let total = packs + b.0 + columns + live.1;
    let j = json!({"layout": name, "kind": kind, "target_new_text": target, "live_percent": hot, "raw": runs.raw, "total": total, "ratio": raw / total as f64, "live_store_total": live.0 + live.1, "live_store_ratio": raw / (live.0 + live.1) as f64,
        "packs_bytes": packs, "facts_span_index": b.0, "two_columns": columns, "summaries_with_previews": live.1, "summaries_without": b.1,
        "detail": {"packs": made.iter().map(|m| json!({"runs": m.runs, "rows": m.rows, "new_text": m.new_text, "bytes": m.bytes, "parts": m.parts})).collect::<Vec<_>>(), "live_runs": plan.stay.len(), "traces_over_a_limit": plan.over, "facts_kinds": b.2}});
    std::fs::write(format!("{to}/sizes.json"), serde_json::to_string(&j)?)?;
    std::fs::write(format!("results/0c-sizes-{}-{name}.json", std::path::Path::new(dir).file_name().unwrap().to_string_lossy()), serde_json::to_string_pretty(&j)?)?;
    println!("{}", json!({"layout": name, "kind": kind, "packs": made.len(), "total": total, "ratio": raw / total as f64}));
    Ok(())
}
/// The facts store and the two columns of a layout. `then`: what else happens to the store before the columns are made
/// (a delete, in a made-up store).
pub fn facts(to: &str, runs: &Runs, plan: &Plan, o: impl Fn(bool) -> Options, again: &[Span], then: impl FnOnce(&Store) -> Res<()>) -> Res<u64> {
    let dir = format!("{to}/facts");
    crate::stores::facts(runs, &plan.packs.concat(), &plan.stay, &dir, &o)?;
    let s = Store::open(&dir, o(false))?;
    then(&s)?;
    upsert(&s, again)?;
    s.close()?;
    crate::stores::settle(&dir, o(false))?;
    references(to, runs, &plan.packs, again)
}
pub fn packs(dir: &str, to: &str, runs: &Runs, plan: &Plan, shape: Shape) -> Res<Vec<crate::write::Made>> {
    plan.packs.iter().enumerate().map(|(i, l)| crate::write::write(&format!("{to}/{i}.pack"), dir, runs, l, i as u64, 1, shape)).collect()
}

/// Packs close at the limit of rows, and no trace is in two packs (`gate0 unit`).
pub fn rows_of_a_pack() {
    let run = |t: usize, n: usize| crate::runs::Run { trace: t.to_string(), epoch: 0, at: 0, head: 0, tails: 1, outs: 0, whole: 1, largest: 1, first: t as i64, last: t as i64, special: 0, lines: vec![(0, 0); n] };
    let runs = Runs { source: String::new(), raw: 0, rows: 0, runs: (0..300).flat_map(|t| [run(t, 8192), run(t, 1 + t)]).collect(), live: vec![] };
    let p = plan(&runs, 0, 0);
    assert!(p.packs.len() > 4 && p.stay.is_empty());
    assert_eq!(p.packs.concat(), (0..600).collect::<Vec<_>>());
    for l in &p.packs { assert!(l.iter().map(|i| runs.runs[*i].lines.len()).sum::<usize>() <= crate::format::MAX_PACK_ROWS && l[0] % 2 == 0 && l.len() % 2 == 0) }
}
