//! Gate 3d (ANU-72; docs/DESIGN-PIECES.md "Gate 3d", D246 to D249, D280, D281): a trace that was not in the writer's
//! cache learns its tables again from its committed documents, at the first write of a commit to it. Four phases, and
//! nothing is given to the writer before the last: a load that is refused leaves nothing behind, and the trace then
//! does not share, as before gate 3d (whole texts, row 2).
//!
//! A. Admission, from columns only: the facts of the spans with their piece parts, the counts, the projection of the
//!    memory (D249); refused over a limit.
//! B. Identities, from the stored own values, one document at a time: an entry for each own piece with the identity a
//!    write of now gives the same (masked) bytes in the hour of ITS document, GLUED from the gap bits, and the hash
//!    of each own-only text.
//! C. Recipes, from their runs, never kept as a list: POINTED for a number that another document points to (not for
//!    one of the document's own, D159), and the hash of each text with a recipe. An owner after its pointer in the
//!    order of the index was learned in B.
//! D. The caller publishes the facts and the tables together.
//!
//! The load never makes an hour PLAIN (D280): `Hour::Plain` means "rebuilt, or dirty and to be rebuilt", and a whole
//! text in an hour says nothing about the pieces next to it. Every hour with a live document gets a table.

use tantivy::schema::Value;
use tantivy::{DocAddress, DocSet, Searcher, TantivyDocument, TERMINATED};

use crate::cut::{run_of, PieceHasher};
use crate::plan::Tables;
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::trace::{FactColumns, SpanFact};

/// What a load may take (D248). `fail_after`: a test hook (`testing::LOAD_LIMITS`): refuse as a doubt once this many
/// stored documents were read and learned (0: never).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Spans + own pieces / 8: the weight of the trace in the cache (`FactCache`) may not pass this.
    pub cache: usize,
    pub table: usize,
    /// Recipe numbers (runs counted out, not into memory).
    pub recipe: u64,
    /// The projection of D249.
    pub bytes: u64,
    /// Own text read and hashed.
    pub text: u64,
    pub fail_after: u64,
}

/// The default limits of D248 but the two of the store (`trace_cache_spans`, the table limit).
pub(crate) const LOAD_RECIPE: u64 = 4 << 20;
pub(crate) const LOAD_BYTES: u64 = 32 << 20;
pub(crate) const LOAD_TEXT: u64 = 64 << 20;

/// The projection of D249: bytes for a span of facts, an entry with an identity, an own run (its `texts` entry and
/// the map run -> document), a recipe run, a text with a recipe (its end bytes until phase C).
const SPAN_BYTES: u64 = 450;
const ENTRY_BYTES: u64 = 335;
const RUN_BYTES: u64 = 75;
const RECIPE_RUN_BYTES: u64 = 16;
const END_BYTES: u64 = 256;

#[derive(Debug, PartialEq)]
pub(crate) enum Refused {
    /// A limit of D248.
    Limit,
    /// A doubt: an own count that is not the count of the values, a number with two live owners, a pointer with no
    /// entry in its hour, an own run that is not one run, or an error of a read.
    Doubt,
}

pub(crate) struct Loaded {
    pub facts: Vec<SpanFact>,
    pub tables: Tables,
    /// The projection of phase A (charged to `uncommitted_bytes`).
    pub bytes: u64,
}

/// What loads did: [stored documents read, own text bytes hashed, recipe numbers visited, own pieces learned].
#[derive(Default)]
pub(crate) struct Work {
    pub docs: u64,
    pub hashed: u64,
    pub recipe: u64,
    pub learned: u64,
}

/// One live document of the trace (phase A).
struct Doc {
    at: DocAddress,
    hour: i64,
    /// For the input and the output: the own run (first, count), the values of `o_*`, the values of `r_*` (runs).
    own: [(u64, u32); 2],
    o: [Vec<u64>; 2],
    recipe: [Vec<u64>; 2],
}

/// Loads the trace `trace_id` from the searcher of the last commit. Err: an error of a read (the caller refuses the
/// load as a doubt). Ok(Err): refused.
pub(crate) fn load(s: &Searcher, fs: &Fields, hasher: &PieceHasher, trace_id: &str, lim: &Limits, work: &mut Work) -> tantivy::Result<Result<Loaded, Refused>> {
    // A. Admission.
    let (mut facts, mut docs) = (Vec::new(), Vec::new());
    for (ord, seg) in s.segment_readers().iter().enumerate() {
        let inv = seg.inverted_index(fs.trace_id)?;
        let Some(info) = inv.terms().get(trace_id.as_bytes())? else { continue };
        let mut postings = inv.read_postings_from_terminfo(&info, tantivy::schema::IndexRecordOption::Basic)?;
        let cols = FactColumns::open(seg)?;
        let ff = seg.fast_fields();
        let col = |i: usize| ff.u64(f::PIECE_COLUMNS[i]);
        let (p, o, r) = ([col(0)?, col(1)?], [col(2)?, col(3)?], [col(4)?, col(5)?]);
        let mut doc = postings.doc();
        while doc != TERMINATED {
            if !seg.is_deleted(doc) {
                let mut fact = cols.fact(doc)?;
                let mut own = [(0u64, 0u32); 2];
                for w in 0..2 {
                    // The own numbers of a text follow each other: one run, held in column values of at most 256.
                    for v in p[w].values_for_doc(doc) {
                        let run = run_of(v);
                        match own[w] {
                            (_, 0) => own[w] = (run.start, (run.end - run.start) as u32),
                            (first, n) if first + n as u64 == run.start => own[w].1 += (run.end - run.start) as u32,
                            _ => return Ok(Err(Refused::Doubt)),
                        }
                    }
                }
                fact.pieces = Some(Box::new(own));
                let hour = fact.started_at.div_euclid(HOUR_MS);
                docs.push(Doc {
                    at: DocAddress::new(ord as u32, doc),
                    hour,
                    own,
                    o: [o[0].values_for_doc(doc).collect(), o[1].values_for_doc(doc).collect()],
                    recipe: [r[0].values_for_doc(doc).collect(), r[1].values_for_doc(doc).collect()],
                });
                facts.push(fact);
            }
            doc = postings.advance();
        }
    }
    let own: u64 = docs.iter().flat_map(|d| d.own).map(|(_, n)| n as u64).sum();
    let runs = docs.iter().flat_map(|d| d.own).filter(|(_, n)| *n > 0).count() as u64;
    let recipe_runs: u64 = docs.iter().flat_map(|d| d.recipe.iter()).map(|r| r.len() as u64).sum();
    let recipe: u64 = docs.iter().flat_map(|d| d.recipe.iter()).flatten().map(|v| run_of(*v).end - run_of(*v).start).sum();
    let with_recipe = docs.iter().flat_map(|d| d.recipe.iter()).filter(|r| !r.is_empty()).count() as u64;
    let bytes = facts.len() as u64 * SPAN_BYTES + own * ENTRY_BYTES + runs * RUN_BYTES + recipe_runs * RECIPE_RUN_BYTES + with_recipe * END_BYTES;
    if facts.len() + (own / 8) as usize > lim.cache || own > lim.table as u64 || recipe > lim.recipe || bytes > lim.bytes {
        return Ok(Err(Refused::Limit));
    }
    // B. Identities.
    let mut tables = Tables::new(lim.table);
    let mut ends: Vec<(usize, usize, String)> = Vec::new(); // (doc, text, end bytes) of a text with a recipe and own pieces
    let (mut text, fields) = (0u64, [fs.input, fs.output]);
    for (k, d) in docs.iter().enumerate() {
        tables.hour(d.hour);
        if d.own.iter().all(|(_, n)| *n == 0) {
            continue;
        }
        let doc: TantivyDocument = s.doc(d.at)?;
        work.docs += 1;
        for w in (0..2).filter(|w| d.own[*w].1 > 0) {
            let (first, n) = d.own[w];
            let values: Vec<&str> = doc.get_all(fields[w]).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).collect();
            if values.len() != n as usize || d.o[w].len() != n as usize {
                return Ok(Err(Refused::Doubt));
            }
            let mut ids = Vec::with_capacity(values.len());
            for (i, v) in values.iter().enumerate() {
                text += str::len(v) as u64;
                let id = hasher.piece(d.hour, str::as_bytes(v));
                // Glued: the next own piece follows with no gap (`o_*`: position << 1 | gap).
                if !tables.learn(d.hour, first + i as u64, id, i + 1 < values.len() && d.o[w][i] & 1 == 0) {
                    return Ok(Err(Refused::Doubt));
                }
                ids.push(id);
            }
            work.hashed += values.iter().map(|v| str::len(v) as u64).sum::<u64>();
            work.learned += n as u64;
            let end = doc.get_first(fs.r_end[w]).and_then(|v| v.as_str()).unwrap_or("");
            if d.recipe[w].is_empty() {
                tables.learn_text(d.hour, first, hasher.text(&ids, end.as_bytes()));
            } else {
                ends.push((k, w, end.to_string()));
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
    for d in &docs {
        let mine = |n: u64| d.own.iter().any(|&(first, c)| n >= first && n < first + c as u64);
        for w in 0..2 {
            for n in d.recipe[w].iter().flat_map(|v| run_of(*v)) {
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
    for (k, w, end) in ends {
        let d = &docs[k];
        let n: u64 = d.recipe[w].iter().map(|v| run_of(*v).end - run_of(*v).start).sum();
        let ids = d.recipe[w].iter().flat_map(|v| run_of(*v)).map(|n| tables.id(d.hour, n).expect("every number of a recipe has its entry (above)"));
        tables.learn_text(d.hour, d.own[w].0, hasher.text_of(n as usize, ids, end.as_bytes()));
    }
    Ok(Ok(Loaded { facts, tables, bytes }))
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
