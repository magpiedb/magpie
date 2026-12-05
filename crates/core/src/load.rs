//! Gate 3d (ANU-72; docs/DESIGN-PIECES.md "Gate 3d", D246 to D249, D280, D281): a trace that was not in the writer's
//! cache learns its tables again from its committed documents, at the first write of a commit to it. Four phases, and
//! nothing is given to the writer before the last: a load that is refused leaves nothing behind, and the trace then
//! does not share, as before gate 3d (whole texts, row 2).
//!
//! A. Admission, from columns only, in two passes. The first keeps nothing but a count for each hour: it counts the
//!    spans, the own pieces, the recipe numbers and the bytes the load will hold (D249: the strings and tags of each
//!    fact, every list with its room, the table of each hour made with room for exactly its entries), and refuses
//!    at the first span that takes a count over its limit. The second makes the facts, in a list with room for
//!    exactly them, and their running summary, checked before each span.
//! B. Identities, from the stored own values, one document at a time: an entry for each own piece with the identity a
//!    write of now gives the same (masked) bytes in the hour of ITS document, GLUED from the gap bits, and the hash
//!    of each own-only text.
//! C. Recipes, from their runs in the columns (read again, never kept): POINTED for a number that another document
//!    points to (not for one of the document's own, D159), and the hash of each text with a recipe. An owner after
//!    its pointer in the order of the index was learned in B.
//! D. The caller publishes the facts and the tables together (`store::publish`) and charges what they hold.
//!
//! Memory (D249): what a load holds at once is at most `Loaded::peak`, and that is at most the byte limit, but for
//! one stored document at a time in phase B (its fields, its values, the identities of its pieces), the strings of
//! one span while the first pass counts them, and what the reader holds of its own (blocks, column handles).
//!
//! The load never makes an hour PLAIN (D280): `Hour::Plain` means "rebuilt, or dirty and to be rebuilt", and a whole
//! text in an hour says nothing about the pieces next to it. Every hour with a live document gets a table.

use std::collections::HashMap;

use tantivy::columnar::{Column, ColumnValues};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{DocAddress, DocId, DocSet, Searcher, TantivyDocument, TERMINATED};

use crate::cut::{run_of, PieceHasher};
use crate::plan::{hour_bytes, hours_bytes, Tables};
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::trace::{FactColumns, Running, SpanFact};

/// What a load may take (D248). `fail_after`: a test hook (`testing::LOAD_LIMITS`): refuse as a doubt once this many
/// stored documents were read and learned (0: never).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Spans + own pieces / 8: the weight of the trace in the cache (`FactCache`) may not pass this.
    pub cache: usize,
    pub table: usize,
    /// Recipe numbers (runs counted out, not into memory).
    pub recipe: u64,
    /// The bytes the load holds at once (D249).
    pub bytes: u64,
    /// Own text read and hashed.
    pub text: u64,
    pub fail_after: u64,
}

/// The default limits of D248 but the two of the store (`trace_cache_spans`, the table limit).
pub(crate) const LOAD_RECIPE: u64 = 4 << 20;
pub(crate) const LOAD_BYTES: u64 = 32 << 20;
pub(crate) const LOAD_TEXT: u64 = 64 << 20;

/// At most the bytes of the box of the summary and places of a big trace (`store::Big`; its table of places is
/// counted apart). `store.rs` checks it when it is built.
pub(crate) const BIG_BYTES: usize = 1024;

/// The heap bytes of a `HashMap` or `HashTable` (hashbrown) with room for `cap` items of `item` bytes, an upper
/// bound: its buckets (16 for fewer than 15 items, else the power of two at or above 8/7 of them), a control byte a
/// bucket and a group more, and the alignment. 0 for no room: no allocation.
pub(crate) fn table_bytes(cap: usize, item: usize) -> usize {
    if cap == 0 {
        return 0;
    }
    let buckets = if cap < 15 { 16 } else { (cap * 8 / 7).next_power_of_two() };
    buckets * (item + 1) + 32
}

#[derive(Debug, PartialEq)]
pub(crate) enum Refused {
    /// A limit of D248.
    Limit,
    /// A doubt: an own count that is not the count of the values, a number with two live owners, a pointer with no
    /// entry in its hour, an own run that is not one run, or an error of a read.
    Doubt,
}

pub(crate) struct Loaded {
    /// The facts, in the order of the index, in a list with room for exactly them (the cache takes it as it is).
    pub slots: Vec<Option<SpanFact>>,
    /// Their running summary.
    pub sum: Running,
    pub tables: Tables,
    /// The most that any check of the load asked for (D249): what it held at once, and will hold when the summary
    /// of the last commit is made from `sum` (`store::publish`). A limit of this many bytes admits it again.
    pub peak: usize,
    /// The count of the step of publication: what the load holds when it returns, and what its summary takes while
    /// it is made. Publication must hold no more (the tests compare with this, not with `peak`: a check of the second
    /// pass asks for room for a moment that publication does not use).
    #[cfg_attr(not(test), allow(dead_code))] // read by the unit tests only: a build without them must not warn
    pub publish: usize,
}

/// What loads did: [stored documents read, own text bytes hashed, recipe numbers visited, own pieces learned], and
/// the live documents that a first pass looked at.
#[derive(Default)]
pub(crate) struct Work {
    pub docs: u64,
    pub hashed: u64,
    pub recipe: u64,
    pub learned: u64,
    pub visited: u64,
}

/// A segment that holds the trace: its fact columns and the piece columns (`p_*`, `o_*`, `r_*` of the input and
/// the output).
struct Seg {
    ord: u32,
    facts: FactColumns,
    p: [Column<u64>; 2],
    o: [Column<u64>; 2],
    r: [Column<u64>; 2],
}

/// A live document with own pieces or a recipe (phases B and C).
struct Doc {
    /// Its place in the list of segments that hold the trace.
    seg: u32,
    doc: DocId,
    hour: i64,
    /// For the input and the output: the own run (first, count), and if it has a recipe.
    own: [(u64, u32); 2],
    recipe: [bool; 2],
}

/// The end bytes of a text with a recipe and own pieces, until phase C hashes it.
struct End {
    doc: u32,
    w: u8,
    end: Box<str>,
}

/// An entry of the counts of an hour in the first pass: (own pieces, texts with own pieces).
const COUNT_ITEM: usize = size_of::<(i64, (usize, usize))>();

/// The own run of the input and of the output (first, count), from the values of `p_*`: the own numbers of a text
/// follow each other, held in column values of at most 256. None: not one run.
fn own_of(p: &[Column<u64>; 2], doc: DocId) -> Option<[(u64, u32); 2]> {
    let mut own = [(0u64, 0u32); 2];
    for w in 0..2 {
        for v in p[w].values_for_doc(doc) {
            let run = run_of(v);
            match own[w] {
                (_, 0) => own[w] = (run.start, (run.end - run.start) as u32),
                (first, n) if first + n as u64 == run.start => own[w].1 += (run.end - run.start) as u32,
                _ => return None,
            }
        }
    }
    Some(own)
}

/// `f` for each live document of the trace in the segment `ord`, in the order of the index, until it refuses.
fn each_live(s: &Searcher, fs: &Fields, ord: u32, trace_id: &str, mut f: impl FnMut(DocId) -> tantivy::Result<Option<Refused>>) -> tantivy::Result<Option<Refused>> {
    let seg = s.segment_reader(ord);
    let inv = seg.inverted_index(fs.trace_id)?;
    let Some(info) = inv.terms().get(trace_id.as_bytes())? else { return Ok(None) };
    let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
    let mut doc = postings.doc();
    while doc != TERMINATED {
        if !seg.is_deleted(doc) {
            if let Some(r) = f(doc)? {
                return Ok(Some(r));
            }
        }
        doc = postings.advance();
    }
    Ok(None)
}

/// Loads the trace `trace_id` from the searcher of the last commit. Err: an error of a read (the caller refuses the
/// load as a doubt). Ok(Err): refused.
pub(crate) fn load(s: &Searcher, fs: &Fields, hasher: &PieceHasher, trace_id: &str, lim: &Limits, work: &mut Work) -> tantivy::Result<Result<Loaded, Refused>> {
    let mut segs = Vec::new();
    for (ord, seg) in s.segment_readers().iter().enumerate() {
        if seg.inverted_index(fs.trace_id)?.terms().get(trace_id.as_bytes())?.is_some() {
            let ff = seg.fast_fields();
            let col = |i: usize| ff.u64(f::PIECE_COLUMNS[i]);
            segs.push(Seg { ord: ord as u32, facts: FactColumns::open(seg)?, p: [col(0)?, col(1)?], o: [col(2)?, col(3)?], r: [col(4)?, col(5)?] });
        }
    }
    // A, the first pass: counts, and nothing kept but the counts of each hour. `need`: the bytes of the facts (the
    // list and each fact), of the lists of phases B and C, of the tables, and of the places of a big trace.
    let (mut spans, mut own, mut recipe, mut docs, mut ends, mut heap, mut need) = (0usize, 0u64, 0u64, 0usize, 0usize, 0usize, BIG_BYTES);
    // The most that any check below asked for (`Loaded::peak`).
    let mut most = 0usize;
    let mut hours: HashMap<i64, (usize, usize)> = HashMap::new();
    let mut buf = String::new();
    for sg in &segs {
        let refused = each_live(s, fs, sg.ord, trace_id, |doc| {
            work.visited += 1;
            let Some(o) = own_of(&sg.p, doc) else { return Ok(Some(Refused::Doubt)) };
            let n = (o[0].1 + o[1].1) as usize;
            let mut with_recipe = [false; 2];
            for (w, has) in with_recipe.iter_mut().enumerate() {
                for v in sg.r[w].values_for_doc(doc) {
                    let run = run_of(v);
                    recipe += run.end - run.start;
                    *has = true;
                }
            }
            let fact = sg.facts.fact_bytes(doc, &mut buf)? + size_of::<[(u64, u32); 2]>();
            let hour = sg.facts.started_at(doc).div_euclid(HOUR_MS);
            let texts = o.iter().filter(|(_, c)| *c > 0).count();
            let with_end = (0..2).filter(|w| o[*w].1 > 0 && with_recipe[*w]).count();
            let has_pieces = n > 0 || with_recipe.iter().any(|x| *x);
            spans += 1;
            own += n as u64;
            heap += fact;
            docs += usize::from(has_pieces);
            ends += with_end;
            let had = hours.get(&hour).copied();
            let (e, t) = had.unwrap_or_default();
            need += size_of::<Option<SpanFact>>() + fact + if has_pieces { size_of::<Doc>() } else { 0 } + with_end * size_of::<End>();
            need += hour_bytes(e + n, t + texts) - hour_bytes(e, t);
            need += table_bytes(spans, size_of::<usize>()) - table_bytes(spans - 1, size_of::<usize>());
            if had.is_none() {
                need += hours_bytes(hours.len() + 1) - hours_bytes(hours.len());
            }
            // The counts of the hours, and their growth if this hour is new and they are full.
            let grow = if had.is_none() && hours.len() == hours.capacity() { table_bytes(2 * hours.capacity() + 1, COUNT_ITEM) } else { 0 };
            let counts = table_bytes(hours.capacity(), COUNT_ITEM) + grow;
            most = most.max(need + counts);
            if spans + (own / 8) as usize > lim.cache || own > lim.table as u64 || recipe > lim.recipe || (need + counts) as u64 > lim.bytes {
                return Ok(Some(Refused::Limit));
            }
            hours.insert(hour, (e + n, t + texts));
            Ok(None)
        })?;
        if let Some(r) = refused {
            return Ok(Err(r));
        }
    }
    // A, the second pass: the facts and their running summary.
    let fixed = need + table_bytes(hours.capacity(), COUNT_ITEM);
    let mut slots: Vec<Option<SpanFact>> = Vec::with_capacity(spans);
    let mut list: Vec<Doc> = Vec::with_capacity(docs);
    let (mut sum, mut made) = (Running::default(), 0usize);
    for (k, sg) in segs.iter().enumerate() {
        let refused = each_live(s, fs, sg.ord, trace_id, |doc| {
            let Some(o) = own_of(&sg.p, doc) else { return Ok(Some(Refused::Doubt)) };
            if slots.len() == spans {
                return Ok(Some(Refused::Doubt)); // more live documents than the first pass saw: one searcher, never
            }
            let mut fact = sg.facts.fact(doc)?;
            fact.pieces = Some(Box::new(o));
            made += fact.heap_bytes();
            let at_most = fixed + sum.heap_bytes() + sum.add_bound(&fact);
            most = most.max(at_most);
            if at_most as u64 > lim.bytes {
                return Ok(Some(Refused::Limit));
            }
            sum.add(&fact);
            let with_recipe = [0, 1].map(|w| !sg.r[w].index.value_row_ids(doc).is_empty());
            if o.iter().any(|(_, c)| *c > 0) || with_recipe.iter().any(|x| *x) {
                list.push(Doc { seg: k as u32, doc, hour: fact.started_at.div_euclid(HOUR_MS), own: o, recipe: with_recipe });
            }
            slots.push(Some(fact));
            Ok(None)
        })?;
        if let Some(r) = refused {
            return Ok(Err(r));
        }
    }
    // The facts are what the first pass counted, byte for byte (`FactColumns::fact_bytes`).
    if slots.len() != spans || list.len() != docs || made != heap {
        return Ok(Err(Refused::Doubt));
    }
    // Copies of one span on a pick (a `write` retried, D140): the summary of publication would hold whole copies
    // of the span that no count here bounds (the re-review of F79). Refused before it is made: the trace does not
    // share in this commit, and the commit makes its summary as for any trace that is not in the cache.
    if sum.tied() {
        return Ok(Err(Refused::Limit));
    }
    let mut tables = Tables::with_hours(lim.table, hours.len());
    for (&hour, &(e, t)) in &hours {
        tables.reserve(hour, e, t);
    }
    drop(hours);
    // B. Identities.
    let kept = fixed + sum.heap_bytes();
    let mut with_ends: Vec<End> = Vec::with_capacity(ends);
    let (mut text, mut end_bytes, fields) = (0u64, 0usize, [fs.input, fs.output]);
    for (k, d) in list.iter().enumerate() {
        if d.own.iter().all(|(_, n)| *n == 0) {
            continue;
        }
        let sg = &segs[d.seg as usize];
        let doc: TantivyDocument = s.doc(DocAddress::new(sg.ord, d.doc))?;
        work.docs += 1;
        for w in (0..2).filter(|w| d.own[*w].1 > 0) {
            let (first, n) = d.own[w];
            let values: Vec<&str> = doc.get_all(fields[w]).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).collect();
            let gaps: Vec<u64> = sg.o[w].values_for_doc(d.doc).collect();
            if values.len() != n as usize || gaps.len() != n as usize {
                return Ok(Err(Refused::Doubt));
            }
            let mut ids = Vec::with_capacity(values.len());
            for (i, v) in values.iter().enumerate() {
                text += str::len(v) as u64;
                let id = hasher.piece(d.hour, str::as_bytes(v));
                // Glued: the next own piece follows with no gap (`o_*`: position << 1 | gap).
                if !tables.learn(d.hour, first + i as u64, id, i + 1 < values.len() && gaps[i] & 1 == 0) {
                    return Ok(Err(Refused::Doubt));
                }
                ids.push(id);
            }
            work.hashed += values.iter().map(|v| str::len(v) as u64).sum::<u64>();
            work.learned += n as u64;
            let end = doc.get_first(fs.r_end[w]).and_then(|v| v.as_str()).unwrap_or("");
            if !d.recipe[w] {
                tables.learn_text(d.hour, first, hasher.text(&ids, end.as_bytes()));
            } else {
                end_bytes += end.len();
                most = most.max(kept + end_bytes);
                if (kept + end_bytes) as u64 > lim.bytes {
                    return Ok(Err(Refused::Limit));
                }
                with_ends.push(End { doc: k as u32, w: w as u8, end: end.into() });
            }
        }
        if text > lim.text {
            return Ok(Err(Refused::Limit));
        }
        if lim.fail_after > 0 && work.docs >= lim.fail_after {
            return Ok(Err(Refused::Doubt)); // the test hook: a refusal after entries were made
        }
    }
    // C. Recipes: POINTED, then the hashes of the texts with a recipe and own pieces.
    for d in &list {
        let sg = &segs[d.seg as usize];
        let mine = |n: u64| d.own.iter().any(|&(first, c)| n >= first && n < first + c as u64);
        for w in (0..2).filter(|w| d.recipe[*w]) {
            for n in sg.r[w].values_for_doc(d.doc).flat_map(run_of) {
                work.recipe += 1;
                if mine(n) {
                    if tables.id(d.hour, n).is_none() {
                        return Ok(Err(Refused::Doubt));
                    }
                } else if !tables.point(d.hour, n) {
                    return Ok(Err(Refused::Doubt)); // a pointer with no live owner in its hour
                }
            }
        }
    }
    for e in with_ends {
        let d = &list[e.doc as usize];
        let col = &segs[d.seg as usize].r[e.w as usize];
        let runs = col.index.value_row_ids(d.doc).map(|row| run_of(col.values.get_val(row)));
        let n: u64 = runs.clone().map(|r| r.end - r.start).sum();
        let ids = runs.flatten().map(|n| tables.id(d.hour, n).expect("every number of a recipe has its entry (above)"));
        tables.learn_text(d.hour, d.own[e.w as usize].0, hasher.text_of(n as usize, ids, e.end.as_bytes()));
    }
    // D. What the summary of the last commit takes while it is made (`store::publish`), after the end bytes went.
    let publish = fixed + sum.heap_bytes() + sum.summary_bound();
    if publish as u64 > lim.bytes {
        return Ok(Err(Refused::Limit));
    }
    let peak = most.max(publish);
    Ok(Ok(Loaded { slots, sum, tables, peak, publish }))
}

/// The allocator of the unit tests: it counts the bytes that each thread holds, and the most it held since a mark
/// (D249: the memory of a load is measured, not only projected). Per thread: other tests run at the same time. A
/// `realloc` is an `alloc`, a copy and a `dealloc` (the default of `GlobalAlloc`): both blocks count for a moment, as
/// they may in the system's allocator.
#[cfg(test)]
pub(crate) mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<isize> = const { Cell::new(0) };
        static PEAK: Cell<isize> = const { Cell::new(0) };
    }

    fn add(n: isize) {
        let _ = NOW.try_with(|c| {
            let v = c.get() + n;
            c.set(v);
            let _ = PEAK.try_with(|p| p.set(p.get().max(v)));
        });
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(l) };
            if !p.is_null() {
                add(l.size() as isize);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(l) };
            if !p.is_null() {
                add(l.size() as isize);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) };
            add(-(l.size() as isize));
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// The bytes this thread holds now (allocated here and not yet freed here), and makes it the peak.
    pub fn mark() -> isize {
        let now = NOW.with(Cell::get);
        PEAK.with(|p| p.set(now));
        now
    }

    /// (held now, the most held since the last `mark`), both minus `from`.
    pub fn since(from: isize) -> (isize, isize) {
        (NOW.with(Cell::get) - from, PEAK.with(Cell::get) - from)
    }
}
