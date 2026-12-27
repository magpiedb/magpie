//! Questions over the packs and the facts store: the exact count, the newest spans, the newest traces with their total.
//!
//! A question is a filter on spans: one text or more that must all be in one span, and facts (`facts.rs`). The facts
//! give the rows INSIDE: a pack with no such row is left out before a byte of it is read. For the other packs a part of
//! a text gives two sets of rows from the lists: SURE (has it) and MAY (sure, or only the text can say). Only rows that
//! are inside and may have it and are not sure open a frame.
//! The answer of the live rows comes from the store itself; a row is packed or live, never both, so the two answers add.
use crate::facts::split;
use crate::read::{Known, Pack};
use crate::rules::{Need, Part, parse};
use crate::scan::Finder;
use crate::util::*;
use base64::Engine;
use magpiedb::{Filter, SearchQuery, Sort, Store, TraceFilter, TraceQuery};
use std::collections::{HashMap, HashSet};
use tantivy::columnar::{Column, StrColumn};
use tantivy::fastfield::AliveBitSet;

/// Rows [row, row + len) of a pack are the documents [doc, doc + len) of a segment: found in the columns, never guessed.
#[derive(Clone, Copy)]
pub struct Place { pub row: u32, pub len: u32, pub seg: u32, pub doc: u32 }
pub struct Packed { pub pack: Pack, pub places: Vec<Place>, /// None: every row has its document
    pub live: Option<Bits>, /// the earliest and the latest start of its documents, from their column
    pub times: (i64, i64), /// the number of the trace of each run, from a live document of it; None: it has none
    pub nums: Vec<Option<u64>> }
pub struct SpanSeg { pub start: Column<i64>, num: Column<u64>, tokens: [Column<u64>; 2], trace: StrColumn, span: StrColumn }
pub struct TraceSeg { pub alive: Option<AliveBitSet>, pub docs: u32, pub num: Column<u64>, pub start: Column<i64>, id: Option<StrColumn> }

/// One view of a store with packs: the files are opened once and held.
pub struct Snap { pub store: Store, pub schema: tantivy::schema::Schema, pub searcher: tantivy::Searcher, pub trace_searcher: tantivy::Searcher, pub spans: Vec<SpanSeg>, pub traces: Vec<TraceSeg>, pub packs: Vec<Packed>, /// traces with packed and with live rows
    pub mixed: HashSet<u64>, /// the largest number of a trace
    pub most: u64 }

/// The place after a row of a page: its time, its two ids, and how many rows with this key were given.
#[derive(Clone, Debug, PartialEq)]
pub struct After { pub time: i64, pub id: String, pub id2: String, pub n: usize }
impl After {
    /// The cursor of the engine with this place (query.rs `Pos`), with no row given yet.
    fn cursor(&self, list: &str) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::json!({"list": list, "sort": "newest", "time": self.time, "id": self.id, "id2": self.id2, "n": 0}).to_string())
    }
}
/// (start, span id, trace id): the order of the list is time from new to old, then the ids.
pub type Hit = (i64, String, String);
fn order(a: &Hit, b: &Hit) -> std::cmp::Ordering { (b.0, &a.1, &a.2).cmp(&(a.0, &b.1, &b.2)) }

/// What the lists say of one part. A row that is not in `may` does not have it.
struct PartRows { sure: Bits, may: Bits, anchor: Option<usize>, /// each run with a row in `may` has the part
    runs: bool, /// this many rows of the pack have the part, dead ones too
    total: Option<u64> }
impl PartRows { fn all(may: Bits) -> PartRows { PartRows { sure: may.clone(), may, anchor: None, runs: true, total: None } } }
/// The rows of a pack for a whole question, all of them inside.
pub struct Rows { pub sure: Bits, /// not sure
    pub may: Bits, parts: Vec<PartRows> }
/// A question, ready: the parts of its texts, and for each pack the rows inside (None: every row of the pack).
struct Asked { parts: Vec<Part>, inside: Vec<Option<Bits>> }

impl Snap {
    /// `dir`: the facts store `facts`, the packs `0.pack` .. and `refs`, the two columns of each document.
    pub fn open(dir: &str) -> Res<Snap> {
        let store = crate::stores::read_only(&format!("{dir}/facts"))?;
        let index = magpiedb::internals::open_index(format!("{dir}/facts"))?;
        let (searcher, trace_searcher) = (magpiedb::internals::searcher(&index)?, magpiedb::internals::searcher(&magpiedb::internals::open_index(format!("{dir}/facts/traces"))?)?);
        let refs = tantivy::Index::open_in_dir(format!("{dir}/refs"))?;
        let r = refs.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into()?.searcher();
        let (mut packs, generation) = (vec![], crate::purge::generation(dir.as_ref()));
        while std::path::Path::new(&format!("{dir}/{}.pack", packs.len())).exists() { packs.push(Pack::open(&format!("{dir}/{}.pack", packs.len()), packs.len() as u64, generation)?) }
        let mut places: Vec<Vec<Place>> = packs.iter().map(|_| vec![]).collect();
        let mut out = Snap { store, schema: index.schema(), searcher, trace_searcher, spans: vec![], traces: vec![], packs: vec![], mixed: HashSet::new(), most: 0 };
        let mut live = HashSet::new();
        for (i, seg) in out.searcher.segment_readers().iter().enumerate() {
            let ff = seg.fast_fields();
            let num = ff.u64("trace_num")?;
            out.most = out.most.max(num.max_value());
            // The two columns of this segment: the segment of `refs` that names it.
            let mine = r.segment_readers().iter().find(|x| x.fast_fields().u64("of").is_ok_and(|c| c.first(0) == Some(i as u64))).ok_or("a segment has no reference columns")?;
            if mine.max_doc() != seg.max_doc() { return bad("the reference columns do not fit their segment") }
            let (pack, row) = (mine.fast_fields().u64("pk_pack")?, mine.fast_fields().u64("pk_row")?);
            for doc in 0..seg.max_doc() {
                if seg.alive_bitset().is_some_and(|a| a.is_deleted(doc)) { continue }
                match (pack.first(doc), row.first(doc)) {
                    (Some(p), Some(r)) => {
                        let l = places.get_mut(p as usize).ok_or("a document names a pack that is not there")?;
                        match l.last_mut() {
                            Some(x) if x.seg == i as u32 && x.row as u64 + x.len as u64 == r && x.doc + x.len == doc => x.len += 1,
                            _ => l.push(Place { row: u32::try_from(r)?, len: 1, seg: i as u32, doc }),
                        }
                    }
                    (None, None) => { live.extend(num.first(doc)); }
                    _ => return bad("a document has one of its two references"),
                }
            }
            let str = |n: &str| -> Res<StrColumn> { Ok(ff.str(n)?.ok_or("a column is missing")?) };
            out.spans.push(SpanSeg { start: ff.i64("started_at")?, num, tokens: [ff.u64("input_tokens")?, ff.u64("output_tokens")?], trace: str("trace_id")?, span: str("span_id")? });
        }
        for seg in out.trace_searcher.segment_readers() {
            let ff = seg.fast_fields();
            let num = ff.u64("trace_num")?;
            out.most = out.most.max(num.max_value());
            out.traces.push(TraceSeg { alive: seg.alive_bitset().cloned(), docs: seg.max_doc(), num, start: ff.i64("tr_started_at")?, id: ff.str("trace_id")? });
        }
        for (pack, mut l) in packs.into_iter().zip(places) {
            l.sort_unstable_by_key(|x| x.row);
            if l.windows(2).any(|w| w[0].row + w[0].len > w[1].row) || l.last().is_some_and(|x| (x.row + x.len) as usize > pack.rows()) { return bad("two documents name one row of a pack") }
            let (mut have, mut times, mut nums) = (Bits::new(pack.rows()), (i64::MAX, i64::MIN), vec![None; pack.runs()]);
            for x in &l {
                have.fill(x.row as usize, (x.row + x.len) as usize);
                let seg = &out.spans[x.seg as usize];
                for d in x.doc..x.doc + x.len { let t = seg.start.first(d).ok_or("a span has no start")?; times = (times.0.min(t), times.1.max(t)) }
                // Each run with a row here takes the number of its first one.
                let mut row = x.row as usize;
                while row < (x.row + x.len) as usize {
                    let run = pack.run_of(row);
                    if nums[run].is_none() { nums[run] = Some(seg.num.first(x.doc + (row - x.row as usize) as u32).ok_or("a span has no trace number")?) }
                    row = pack.run_rows(run).end;
                }
            }
            out.mixed.extend(nums.iter().flatten().filter(|n| live.contains(n)));
            let live = (have.count() != pack.rows() as u64).then_some(have);
            out.packs.push(Packed { pack, places: l, live, times, nums });
        }
        Ok(out)
    }
    /// How many entries tell the document of a row, and their bytes.
    pub fn intervals(&self) -> [usize; 2] { let n = self.packs.iter().map(|p| p.places.len()).sum(); [n, n * size_of::<Place>()] }
    pub fn dead_rows(&self) -> u64 { self.packs.iter().map(|p| p.pack.rows() as u64 - p.live.as_ref().map_or(p.pack.rows() as u64, Bits::count)).sum() }
    /// [bytes read, reads, frames opened, rows whose text was asked, bytes of text looked at] since the last call.
    pub fn work(&self) -> [u64; 5] { self.packs.iter().map(|p| p.pack.counts.take()).fold([0; 5], |a, b| std::array::from_fn(|i| a[i] + b[i])) }

    // ---- the lists ----

    /// The lists of longer keys have only runs and a number. `inside`: the rows that are asked for.
    fn part(&self, p: &Pack, part: &Part, inside: Option<&Bits>, threads: usize) -> Res<PartRows> {
        let needs = part.needs.list();
        let mut may = Bits::full(p.rows());
        let few = |may: &Bits| few(p, may, inside);
        // Per requirement: how many rows have it, the numbers of its common words, and the rows of its other words.
        // Long words first: they are rare. With rows in only one or two frames the text is faster than more lists.
        let mut each: Vec<Option<(u64, Vec<u32>, Option<Bits>)>> = needs.iter().map(|_| None).collect();
        let mut turn: Vec<usize> = (0..needs.len()).collect();
        turn.sort_by_key(|i| (needs[*i].before || needs[*i].after, std::cmp::Reverse(needs[*i].word.len())));
        for i in turn {
            let n = &needs[i];
            if n.before && few(&may) { break } // it would read every name
            let (rows, commons, rare) = if n.before || n.after {
                let l = p.words_like(if n.before { "" } else { &n.word }, threads, |w| fits(n, w))?;
                (l.all, l.commons.iter().map(|k| k.num).collect(), (!l.rare.empty()).then_some(l.rare))
            } else {
                let (rows, common) = p.word(&n.word)?;
                match common { Some(c) => (rows, vec![c], None), None => (rows.clone(), vec![], Some(rows)) }
            };
            each[i] = Some((rows.count(), commons, rare));
            may.and(&rows);
            if may.empty() { return Ok(PartRows::all(may)) }
            if needs.len() > 2 && few(&may) { break }
        }
        if needs.len() == 1 && each[0].is_some() { return Ok(PartRows::all(may)) }
        // Lists 2, 3, ..: words next to each other. A key that is not there while its two parts are common: no row has it.
        // `most`: not more rows than this have the part.
        let (mut runs, mut total, mut most) = (false, None, may.count());
        // (offset, its key, its number) of the common keys of the list before, when the question has one word at each place
        let mut items: Vec<(u32, (u32, u32), u32)> = vec![];
        // Of two words at one position the first one goes on to the longer lists, or they double with each list.
        let first = |i: usize| needs[..i].iter().all(|n| n.off != needs[i].off);
        for (i, a) in needs.iter().enumerate().filter(|_| p.depth() >= 2) {
            for (j, b) in needs.iter().enumerate().filter(|x| x.1.off == a.off + 1) {
                let (Some(x), Some(y)) = (&each[i], &each[j]) else { continue };
                if few(&may) { continue }
                let one = !(a.before || a.after || b.before || b.after);
                if one && (x.1.is_empty() || y.1.is_empty()) { continue } // a word that is not common: its own rows are all that is known
                let g = p.keys_with_runs(2, &x.1, &y.1, threads)?;
                if one && first(i) && first(j) { items.extend(g.common.map(|n| (a.off, (x.1[0], y.1[0]), n))) }
                let (mut rows, keys, mut n) = (g.rows, g.keys, g.number);
                // A row can have two of several pairs: then the numbers add to too much.
                let exact = needs.len() == 2 && x.2.is_none() && y.2.is_none();
                if exact { runs = true; if keys <= 1 { total = Some(n) } }
                // With a word that is not common on one side: the rows that have it and any word of the other side.
                for rare in [&x.2, &y.2].into_iter().flatten() {
                    let mut r = rare.clone();
                    r.and(&may);
                    n += r.count();
                    rows.or(&r);
                }
                most = most.min(n);
                may.and(&rows);
                if may.empty() { return Ok(PartRows::all(may)) }
            }
        }
        for n in 3..=p.depth() {
            let mut next = vec![];
            for a in &items { for b in items.iter().filter(|b| b.0 == a.0 + 1 && b.1.0 == a.1.1) {
                if few(&may) { continue }
                let g = p.keys_with_runs(n, &[a.2], &[b.2], 1)?;
                may.and(&g.rows);
                most = most.min(g.number);
                if needs.len() == n && part.needs.span() == n - 1 && needs.windows(2).all(|w| w[0].off + 1 == w[1].off) { (runs, total) = (true, Some(g.number)) }
                if may.empty() { return Ok(PartRows::all(may)) }
                next.extend(g.common.map(|c| (a.0, (a.2, b.2), c)));
            } }
            items = next;
        }
        let anchor = anchor(needs, |i| each[i].as_ref().map(|e| e.0));
        // A popular block that has the part gives it to all its rows. When no more rows can have it, that is all.
        let mut sure = Bits::new(p.rows());
        if total.is_none() && !few(&may) {
            sure = popular(p, part, anchor, &may);
            if !sure.empty() && sure.count() == most.min(may.count()) { return Ok(PartRows::all(sure)) }
        }
        Ok(PartRows { sure, may, anchor, runs, total })
    }
    /// The lists of longer keys have rows, so what they say of common words is exact. List by list: for some words of
    /// the part that follow each other (`Chain`) the rows that have them.
    fn part_with_rows(&self, p: &Pack, part: &Part, inside: Option<&Bits>, threads: usize) -> Res<PartRows> {
        /// The words `needs[of]`: the rows that have them; those that may have them by a key that is not common, so a
        /// longer list says nothing; the common keys.
        struct Chain { of: Vec<usize>, all: Bits, rare: Bits, commons: Vec<Known> }
        let needs = part.needs.list();
        let mut may = Bits::full(p.rows());
        let few = |may: &Bits| few(p, may, inside);
        // Long words first: they are rare. With rows in only one or two frames the text is faster than more lists.
        let mut turn: Vec<usize> = (0..needs.len()).collect();
        turn.sort_by_key(|i| (needs[*i].before || needs[*i].after, std::cmp::Reverse(needs[*i].word.len())));
        let (mut chains, mut have): (Vec<Chain>, _) = (vec![], vec![None; needs.len()]);
        for i in turn {
            let n = &needs[i];
            if n.before && few(&may) { break } // it would read every name
            let c = if n.before || n.after {
                let l = p.words_like(if n.before { "" } else { &n.word }, threads, |w| fits(n, w))?;
                Chain { of: vec![i], all: l.all, rare: l.rare, commons: l.commons }
            } else {
                let (rows, common) = p.word(&n.word)?;
                Chain { of: vec![i], all: rows.clone(), rare: if common.is_some() { Bits::new(p.rows()) } else { rows.clone() }, commons: common.map(|num| Known { num, rows }).into_iter().collect() }
            };
            have[i] = Some(c.all.count());
            may.and(&c.all);
            chains.push(c);
            if may.empty() { return Ok(PartRows::all(may)) }
            if needs.len() > 2 && few(&may) { break }
        }
        if needs.len() == 1 && have[0].is_some() { return Ok(PartRows::all(may)) }
        // Of two words at one position (`write.rs`, a word after `\\n`) the rarer one goes on, or the chains double with
        // each list. A part with two such words is never sure from the lists.
        chains.sort_by_key(|c| (needs[c.of[0]].off, c.all.count()));
        chains.dedup_by_key(|c| needs[c.of[0]].off);
        let mut sure = Bits::new(p.rows());
        for n in 2..=p.depth() {
            let mut next = vec![];
            for x in &chains { for y in &chains {
                // `y` is `x` one word further.
                if few(&may) || needs[y.of[0]].off != needs[x.of[0]].off + 1 || x.of[1..] != y.of[..n - 2] { continue }
                let of: Vec<usize> = x.of.iter().chain(y.of.last()).copied().collect();
                let l = p.keys_with_rows(n, &x.commons, &y.commons, threads)?;
                if of.len() == needs.len() { sure = l.sure }
                // With a key that is not common on one side only the text can say.
                let (mut rare, mut other) = (x.rare.clone(), y.rare.clone());
                rare.and(&y.all);
                other.and(&x.all);
                rare.or(&other);
                let mut all = l.all;
                all.or(&rare);
                rare.or(&l.rare);
                may.and(&all);
                if may.empty() { return Ok(PartRows::all(may)) }
                next.push(Chain { of, all, rare, commons: l.commons });
            } }
            chains = next;
        }
        sure.and(&may);
        let anchor = anchor(needs, |i| have[i]);
        if !few(&may) && sure != may { sure.or(&popular(p, part, anchor, &may)) }
        Ok(PartRows { sure, may, anchor, runs: false, total: None })
    }
    /// None: no row of the pack is asked for, or none has it.
    fn rows(&self, x: &Packed, q: &[Part], inside: Option<&Bits>, threads: usize) -> Res<Option<Rows>> {
        if inside.is_some_and(Bits::empty) { return Ok(None) }
        let p = &x.pack;
        let mut sure = inside.cloned().unwrap_or_else(|| Bits::full(p.rows()));
        let (mut may, mut parts) = (sure.clone(), vec![]);
        for part in q {
            let r = if p.with_rows { self.part_with_rows(p, part, Some(&may), threads)? } else { self.part(p, part, Some(&may), threads)? };
            sure.and(&r.sure);
            may.and(&r.may);
            parts.push(r);
            if may.empty() { return Ok(None) }
        }
        may.minus(&sure);
        Ok(Some(Rows { sure, may, parts }))
    }
    /// The question, with the traces that it is about.
    fn asked(&self, f: &Filter, traces: Option<&Bits>) -> Res<Asked> {
        let (texts, facts) = split(f)?;
        if texts.is_empty() { return bad("a question with no text is for the facts store alone") }
        let mut parts = vec![];
        for t in &texts { parts.extend(parse(t)?) }
        Ok(Asked { parts, inside: self.inside(&facts, traces)? })
    }

    // ---- the text ----

    /// Of the rows `want` of a frame, not sure from the lists: those that match.
    fn look(&self, p: &Pack, parts: &[Part], r: &Rows, frame: usize, want: &Bits) -> Res<Vec<u32>> {
        p.frame(frame, |parsed| {
            let mut finders: Vec<Finder> = parts.iter().zip(&r.parts).map(|(p, r)| Finder::new(&p.needs, r.anchor)).collect();
            let (mut out, mut asked) = (vec![], 0);
            for (i, run) in (p.frames[frame].first_run as usize..).zip(&parsed.runs) {
                let at = p.run_rows(i);
                let mut left: Vec<usize> = want.iter(at.start, at.end).collect();
                asked += left.len();
                for (f, pr) in finders.iter_mut().zip(&r.parts) {
                    if left.iter().all(|x| pr.sure.has(*x)) { continue }
                    let mut hit = vec![false; at.len()];
                    let mut ask = vec![false; at.len()];
                    left.iter().filter(|x| pr.may.has(**x)).for_each(|x| ask[x - at.start] = true);
                    f.run(run, parsed.special, |x| pr.may.has(at.start + x), |x| ask[x], |x| hit[x] = true);
                    left.retain(|x| pr.sure.has(*x) || hit[x - at.start]);
                }
                out.extend(left.iter().map(|x| *x as u32));
            }
            let c = &p.counts;
            c.rows.fetch_add(asked as u64, std::sync::atomic::Ordering::Relaxed);
            c.scanned.fetch_add(finders.iter().map(|f| f.scanned).sum(), std::sync::atomic::Ordering::Relaxed);
            Ok(out)
        })
    }
    /// The frames that have a row of the set.
    fn frames(p: &Pack, rows: &Bits) -> Vec<usize> {
        let (mut out, mut at) = (vec![], 0);
        while let Some(r) = rows.next(at) { let f = p.frame_of(r); out.push(f); at = p.frame_rows(f).end }
        out
    }
    /// The rows of every pack, on a few threads when there are many packs.
    fn all_rows(&self, q: &Asked) -> Res<Vec<Option<Rows>>> {
        let todo = q.inside.iter().filter(|i| i.as_ref().is_none_or(|i| !i.empty())).count();
        let (packs, each) = if todo >= 4 { (THREADS, 1) } else { (1, THREADS) };
        par(self.packs.len(), packs, |i| self.rows(&self.packs[i], &q.parts, q.inside[i].as_ref(), each)).into_iter().collect()
    }
    /// Looks at the frames of `want` (one set per pack), on as many threads as the work is worth.
    fn look_all(&self, parts: &[Part], rows: &[Option<Rows>], want: &[Bits]) -> Res<Vec<(usize, Vec<u32>)>> {
        let todo: Vec<(usize, usize)> = want.iter().enumerate().flat_map(|(i, w)| Snap::frames(&self.packs[i].pack, w).into_iter().map(move |f| (i, f))).collect();
        par(todo.len(), THREADS.min(1 + todo.len() / 3), |k| { let (i, f) = todo[k]; let Some(r) = &rows[i] else { return Ok((i, vec![])) }; Ok((i, self.look(&self.packs[i].pack, parts, r, f, &want[i])?)) }).into_iter().collect()
    }

    // ---- the answers ----

    /// The exact number of spans that match.
    pub fn count(&self, f: &Filter) -> Res<u64> {
        let mut n = self.store.count(f)?;
        let q = self.asked(f, None)?;
        let rows = self.all_rows(&q)?;
        let (mut want, mut less) = (vec![], vec![false; rows.len()]);
        for (i, r) in rows.iter().enumerate() {
            let Some(r) = r else { want.push(Bits::new(0)); continue };
            let mut open = r.may.clone();
            match r.parts[0].total.filter(|_| q.parts.len() == 1) {
                None => n += r.sure.count(),
                Some(t) => {
                    // The number is of the whole pack: take away the rows that are not inside, or look at those that
                    // are, whichever opens fewer frames.
                    let p = &self.packs[i].pack;
                    let mut out = r.parts[0].may.clone();
                    match &q.inside[i] { Some(l) => out.minus(l), None => out = Bits::new(p.rows()) }
                    less[i] = Snap::frames(p, &out).len() < Snap::frames(p, &open).len();
                    if less[i] { (n, open) = (n + t, out) } else { n += r.sure.count() }
                }
            }
            want.push(open);
        }
        for (i, l) in self.look_all(&q.parts, &rows, &want)? { if less[i] { n -= l.len() as u64 } else { n += l.len() as u64 } }
        Ok(n)
    }

    fn place(&self, x: &Packed, row: u32) -> (usize, u32) {
        let p = &x.places[x.places.partition_point(|p| p.row <= row) - 1];
        (p.seg as usize, p.doc + (row - p.row))
    }
    fn ids(&self, l: &[(i64, usize, u32)]) -> Res<Vec<Hit>> {
        let mut out: Vec<Hit> = l.iter().map(|x| (x.0, String::new(), String::new())).collect();
        for (s, seg) in self.spans.iter().enumerate() {
            let mine: Vec<usize> = (0..l.len()).filter(|i| l[*i].1 == s).collect();
            for (which, col) in [&seg.span, &seg.trace].into_iter().enumerate() {
                let ords = mine.iter().map(|i| col.ords().first(l[*i].2).ok_or("a span has no id")).collect::<Result<Vec<_>, _>>()?;
                for (i, id) in mine.iter().zip(strings(col, &ords)?) { if which == 0 { out[*i].1 = id } else { out[*i].2 = id } }
            }
        }
        Ok(out)
    }

    /// The ids and two facts of the document of a row. None: it was deleted.
    pub fn hit(&self, pack: usize, row: u32) -> Res<Option<(Hit, [u64; 2])>> {
        let x = &self.packs[pack];
        if x.live.as_ref().is_some_and(|l| !l.has(row as usize)) { return Ok(None) }
        let (seg, doc) = self.place(x, row);
        let s = &self.spans[seg];
        let tokens = [0, 1].map(|i| s.tokens[i].first(doc).unwrap_or(0));
        Ok(self.ids(&[(s.start.first(doc).ok_or("a span has no start")?, seg, doc)])?.pop().map(|h| (h, tokens)))
    }

    /// The newest spans that match, after a place. The packs and in them the frames go from new to old, and it ends
    /// when nothing left can be as new as the worst row that is kept. A row with the time of that one is kept too.
    pub fn newest(&self, f: &Filter, limit: usize, after: Option<&After>) -> Res<Vec<Hit>> {
        let a = self.asked(f, None)?;
        let q = SearchQuery { filter: f.clone(), sort: Sort::Newest, limit: limit + after.map_or(0, |a| a.n), cursor: after.map(|a| a.cursor("spans")), ..Default::default() };
        let mut all: Vec<Hit> = self.store.search_query(&q)?.spans.into_iter().map(|s| (s.started_at, s.span_id, s.trace_id)).collect();
        let want = q.limit;
        let mut kept: Vec<(i64, usize, u32)> = vec![]; // rows of packs at or after the place
        let mut worst: Option<i64> = None;
        let mut order_of: Vec<usize> = (0..self.packs.len()).collect();
        order_of.sort_by_key(|i| std::cmp::Reverse(self.packs[*i].times.1));
        for i in order_of {
            let x = &self.packs[i];
            if limit == 0 || worst.is_some_and(|w| x.times.1 < w) { break }
            let Some(r) = self.rows(x, &a.parts, a.inside[i].as_ref(), THREADS)? else { continue };
            let mut any = r.sure.clone();
            any.or(&r.may);
            let p = &x.pack;
            let mut frames = Snap::frames(p, &any);
            frames.retain(|f| after.is_none_or(|a| p.frames[*f].earliest <= a.time));
            frames.sort_by_key(|f| std::cmp::Reverse(p.frames[*f].latest));
            let (mut at, mut step) = (0, 1);
            while at < frames.len() && worst.is_none_or(|w| p.frames[frames[at]].latest >= w) {
                let part = &frames[at..frames.len().min(at + step)];
                (at, step) = (at + part.len(), (step * 2).min(64));
                let open: Vec<usize> = part.iter().copied().filter(|f| { let r2 = p.frame_rows(*f); r.may.any(r2.start, r2.end) }).collect();
                let found: Vec<u32> = par(open.len(), THREADS.min(1 + open.len() / 3), |k| self.look(p, &a.parts, &r, open[k], &r.may)).into_iter().collect::<Res<Vec<_>>>()?.concat();
                let sure = part.iter().flat_map(|f| { let r2 = p.frame_rows(*f); r.sure.iter(r2.start, r2.end) }).map(|r| r as u32);
                for row in sure.chain(found) {
                    let (seg, doc) = self.place(x, row);
                    let t = self.spans[seg].start.first(doc).ok_or("a span has no start")?;
                    if worst.is_some_and(|w| t < w) { continue }
                    if let Some(a) = after {
                        if t > a.time { continue }
                        if t == a.time { let h = &self.ids(&[(t, seg, doc)])?[0]; if (&h.1, &h.2) < (&a.id, &a.id2) { continue } }
                    }
                    kept.push((t, seg, doc));
                }
                if kept.len() >= want {
                    kept.select_nth_unstable_by_key(want - 1, |x| std::cmp::Reverse(x.0));
                    let w = kept[want - 1].0;
                    kept.retain(|x| x.0 >= w);
                    worst = Some(w);
                }
            }
        }
        all.extend(self.ids(&kept)?);
        all.sort_by(order);
        if let Some(a) = after { let done = all.iter().take(a.n).take_while(|h| (h.0, &h.1, &h.2) == (a.time, &a.id, &a.id2)).count(); all.drain(..done); }
        all.truncate(limit);
        Ok(all)
    }

    /// The exact number of traces that meet `of` and have a span that matches, and the newest of them after a place:
    /// (start, id). A trace counts once, wherever its rows are; its start is the one of its summary now.
    pub fn traces(&self, of: &TraceFilter, f: &Filter, limit: usize, after: Option<&After>) -> Res<(u64, Vec<(i64, String)>)> {
        let listed = self.traces_with(of)?;
        let q = self.asked(f, listed.as_ref().map(|l| &l.1))?;
        let rows = self.all_rows(&q)?;
        let mut nums = Bits::new(self.most as usize + 1);
        // Only a run with no sure row opens its frame.
        let mut want = vec![];
        for ((x, r), inside) in self.packs.iter().zip(&rows).zip(&q.inside) {
            let p = &x.pack;
            let mut open = Bits::new(p.rows());
            let Some(r) = r else { want.push(open); continue };
            let runs = q.parts.len() == 1 && r.parts[0].runs;
            for i in 0..p.runs() {
                let at = p.run_rows(i);
                // With only the runs known, a row that is not inside can be the one that matches.
                let whole = || inside.as_ref().is_none_or(|l| l.iter(at.start, at.end).count() == at.len());
                if r.sure.any(at.start, at.end) || (runs && r.may.any(at.start, at.end) && whole()) { nums.set(x.nums[i].ok_or("a run with a live row has no number")? as usize) } else { r.may.iter(at.start, at.end).for_each(|x| open.set(x)) }
            }
            want.push(open);
        }
        for (i, l) in self.look_all(&q.parts, &rows, &want)? {
            let x = &self.packs[i];
            for row in l { nums.set(x.nums[x.pack.run_of(row as usize)].ok_or("a run with a live row has no number")? as usize) }
        }
        let any = TraceQuery { filter: of.clone(), any_span: vec![f.clone()], ..Default::default() };
        let live = self.store.find_traces(&TraceQuery { limit: if limit == 0 { 0 } else { limit + 1 }, cursor: after.map(|a| a.cursor("traces")), ..any.clone() })?;
        let (mut total, mut top, mut both) = (live.count, vec![], vec![]);
        for (s, seg) in self.traces.iter().enumerate() {
            for doc in 0..seg.docs {
                let Some(n) = seg.num.first(doc).filter(|n| nums.has(*n as usize)) else { continue };
                if seg.alive.as_ref().is_some_and(|a| a.is_deleted(doc)) { continue }
                let Some(t) = seg.start.first(doc) else { continue };
                total += 1;
                if after.is_none_or(|a| t <= a.time) { top.push((t, s, doc)) }
                if self.mixed.contains(&n) { both.push((t, s, doc)) }
            }
        }
        if !both.is_empty() && live.count > 0 {
            // A trace that matches in the packs and in the live rows is in both numbers.
            let ids: HashSet<String> = self.store.find_trace_ids(&TraceQuery { limit: live.count as usize, ..any })?.trace_ids.into_iter().collect();
            total -= self.trace_ids(&both)?.iter().filter(|t| ids.contains(&t.1)).count() as u64;
        }
        if limit == 0 { return Ok((total, vec![])) }
        // The rows that can be on the page: as many as it has, every one with the time of the last, and those with the
        // time of the place, whose ids say if they come after it.
        let mut page: Vec<(i64, String)> = live.traces.into_iter().map(|t| (t.started_at, t.trace_id)).collect();
        let edge = |t: i64| after.is_some_and(|a| a.time == t);
        let later = top.iter().filter(|x| !edge(x.0)).count();
        if later > limit {
            let mut times: Vec<i64> = top.iter().filter(|x| !edge(x.0)).map(|x| x.0).collect();
            times.select_nth_unstable_by_key(limit - 1, |t| std::cmp::Reverse(*t));
            let w = times[limit - 1];
            top.retain(|x| x.0 >= w || edge(x.0));
        }
        page.extend(self.trace_ids(&top)?);
        page.sort_by(|a, b| (b.0, &a.1).cmp(&(a.0, &b.1)));
        page.dedup();
        if let Some(a) = after { page.retain(|x| x.0 < a.time || x.1 > a.id) }
        page.truncate(limit);
        Ok((total, page))
    }
    /// (start, segment, document) of summaries -> (start, id), in no order.
    fn trace_ids(&self, l: &[(i64, usize, u32)]) -> Res<Vec<(i64, String)>> {
        let mut out = vec![];
        for (s, seg) in self.traces.iter().enumerate() {
            let mine: Vec<_> = l.iter().filter(|x| x.1 == s).collect();
            if mine.is_empty() { continue }
            let id = seg.id.as_ref().ok_or("a trace has no id")?;
            let ords = mine.iter().map(|x| id.ords().first(x.2).ok_or("a trace has no id")).collect::<Result<Vec<_>, _>>()?;
            out.extend(mine.iter().map(|x| x.0).zip(strings(id, &ords)?));
        }
        Ok(out)
    }
}

/// Are all rows of `may` that are inside in two frames?
fn few(p: &Pack, may: &Bits, inside: Option<&Bits>) -> bool {
    let next = |mut r: usize| loop { r = may.next(r)?; if inside.is_none_or(|i| i.has(r)) { return Some(r) } r += 1 };
    let after = |r: usize| p.frame_rows(p.frame_of(r)).end;
    next(0).is_none_or(|a| next(after(a)).is_none_or(|b| next(after(b)).is_none()))
}
/// The word to look for first in a text: the rarest one with an ASCII needle. `have`: how many rows have each word.
fn anchor(needs: &[Need], have: impl Fn(usize) -> Option<u64>) -> Option<usize> {
    let len = |i: usize| crate::scan::needle(&needs[i].word).map(str::len);
    (0..needs.len()).filter(|i| have(*i).is_some() && len(*i).is_some()).min_by_key(|i| { let n = len(*i).unwrap_or(0); ((n < 3) as u8, have(*i), usize::MAX - n) })
}
/// The rows of the popular blocks that have the part.
fn popular(p: &Pack, part: &Part, anchor: Option<usize>, may: &Bits) -> Bits {
    let (mut sure, mut f) = (Bits::new(p.rows()), Finder::new(&part.needs, anchor));
    for (special, text, rows) in &p.popular { if f.text(text.as_bytes(), *special) { sure.or(rows) } }
    sure.and(may);
    sure
}
/// The rule of one requirement on one word (scan_stream.rs `Matcher::token`).
fn fits(n: &Need, w: &str) -> bool {
    match (n.before, n.after) {
        (true, true) => w.contains(&*n.word),
        (true, false) => w.ends_with(&*n.word),
        (false, true) => w.starts_with(&*n.word),
        (false, false) => w == &*n.word,
    }
}
/// The strings of a column, each block of its dictionary read once.
fn strings(c: &StrColumn, ords: &[u64]) -> Res<Vec<String>> {
    let mut sorted = ords.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut got = Vec::with_capacity(sorted.len());
    c.dictionary().sorted_ords_to_term_cb(&sorted, |b| got.push(String::from_utf8_lossy(b).into_owned()))?;
    if got.len() != sorted.len() { return bad("an id of a column is not in its dictionary") }
    let m: HashMap<u64, String> = sorted.into_iter().zip(got).collect();
    Ok(ords.iter().map(|o| m[o].clone()).collect())
}
