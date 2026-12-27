//! The checks: every row of the packs is its source, all lists are what the whole texts say, and every question has the
//! answer of the live store: the count, all the ids in order, page by page, and the total of the traces on every page.
use crate::build::Plan;
use crate::facts::split;
use crate::questions::Question;
use crate::read::{Known, Pack};
use crate::runs::{Runs, Source};
use crate::search::{After, Snap};
use crate::util::*;
use magpiedb::{SearchQuery, Store, TraceQuery};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Both sides have the same number of spans and of traces; both refuse the question by their own rules; or only the
/// live store refuses it, for the number of words that a piece of a word stands for (the packs have no such limit).
pub enum Same { Answer(u64, u64), Refused, WordLimit }

fn listed(q: &Question) -> TraceQuery { TraceQuery { filter: q.traces.clone(), any_span: vec![q.any_span.clone()], ..Default::default() } }

/// Asks both sides one question. An error says how they differ (numbers and places, never text).
pub fn compare(snap: &Snap, live: &Store, q: &Question, limits: [usize; 2], pages: usize) -> Res<Same> {
    let f = &q.filter;
    // The rules of the pack side alone, with no store behind them.
    let mine = split(f)?.0.iter().map(crate::rules::parse).find_map(Result::err).map(|e| e.to_string());
    let count = match (live.count(f), &mine) {
        (Err(magpiedb::Error::InvalidQuery(e)), None) if e.contains("different words") => return Ok(Same::WordLimit),
        (Err(magpiedb::Error::InvalidQuery(_)), Some(_)) => return if snap.count(f).is_err() { Ok(Same::Refused) } else { bad("a refused question has an answer") },
        (Err(e), None) => return bad(format!("only the live store refuses it ({} bytes of reason)", e.to_string().len())),
        (Ok(_), Some(e)) => return bad(format!("only the packs refuse it: {e}")),
        (Err(e), _) => return Err(e.into()),
        (Ok(n), None) => n,
    };
    let got = snap.count(f)?;
    if count != got { return bad(format!("the count is {got}, live {count}")) }
    let (mut cursor, mut after, mut n) = (None, None::<After>, 0);
    for page in 0..pages {
        let l = live.search_query(&SearchQuery { filter: f.clone(), limit: limits[0], cursor, ..Default::default() })?;
        let a: Vec<_> = l.spans.into_iter().map(|s| (s.started_at, s.span_id, s.trace_id)).collect();
        let b = snap.newest(f, limits[0], after.as_ref())?;
        if a != b { return bad(format!("page {page} of the spans (limit {}) differs at {:?}, {} rows and live {}", limits[0], a.iter().zip(&b).position(|(a, b)| a != b), b.len(), a.len())) }
        n += a.len();
        cursor = l.next_cursor;
        let Some(z) = b.last() else { break };
        let same = b.iter().rev().take_while(|x| *x == z).count();
        // Copies with one key can be more than a page: the place counts those of the pages before too.
        let before = after.filter(|a| same == b.len() && (a.time, &a.id, &a.id2) == (z.0, &z.1, &z.2)).map_or(0, |a| a.n);
        after = Some(After { time: z.0, id: z.1.clone(), id2: z.2.clone(), n: same + before });
        if cursor.is_none() {
            if !snap.newest(f, limits[0], after.as_ref())?.is_empty() { return bad("spans after the last page") }
            if n as u64 != count { return bad(format!("all pages have {n} spans, the count is {count}")) }
            break
        }
    }
    let (mut cursor, mut after, mut n, mut total) = (None, None::<After>, 0, 0);
    for page in 0..pages {
        let l = live.find_traces(&TraceQuery { limit: limits[1], cursor, ..listed(q) })?;
        let a: Vec<_> = l.traces.into_iter().map(|t| (t.started_at, t.trace_id)).collect();
        let (t, b) = snap.traces(&q.traces, &q.any_span, limits[1], after.as_ref())?;
        if t != l.count { return bad(format!("the total of the traces is {t}, live {} (page {page})", l.count)) }
        if a != b { return bad(format!("page {page} of the traces (limit {}) differs at {:?}, {} and live {}", limits[1], a.iter().zip(&b).position(|(a, b)| a != b), b.len(), a.len())) }
        (n, total, cursor) = (n + a.len() as u64, t, l.next_cursor);
        let Some(z) = b.last() else { break };
        after = Some(After { time: z.0, id: z.1.clone(), id2: String::new(), n: 1 });
        if cursor.is_none() {
            if n != total { return bad(format!("all pages have {n} traces, the total is {total}")) }
            break
        }
    }
    Ok(Same::Answer(count, total))
}

/// Every row of every pack is its line of the source, byte by byte; the document that it names has its ids and its
/// numbers of tokens (two copies with one id differ in facts); a row of a popular block has the text of the block; and
/// the times of a frame are those of its rows. A row that is purged (its line is (0, 0)) has no text and no document.
pub fn rebuild(runs: &Runs, plan: &Plan, snap: &Snap) -> Res<u64> {
    let src = Source::open(&runs.source)?;
    let mut all = 0;
    if snap.packs.iter().any(|x| x.pack.popular.iter().any(|b| b.2.empty())) { return bad("a popular block that no row has") }
    if plan.packs.len() != snap.packs.len() { return bad("another number of packs") }
    for (k, (ids, x)) in plan.packs.iter().zip(&snap.packs).enumerate() {
        let p = &x.pack;
        if p.runs() != ids.len() { return bad(format!("pack {k} has another number of runs")) }
        let done = par(p.frames.len(), THREADS, |i| p.frame(i, |parsed| -> Res<u64> {
            let (mut n, mut times) = (0, (i64::MAX, i64::MIN));
            for (r, run) in (p.frames[i].first_run as usize..).zip(&parsed.runs) {
                let lines = &runs.runs[ids[r]].lines;
                if lines.len() != run.layout.rows.len() { return bad(format!("run {r} of pack {k} has another number of rows")) }
                for (j, l) in lines.iter().enumerate() {
                    let (out, row) = (run.layout.rows[j].out, p.run_rows(r).start + j);
                    if l.1 == 0 {
                        if !run.layout.input(j, run.tails).is_empty() || out.0 != out.1 || snap.hit(k, row as u32)?.is_some() || p.popular.iter().any(|x| x.2.has(row)) { return bad(format!("row {j} of run {r} of pack {k} was purged, and there is something of it")) }
                        continue;
                    }
                    let s = src.at(*l)?;
                    times = (times.0.min(s.started_at), times.1.max(s.started_at));
                    if run.layout.input(j, run.tails) != s.input.as_bytes() || &run.outs[out.0 as usize..out.1 as usize] != s.output.as_bytes() { return bad(format!("row {j} of run {r} of pack {k} is not its source")) }
                    for (_, text, rows) in &p.popular {
                        let at = |a: usize| a == 0 || crate::rules::plain(s.input.as_bytes()[a - 1]);
                        if rows.has(row) && !(text.bytes().last().is_some_and(crate::rules::plain) && s.input.match_indices(text.as_str()).any(|x| at(x.0))) { return bad(format!("row {j} of run {r} of pack {k} does not have a popular block that it names")) }
                    }
                    if let Some(h) = snap.hit(k, row as u32)? { if h != ((s.started_at, s.span_id, s.trace_id), [s.input_tokens, s.output_tokens]) { return bad(format!("row {j} of run {r} of pack {k} names another document")) } }
                    n += 1;
                }
            }
            if n > 0 && (p.frames[i].earliest, p.frames[i].latest) != times { return bad(format!("the times of frame {i} of pack {k} are not those of its rows")) }
            Ok(n)
        }));
        for d in done { all += d? }
    }
    Ok(all)
}

pub fn hash(b: &[u8]) -> u64 { use std::hash::{Hash, Hasher}; let mut h = std::hash::DefaultHasher::new(); b.hash(&mut h); h.finish() }
pub fn mix(a: u64, b: u64) -> u64 { crate::synth::Rng(a ^ b.wrapping_mul(0xD6E8_FEB8_6659_FD93)).next() }

/// All lists again, from the whole text of every row and the plain analyzer of the engine: for each run the sum of a
/// hash of every (word, row), and of every key of list 2, 3, .. with its row (a list with no rows: with its run); two
/// equal sums are two equal sets. And the number of rows of each of these keys, one by one.
pub fn lists(runs: &Runs, ids: &[usize], p: &Pack) -> Res<[u64; 4]> {
    type Key = (usize, (u32, u32));
    let (mut words, mut grams): (Vec<u64>, Vec<u64>) = (vec![0; ids.len()], vec![0; ids.len()]);
    let (mut common, mut n1, mut n2, mut seen) = (HashMap::new(), 0u64, 0u64, vec![]);
    // The numbers of the common keys of each list, and the total of every key.
    let (mut nums, mut totals): (HashMap<Key, u32>, HashMap<Key, (bool, u64)>) = Default::default();
    // With rows: the rows of each common key, by list and number.
    let mut sets: Vec<Vec<Bits>> = vec![vec![]; p.depth() + 1];
    let of = |k: &Key| mix(mix(k.0 as u64, k.1.0 as u64), k.1.1 as u64 + 1);
    let one = std::cell::RefCell::new(&mut sets);
    p.all_lists(|w, rows, c| {
        let h = hash(w.as_bytes());
        if let Some(c) = c { assert_eq!(c as usize, common.len()); common.insert(w.to_string(), c); if p.with_rows { one.borrow_mut()[1].push(rows.clone()) } }
        seen.push((w.to_string(), rows.count()));
        for r in rows.iter(0, p.rows()) { let k = p.run_of(r); words[k] = words[k].wrapping_add(mix(h, (r - p.first_row[k] as usize) as u64)); n1 += 1 }
    }, |n, key, rows, exact, total, c| {
        let h = of(&(n, key));
        if exact { for r in rows.iter(0, p.rows()) { let k = p.run_of(r); grams[k] = grams[k].wrapping_add(mix(h, (r - p.first_row[k] as usize) as u64)) } }
        else { for k in 0..p.runs() { let r = p.run_rows(k); if rows.any(r.start, r.end) { grams[k] = grams[k].wrapping_add(h) } } }
        if exact { n2 += total }
        if let Some(c) = c { nums.insert((n, key), c); if p.with_rows { let l = &mut one.borrow_mut()[n]; assert_eq!(l.len(), c as usize); l.push(rows.clone()) } }
        assert!(totals.insert((n, key), (exact, total)).is_none());
    })?;
    // Every word again by its own lookup, and a word that is not there. Keys too: all when they are few, else each 50th.
    let mut keys: Vec<(&Key, &(bool, u64))> = totals.iter().collect();
    keys.sort_unstable();
    let step = if keys.len() > 50_000 { 50 } else { 1 };
    let keys: Vec<_> = keys.into_iter().step_by(step).collect();
    let ok = par(seen.len(), THREADS, |i| -> Res<bool> { let (w, n) = &seen[i]; let f = p.word(w)?; Ok((f.0.count(), f.1) == (*n, common.get(w).copied()) && p.word(&format!("{w}\u{1}"))?.0.empty()) }).into_iter()
        .chain(par(keys.len(), THREADS, |i| -> Res<bool> {
            let (k, (exact, n)) = keys[i];
            if p.with_rows {
                let part = |x: u32| [Known { num: x, rows: sets[k.0 - 1][x as usize].clone() }];
                let l = p.keys_with_rows(k.0, &part(k.1.0), &part(k.1.1), 1)?;
                return Ok(if *exact { l.all.count() == *n && l.sure == l.all } else { !l.all.empty() && l.sure.empty() } && l.commons.first().map(|c| c.num) == nums.get(k).copied())
            }
            let g = p.keys_with_runs(k.0, &[k.1.0], &[k.1.1], 1)?;
            Ok((g.keys, g.number, g.common) == (1, *n, nums.get(k).copied()) && !g.rows.empty())
        }));
    for x in ok { if !x? { return bad("a lookup does not find what its list has") } }
    drop(keys);
    let back: HashMap<(usize, u32), (u32, u32)> = nums.iter().map(|(k, n)| ((k.0, *n), k.1)).collect();
    let src = Source::open(&runs.source)?;
    let n_words = AtomicU64::new(0);
    let done = par(ids.len(), THREADS, |r| -> Res<HashMap<Key, u64>> {
        let (mut x, mut y, mut all) = (0u64, 0u64, HashMap::new());
        for (j, l) in runs.runs[ids[r]].lines.iter().enumerate().filter(|x| x.1.1 > 0) {
            let s = src.at(*l)?;
            let (mut a, mut b): (HashSet<String>, HashSet<Key>) = Default::default();
            for t in [&s.input, &s.output] {
                // The common words at each position of the text; then list by list what starts there.
                let mut at: Vec<Vec<u32>> = vec![];
                for (pos, w) in crate::rules::tokenize(t) {
                    at.resize(at.len().max(pos + 1), vec![]);
                    at[pos].extend(common.get(&w));
                    if !a.contains(&w) { a.insert(w); }
                }
                for n in 2..=p.depth() {
                    let mut up = vec![vec![]; at.len()];
                    for i in 0..at.len().saturating_sub(1) { for c in &at[i] { for d in &at[i + 1] {
                        if n > 2 && back[&(n - 1, *c)].1 != back[&(n - 1, *d)].0 { continue }
                        b.insert((n, (*c, *d)));
                        up[i].extend(nums.get(&(n, (*c, *d))));
                    } } }
                    at = up;
                }
            }
            n_words.fetch_add(a.len() as u64, Relaxed);
            for w in a { x = x.wrapping_add(mix(hash(w.as_bytes()), j as u64)) }
            for k in b { if totals.get(&k).is_some_and(|t| t.0) { y = y.wrapping_add(mix(of(&k), j as u64)) } *all.entry(k).or_insert(0) += 1 }
        }
        for (k, n) in all.iter_mut() { if !totals.get(k).is_some_and(|t| t.0) { y = y.wrapping_add(of(k)); if p.with_rows { *n = 1 } } }
        if x != words[r] { return bad(format!("list 1 is wrong for run {r}")) }
        if y != grams[r] { return bad(format!("list 2 or a later one is wrong for run {r}")) }
        Ok(all)
    });
    for d in done { for (k, n) in d? { let t = &mut totals.get_mut(&k).ok_or("a key is not in its list")?.1; *t = t.checked_sub(n).ok_or("a list has too few rows of a key")? } }
    if n_words.load(Relaxed) != n1 || totals.values().any(|n| n.1 != 0) { return bad("the lists have another number of rows") }
    Ok([common.len() as u64, n1, n2, ids.len() as u64])
}

/// The runs of the packs of a layout, as `make` chose them.
pub fn chosen(dir: &str, name: &str) -> Res<(Runs, Plan)> {
    if let Ok(f) = std::fs::File::open(format!("{dir}/{name}/plan.json")) { return Ok((Runs::read(&format!("{dir}/{name}"))?, serde_json::from_reader(f)?)) } // after a purge
    let runs = Runs::read(dir)?;
    let j: serde_json::Value = serde_json::from_reader(std::fs::File::open(format!("{dir}/{name}/sizes.json"))?)?;
    let n = |k: &str| j[k].as_u64().ok_or("sizes.json has no such number");
    let plan = crate::build::plan(&runs, n("target_new_text")?, n("live_percent")?);
    Ok((runs, plan))
}
pub fn check(dir: &str, name: &str) -> Res<()> {
    let (runs, plan) = chosen(dir, name)?;
    let snap = Snap::open(&format!("{dir}/{name}"))?;
    for x in &snap.packs { x.pack.whole()? }
    let rows = rebuild(&runs, &plan, &snap)?;
    let [n, bytes] = snap.intervals();
    println!("{}", json!({"layout": name, "every_part_has_its_checksum": true, "rows_equal_to_the_source": rows, "dead_rows": snap.dead_rows(), "entries_row_to_document": n, "their_bytes": bytes, "bytes_of_open_packs": snap.packs.iter().map(|p| p.pack.memory()).sum::<u64>(), "traces_packed_and_live": snap.mixed.len()}));
    let mut sum = [0; 4];
    for (ids, x) in plan.packs.iter().zip(&snap.packs) { let l = lists(&runs, ids, &x.pack)?; (0..4).for_each(|i| sum[i] += l[i]) }
    println!("{}", json!({"layout": name, "lists_equal_to_the_whole_texts": true, "common_words": sum[0], "word_rows": sum[1], "rows_of_longer_keys": sum[2], "runs": sum[3]}));
    Ok(())
}
/// Every question, every kind of answer: the first two pages of 50, then all pages, so every id in its order. One line
/// per question with a hash of it, the size of the answers, and what each kind read. No text, no times.
pub fn ask(dir: &str, name: &str) -> Res<()> {
    let snap = Snap::open(&format!("{dir}/{name}"))?;
    let live = crate::stores::read_only(&format!("{dir}/live"))?;
    let set = std::path::Path::new(dir).file_name().unwrap().to_string_lossy().into_owned();
    let mut out = std::io::BufWriter::new(std::fs::File::create(format!("results/0c-ask-{set}-{name}.jsonl"))?);
    let mut n = [0u64; 4]; // equal, refused by both, a limit of the live store, wrong
    let all = crate::questions::read(dir)?;
    let same = par(all.len(), 4, |i| compare(&snap, &live, &all[i], [50, 50], 2).and_then(|r| { compare(&snap, &live, &all[i], [20_000, 20_000], usize::MAX)?; Ok(r) }));
    for (q, r) in all.iter().zip(same) {
        let mut line = json!({"id": q.id, "family": q.family, "hash": q.hash(), "ok": r.is_ok()});
        n[match r {
            Ok(Same::Answer(spans, traces)) => {
                (line["spans"], line["traces"]) = (spans.into(), traces.into());
                snap.work();
                let mut note = |what: &str| { let w = snap.work(); line["work"][what] = json!({"bytes": w[0], "reads": w[1], "frames": w[2], "rows": w[3], "text": w[4]}) };
                snap.count(&q.filter)?;
                note("count");
                snap.newest(&q.filter, 50, None)?;
                note("newest");
                snap.traces(&q.traces, &q.any_span, 50, None)?;
                note("traces");
                0
            }
            Ok(Same::Refused) => { line["refused_by_both"] = true.into(); 1 }
            Ok(Same::WordLimit) => { line["live_has_a_word_limit"] = true.into(); 2 }
            Err(e) => { println!("question {} ({}): {e}", q.id, q.family); line["error"] = e.to_string().into(); 3 }
        }] += 1;
        serde_json::to_writer(&mut out, &line)?;
        std::io::Write::write_all(&mut out, b"\n")?;
    }
    std::io::Write::flush(&mut out)?;
    println!("{}", json!({"set": set, "layout": name, "equal": n[0], "refused_by_both": n[1], "refused_only_by_the_live_store": n[2], "wrong": n[3]}));
    if n[3] > 0 { return bad(format!("{} wrong answers", n[3])) }
    Ok(())
}
/// One answer of one side: a number and ids, compared outside the timer.
type Answer = (u64, Vec<(i64, String, String)>);
fn asked(kind: usize, q: &Question, snap: Option<&Snap>, live: &Store) -> Res<(f64, Answer)> {
    let t = std::time::Instant::now();
    let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1e3;
    let only = |l: Vec<String>| l.into_iter().map(|x| (0, x, String::new())).collect();
    Ok(match (snap, kind) {
        (Some(s), 0) => { let n = s.count(&q.filter)?; (ms(t), (n, vec![])) }
        (Some(s), 1) => { let l = s.newest(&q.filter, 50, None)?; (ms(t), (0, l)) }
        (Some(s), _) => { let l = s.traces(&q.traces, &q.any_span, 50, None)?; (ms(t), (l.0, only(l.1.into_iter().map(|x| x.1).collect()))) }
        (None, 0) => { let n = live.count(&q.filter)?; (ms(t), (n, vec![])) }
        (None, 1) => { let l = live.search_query(&SearchQuery { filter: q.filter.clone(), limit: 50, ..Default::default() })?; (ms(t), (0, l.spans.into_iter().map(|s| (s.started_at, s.span_id, s.trace_id)).collect())) }
        // The ids and the total alone, as the pack gives them: no summary is read.
        (None, _) => { let l = live.find_trace_ids(&TraceQuery { limit: 50, ..listed(q) })?; (ms(t), (l.count, only(l.trace_ids))) }
    })
}
pub const KINDS: [&str; 3] = ["count", "newest", "traces"];
fn load() -> f64 { let mut l = [0f64; 3]; unsafe { getloadavg(l.as_mut_ptr(), 3) }; l[0] }
unsafe extern "C" { fn getloadavg(l: *mut f64, n: i32) -> i32; }

/// Each question for every layout and for the live store, in turns that start with another side each time: the first
/// asks in this process, then `reps` more. Every answer is compared outside the timer. One JSON line per question.
pub fn time(dir: &str, reps: usize, names: &[String]) -> Res<()> {
    let set = std::path::Path::new(dir).file_name().unwrap().to_string_lossy().into_owned();
    let mut snaps = vec![];
    for name in names {
        let t = std::time::Instant::now();
        let s = Snap::open(&format!("{dir}/{name}"))?;
        println!("{}", json!({"set": set, "layout": name, "open_ms": t.elapsed().as_secs_f64() * 1e3, "packs": s.packs.len(), "memory_of_open_packs": s.packs.iter().map(|p| p.pack.memory()).sum::<u64>(), "reps": reps, "load": load()}));
        snaps.push(s);
    }
    let live = crate::stores::read_only(&format!("{dir}/live"))?;
    let mut wrong = 0;
    for q in crate::questions::read(dir)? {
        // Over the word limit of the live store: no time to compare. Any other error is an error.
        match live.count(&q.filter) { Err(e) if e.to_string().contains("different words") => continue, x => x? };
        let mut line = json!({"set": set, "id": q.id, "family": q.family, "hash": q.hash(), "load": load(), "ok": true});
        for (k, kind) in KINDS.iter().enumerate() {
            let sides = snaps.len() + 1;
            let (mut times, mut truth): (Vec<Vec<f64>>, Option<Answer>) = (vec![vec![]; sides], None);
            for rep in 0..=reps {
                for i in 0..sides {
                    let side = (i + rep + q.id) % sides;
                    let (ms, a) = asked(k, &q, snaps.get(side), &live)?;
                    times[side].push(ms);
                    if k == 0 { line["spans"] = a.0.into() }
                    match &truth { None => truth = Some(a), Some(t) => if *t != a { line["ok"] = false.into() } }
                }
            }
            for (side, t) in times.iter().enumerate() { line[*kind][names.get(side).map_or("live", |n| n)] = json!({"first": t[0], "again": t[1..]}) }
        }
        wrong += (line["ok"] == false) as u32;
        println!("{line}");
    }
    if wrong > 0 { return bad(format!("{wrong} wrong answers")) }
    Ok(())
}
