//! The lists after ANU-132 against the lists before it (`list_reference.rs`), on random stores: every answer, count,
//! order, cursor and error must be the same. The work that the new ones save is counted in `tests/list_work.rs`.
//! `MAGPIE_LIST_SEEDS=400 cargo test --release -p magpiedb --lib list_tests` runs more seeds.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::*;
use crate::{DeleteTraces, Durability, Options, Score, Status};

struct Dir(std::path::PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("magpie-lists-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Numbers that look random and are the same in every run (splitmix64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize].clone()
    }
}

const USERS: [&str; 7] = ["u", "user-1", "user-10", "user-2", "ünï", "", "大"];

/// A trace id of a small pool, so that an id comes back after its trace was deleted. All kinds of order: ids that
/// start with another id, signs before letters, characters of 2 to 4 bytes.
fn trace_id(r: &mut Rng, long: bool) -> String {
    let n = r.below(60);
    match n % 6 {
        // Too long for the term dictionary: no build since the rule of `Span::check_ids` takes it.
        _ if long && r.chance(3) => {
            testing::OLD_IDS.set(true);
            "L".repeat(65_531 + n as usize % 2)
        }
        0 => "a".repeat(1 + n as usize / 6),
        1 => format!("{:032x}", Rng(n).next() as u128 * 0x1234_5678_9ABC_DEF1),
        2 => format!("t{n}"),
        3 => format!("t-{n:03}"),
        4 => format!("é{n}"),
        _ => format!("🪶\u{0}{n}"),
    }
}

const HOUR: i64 = 3_600_000;

fn span(r: &mut Rng, long: bool) -> Span {
    // 24 starts only: many ties.
    let mut s = Span::new(trace_id(r, long), format!("s{}", r.below(8)), r.pick(&["agent_run", "tool_call"]), 100 * HOUR + r.below(6) as i64 * HOUR + r.below(4) as i64);
    s.name = format!("name {}", r.below(4));
    s.user_id = r.chance(80).then(|| r.pick(&USERS).to_string());
    s.session_id = r.chance(60).then(|| format!("session {}", r.below(5)));
    s.parent_span_id = r.chance(30).then(|| format!("s{}", r.below(8)));
    s.status = if r.chance(20) { Status::Error } else { Status::Ok };
    s.input = if r.chance(20) { "a long text that comes again and again in a store with pieces on ".repeat(40) } else { format!("in {}", r.below(9)) };
    s
}

fn trace_query(r: &mut Rng) -> TraceQuery {
    let user = |r: &mut Rng| Some(if r.chance(5) { "nobody".to_string() } else { r.pick(&USERS).to_string() });
    let mut q = TraceQuery { limit: r.pick(&[0, 1, 2, 3, 7, 50, 1_000]), ..Default::default() };
    q.sort = if r.chance(50) { Sort::Newest } else { Sort::Oldest };
    q.preview_chars = r.pick(&[None, None, Some(5), Some(400)]);
    let f = &mut q.filter;
    match r.below(12) {
        0..=5 => f.user_id = user(r),
        6 => {}
        7 => f.session_id = Some(format!("session {}", r.below(6))),
        8 => f.trace_id = Some(trace_id(r, false)),
        9 => (f.user_id, f.from) = (user(r), Some((100 + r.below(6) as i64) * HOUR)),
        10 => f.not = Some(Box::new(TraceFilter { user_id: user(r), ..Default::default() })),
        _ => f.has_error = Some(r.chance(70)),
    }
    if r.chance(10) {
        q.any_span = vec![Filter { name: Some("name 1".into()), has_error: Some(false), ..Default::default() }];
    }
    if r.chance(10) {
        q.steps = vec![crate::Step { span: Filter { kind: Some("tool_call".into()), ..Default::default() }, ..Default::default() }];
    }
    q
}

/// The bounds for the next lists of this thread, so that the same small store takes every way: a short list, a list
/// on one thread, a list on the search threads; with the term files of all, none or some segments in memory, and as the system says.
fn bounds(r: &mut Rng) {
    testing::SPREAD_DOCS.set(r.pick(&[0, 0, SPREAD_DOCS]));
    let ways: [Option<fn(&SegmentReader) -> bool>; 5] = [Some(|_| true), Some(|_| true), Some(|_| false), Some(|seg| seg.max_doc() % 2 == 0), None];
    testing::TERM_FILES.set(r.pick(&ways));
    testing::SHORT_LIST.set(ShortList { docs: r.pick(&[0, 1, 5, 20, 4_096]), segments: r.pick(&[0, 1, 3, 8, 8]), index: r.pick(&[0, 50, 1_000_000, 1_000_000]) });
}

/// What a list of traces says: the count, the cursor, the rows; or the error.
type Said = std::result::Result<(u64, Option<String>, Vec<TraceRef>), String>;

fn said(l: Result<TraceList>) -> Said {
    l.map(|l| (l.count, l.next_cursor, l.traces)).map_err(|e| e.to_string())
}

/// The new list and the ids against the old list. The cursor of the next page.
fn check_traces(st: &Store, q: &TraceQuery, ctx: &str) -> Option<String> {
    let old = said(st.old_find_traces(q));
    check_against(st, q, &old, ctx);
    old.ok().and_then(|o| o.1)
}

fn check_against(st: &Store, q: &TraceQuery, old: &Said, ctx: &str) {
    let new = said(st.find_traces(q));
    assert!(new == *old, "{ctx}: find_traces {q:?}\n new {new:?}\n old {old:?}");
    let ids = st.find_trace_ids(q).map(|l| (l.count, l.next_cursor, l.trace_ids)).map_err(|e| e.to_string());
    // The ids read no preview. The old list without previews is the answer where the preview of an id that is too long
    // for a term cannot be found (`trace_id`).
    let plain;
    let old = match old {
        Err(_) if q.preview_chars.is_some() => {
            plain = said(st.old_find_traces(&TraceQuery { preview_chars: None, ..q.clone() }));
            &plain
        }
        _ => old,
    };
    let want = old.clone().map(|(n, c, t)| (n, c, t.into_iter().map(|t| t.trace_id).collect::<Vec<_>>()));
    assert!(ids == want, "{ctx}: find_trace_ids {q:?}\n new {ids:?}\n old {want:?}");
}

/// The list of spans, the spans of one trace (`trace_spans`), and the two lists of sessions (`find_sessions`, the traces
/// of one session): the same code.
fn check_others(st: &Store, r: &mut Rng, ctx: &str) {
    let sort = if r.chance(50) { Sort::Newest } else { Sort::Oldest };
    let filter = Filter { user_id: r.chance(60).then(|| r.pick(&USERS).to_string()), has_error: r.chance(20).then_some(true), ..Default::default() };
    let mut q = SearchQuery { filter, sort, limit: r.pick(&[0, 1, 4, 50]), preview_chars: r.pick(&[None, Some(9)]), ..Default::default() };
    for page in 0..4 {
        let (old, new) = (st.old_search_query(&q).unwrap(), st.search_query(&q).unwrap());
        assert!(new == old, "{ctx}: search_query page {page} {q:?}\n new {new:?}\n old {old:?}");
        let Some(c) = old.next_cursor else { break };
        q.cursor = Some(c);
    }
    let (ss, ts) = st.both();
    let row = |h: Hit| (h.time, h.id, h.id2, h.addr);
    let sessions = BooleanQuery::intersection(vec![st.of_type(crate::span::DOC_SESSION)]);
    let of_one = term(st.fields.tr_session, &format!("session {}", r.below(6)));
    let in_trace = term(st.fields.trace_id, &trace_id(r, false));
    let limit = r.pick(&[1, 3, usize::MAX]);
    for (s, q, time, id, list) in [
        (&ts, &sessions as &dyn Query, f::SS_STARTED_AT, f::SS_ID, LIST_SESSIONS),
        (&ts, &*of_one, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES),
        (&ss, &*in_trace, f::STARTED_AT, f::SPAN_ID, "trace spans"),
    ] {
        let mut after: Option<String> = None;
        for page in 0..4 {
            let at = || after.as_deref().map(|c| Pos::decode(c, list, sort).unwrap());
            let (n, rows, next) = st.count_and_page(s, q, time, id, list, sort, limit, at(), &st.spans().1).unwrap();
            let (old_n, old_rows, old_next) = st.old_count_and_page(s, q, time, id, list, sort, limit, at()).unwrap();
            let (rows, old_rows): (Vec<_>, Vec<_>) = (rows.into_iter().map(row).collect(), old_rows.into_iter().map(row).collect());
            assert!((n, &rows, &next) == (old_n, &old_rows, &old_next), "{ctx}: {list} page {page}\n new {rows:?}\n old {old_rows:?}");
            if next.is_none() {
                break;
            }
            after = next;
        }
    }
}

/// One change of the store. Most are writes; a commit makes a segment, and 8 segments are merged by the store.
fn change(st: &Store, r: &mut Rng, long: bool) -> Result<()> {
    match r.below(20) {
        0..=10 => {
            let spans: Vec<Span> = (0..1 + r.below(30)).map(|_| span(r, long)).collect();
            if r.chance(70) { st.upsert(spans) } else { st.write(spans) }?;
        }
        11 => st.delete_trace(&trace_id(r, false))?,
        12 => drop(st.delete_traces(&DeleteTraces::UserId(r.pick(&USERS[..5]).into()))?),
        13 if r.chance(40) => drop(st.drop_before((100 + r.below(4) as i64) * HOUR)?),
        14 => drop(st.purge_deleted()?),
        15..=17 => {
            // Scores: on a trace that may not be there (a segment with no summary), and on a session (no trace id).
            let mut on_session = Score::new("", "quality", 1.0, 5);
            on_session.session_id = Some(format!("session {}", r.below(5)));
            st.write_scores(vec![Score::new(trace_id(r, false), "quality", 0.5, 4), on_session])?;
        }
        _ => {}
    }
    if r.chance(70) {
        st.commit()?;
    }
    Ok(())
}

/// An id of more than 65,530 bytes has no term, so the writer does not find its older spans when it comes again, and
/// a later commit can fail: "saved sums ... would go below zero". That is older than ANU-132 (F142, "found on the
/// way") and not a rule of the lists: such a store ends its run there. Any other error fails the test.
fn goes_on(changed: Result<()>, long: bool, ctx: &str) -> bool {
    match changed {
        Ok(()) => true,
        Err(e) if long && e.to_string().contains("would go below zero") => false,
        Err(e) => panic!("{ctx}: {e}"),
    }
}

/// Every string of every column that also has terms, in every segment of both indexes: the ordinal of the column
/// and the ordinal of the term dictionary name the same string, or the two have other numbers of strings and the
/// column is used. [strings compared, segments where the column is used]
fn check_dictionaries(st: &Store, ctx: &str) -> [u64; 2] {
    let (spans, traces) = st.both();
    let mut seen = [0; 2];
    let work = ListWork::default();
    for (s, names) in [(&spans, [f::SPAN_ID, f::TRACE_ID, f::USER_ID].as_slice()), (&traces, &[f::TRACE_ID, f::TR_NAME, f::TR_USER, f::TR_SESSION, f::SS_ID])] {
        for seg in s.segment_readers() {
            for name in names {
                let Some(col) = seg.fast_fields().str(name).unwrap() else { continue };
                let strings = Strings::new(seg, name, col.clone(), true).unwrap();
                let inv = seg.inverted_index(seg.schema().get_field(name).unwrap()).unwrap();
                let longest = (0..col.num_terms() as u64).map(|o| { let mut s = String::new(); assert!(col.ord_to_str(o, &mut s).unwrap()); s.len() }).max();
                assert_eq!(strings.terms.is_some(), longest.unwrap_or(0) <= 65_530, "{ctx}: {name}: {} terms, {} strings", inv.terms().num_terms(), col.num_terms());
                seen[1] += u64::from(strings.terms.is_none());
                let (mut in_column, mut after): (_, Option<String>) = (col.dictionary().stream().unwrap(), None);
                while in_column.advance() {
                    let (ord, want) = (in_column.term_ord(), std::str::from_utf8(in_column.key()).unwrap().to_string());
                    assert_eq!(strings.get(ord, &work).unwrap(), want, "{ctx}: {name}: ordinal {ord}");
                    // The place of this string, and of one right after the string before it, as a cursor asks.
                    assert_eq!(strings.position(&want, &work).unwrap(), (ord, true), "{ctx}: {name}: place");
                    if let Some(after) = after {
                        assert_eq!(strings.position(&after, &work).unwrap(), (ord, after == want), "{ctx}: {name}: place before {ord}");
                    }
                    after = Some(format!("{want}\u{0}"));
                    seen[0] += 1;
                }
                // Many rows at once, from the terms and from the column: in no order, with ordinals that come again and
                // one that no string has. Each row gets the string of `get`.
                let n = col.num_terms() as u64;
                let some: Vec<(u64, usize)> = (0..n + n / 3 + 2).map(|i| (Rng(i ^ n).below(n + 1), i as usize)).collect();
                for strings in [&strings, &Strings { col: col.clone(), terms: None }] {
                    let mut got = vec![None; some.len()];
                    strings.each(some.clone(), &work, |i, s| assert!(got[i].replace(s).is_none(), "{ctx}: {name}: row {i} twice")).unwrap();
                    for (ord, i) in &some {
                        assert_eq!(got[*i], Some(strings.get(*ord, &work).unwrap()), "{ctx}: {name}: ordinal {ord} of a page");
                    }
                }
                if let Some(after) = after {
                    // After every string: any ordinal that no string has (the column says u64::MAX).
                    let (at, exact) = strings.position(&after, &work).unwrap();
                    assert!(at >= col.num_terms() as u64 && !exact, "{ctx}: {name}: place at the end: {at} {exact}");
                }
            }
        }
    }
    seen
}

fn seeds() -> u64 {
    std::env::var("MAGPIE_LIST_SEEDS").ok().map_or(16, |n| n.parse().unwrap())
}

/// Random stores, with pieces off and on: after each change, queries of every kind against the old code, with every
/// page, also with changes between the pages; and every ordinal of every segment in both dictionaries.
#[test]
fn the_new_lists_equal_the_old_ones_on_random_stores() {
    let (next, strings, by_column, pages) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let work: Vec<AtomicU64> = (0..5).map(|_| AtomicU64::new(0)).collect();
    let (most_segments, stopped) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| 'store: loop {
                let seed = next.fetch_add(1, Relaxed);
                if seed >= seeds() {
                    return;
                }
                let mut r = Rng(seed);
                let (long, pieces) = (seed % 4 == 0, (seed ^ (seed >> 2)) % 2 == 1);
                let dir = Dir::new(&format!("random-{seed}"));
                let opts = Options { commit_interval: None, durability: Durability::None, writer_heap_bytes: 16_000_000, pieces, ..Default::default() };
                let st = Store::open(&dir.0, opts).unwrap();
                testing::LIST_WORK.set([0; 5]);
                for step in 0..15 {
                    let ctx = format!("seed {seed} step {step}");
                    for _ in 0..1 + r.below(3) {
                        if !goes_on(change(&st, &mut r, long), long, &ctx) {
                            stopped.fetch_add(1, Relaxed);
                            continue 'store;
                        }
                    }
                    most_segments.fetch_max(st.both().1.segment_readers().len() as u64, Relaxed);
                    let seen = check_dictionaries(&st, &ctx);
                    strings.fetch_add(seen[0], Relaxed);
                    by_column.fetch_add(seen[1], Relaxed);
                    for _ in 0..6 {
                        bounds(&mut r);
                        let mut q = trace_query(&mut r);
                        let writes = r.chance(10);
                        for page in 0..8 {
                            let Some(c) = check_traces(&st, &q, &format!("{ctx} page {page}")) else { break };
                            pages.fetch_add(1, Relaxed);
                            q.cursor = Some(c);
                            bounds(&mut r); // the next page may go another way
                            if writes && !goes_on(change(&st, &mut r, long), long, &ctx) {
                                stopped.fetch_add(1, Relaxed);
                                continue 'store;
                            }
                        }
                        check_others(&st, &mut r, &ctx);
                    }
                }
                for (all, n) in work.iter().zip(testing::LIST_WORK.get()) {
                    all.fetch_add(n, Relaxed);
                }
                st.close().unwrap();
            });
        }
    });
    let work: Vec<u64> = work.iter().map(|w| w.load(Relaxed)).collect();
    println!(
        "{} seeds ({} stopped by an id that is too long), {} pages after a first page, {} strings compared, {} columns with a string that is too long, at most {} segments, work {:?} {work:?}",
        seeds(), stopped.load(Relaxed), pages.load(Relaxed), strings.load(Relaxed), by_column.load(Relaxed), most_segments.load(Relaxed), testing::LIST_WORK_NAMES
    );
    // The stores took every way.
    assert!(work.iter().all(|w| *w > 1_000), "{work:?}");
    assert!(by_column.load(Relaxed) > 20 && pages.load(Relaxed) > 1_000 && most_segments.load(Relaxed) >= 6);
}

/// Two threads: one writes, deletes, commits and purges all the time (with the merges of the store), one reads. A
/// new list between two equal old lists must be equal to them: the store had one state for all three.
#[test]
fn the_new_lists_equal_the_old_ones_while_a_writer_runs() {
    let dir = Dir::new("live");
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, writer_heap_bytes: 16_000_000, ..Default::default() }).unwrap();
    let mut r = Rng(7);
    st.write((0..400).map(|_| span(&mut r, false))).unwrap();
    st.commit().unwrap();
    let done = AtomicBool::new(false);
    let commits = AtomicU64::new(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut r = Rng(8);
            while !done.load(Relaxed) {
                change(&st, &mut r, false).unwrap();
                commits.fetch_add(st.commit().map(|_| 1).unwrap(), Relaxed);
            }
        });
        let stop = Stop(&done); // also when an assertion fails: the writer must end
        let (mut equal, mut tries) = (0, 0);
        while (equal < 1_500 || commits.load(Relaxed) < 60) && tries < 200_000 {
            tries += 1;
            bounds(&mut r);
            let mut q = trace_query(&mut r);
            for page in 0..3 {
                let before = said(st.old_find_traces(&q));
                let new = said(st.find_traces(&q));
                let ids = st.find_trace_ids(&q).map(|l| (l.count, l.next_cursor, l.trace_ids)).map_err(|e| e.to_string());
                let after = said(st.old_find_traces(&q));
                if before != after {
                    break; // a commit came between
                }
                equal += 1;
                assert!(new == before, "try {tries} page {page}: find_traces {q:?}\n new {new:?}\n old {before:?}");
                assert!(ids == before.clone().map(|(n, c, t)| (n, c, t.into_iter().map(|t| t.trace_id).collect())), "try {tries} page {page}: find_trace_ids {q:?}\n new {ids:?}\n old {before:?}");
                let Some(c) = before.ok().and_then(|b| b.1) else { break };
                q.cursor = Some(c);
            }
        }
        drop(stop);
        println!("{equal} lists compared in {tries} tries, {} commits of the writer", commits.load(Relaxed));
        assert!(equal >= 1_500 && commits.load(Relaxed) >= 60, "{equal} {}", commits.load(Relaxed));
    });
    st.close().unwrap();
}

struct Stop<'a>(&'a AtomicBool);
impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// A cursor that is not valid is the same error from all three, and so is a filter that is not valid.
#[test]
fn errors_are_the_errors_of_before() {
    let dir = Dir::new("errors");
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let mut r = Rng(1);
    st.write((0..200).map(|_| span(&mut r, false))).unwrap();
    st.commit().unwrap();
    let q = TraceQuery { limit: 2, ..Default::default() };
    let good = st.find_trace_ids(&q).unwrap().next_cursor.unwrap();
    let of_spans = st.search_query(&SearchQuery { limit: 1, ..Default::default() }).unwrap().next_cursor.unwrap();
    let mut errors = 0;
    for (cursor, sort) in [("", Sort::Newest), ("nope!", Sort::Newest), (&good[1..], Sort::Newest), (&good, Sort::Oldest), (&of_spans, Sort::Newest)] {
        let q = TraceQuery { cursor: Some(cursor.into()), sort, ..q.clone() };
        check_traces(&st, &q, cursor);
        errors += u32::from(st.find_trace_ids(&q).is_err());
    }
    assert_eq!(errors, 5);
    let deep = (0..40).fold(TraceFilter::default(), |f, _| TraceFilter { not: Some(Box::new(f)), ..Default::default() });
    check_traces(&st, &TraceQuery { filter: deep, ..q.clone() }, "deep");
    let text = Filter { text: Some(Text::phrase("x ".repeat(5_000))), ..Default::default() };
    let long = TraceQuery { filter: TraceFilter { trace_id: Some("not there".into()), ..Default::default() }, any_span: vec![text], ..q };
    check_traces(&st, &long, "a phrase that is too long, next to a condition that nothing meets");
    assert!(st.find_trace_ids(&long).is_err());
    st.close().unwrap();
}

/// A dictionary that cannot be read is an error of the page, as it was of the single reads, and never a panic: a block
/// that does not unpack, and a string that is not UTF-8.
#[test]
fn a_bad_dictionary_is_the_error_of_before() {
    use tantivy::columnar::{ColumnarReader, ColumnarWriter, DynamicColumn};
    let column = |strings: &[Vec<u8>], spoil: bool| {
        let (mut w, mut bytes) = (ColumnarWriter::default(), vec![]);
        for (doc, s) in (0..).zip(strings) {
            w.record_bytes(doc, "id", s);
        }
        w.serialize(strings.len() as u32, None, &mut bytes).unwrap();
        if spoil {
            let blocks: Vec<usize> = (0..bytes.len() - 4).filter(|i| bytes[*i..].starts_with(&[0x28, 0xB5, 0x2F, 0xFD])).collect(); // zstd
            assert!(blocks.len() > 3, "{blocks:?}");
            bytes[blocks[2]] = 0;
        }
        let DynamicColumn::Bytes(col) = ColumnarReader::open(bytes).unwrap().read_columns("id").unwrap()[0].open().unwrap() else { panic!("bytes") };
        Strings { col: StrColumn::wrap(col), terms: None }
    };
    let ids: Vec<Vec<u8>> = (0..3_000).map(|i| format!("{:016x}", Rng(i).next()).into_bytes()).collect();
    let mut not_text = ids.clone();
    not_text[1_000] = vec![0xFF; 16];
    let work = ListWork::default();
    for strings in [column(&ids, true), column(&not_text, false)] {
        let before = (0..3_000).find_map(|ord| strings.get(ord, &work).err()).unwrap();
        let now = strings.each((0..3_000).map(|i| (i, i as usize)).collect(), &work, |_, _| ()).unwrap_err();
        assert_eq!(now.to_string(), before.to_string());
    }
}

/// A segment with an id of more than 65,530 bytes: the index has no term for it, so the ordinals after it are not
/// the ordinals of the column. The column answers for that segment, the term dictionary for the others.
#[test]
fn a_very_long_id_is_read_from_the_column() {
    let dir = Dir::new("long");
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let of = |id: String, at: i64| {
        let mut s = Span::new(id, "s", "agent_run", at);
        s.user_id = Some("u".into());
        s
    };
    testing::OLD_IDS.set(true); // a store of an older build
    // "b..." sorts between "a" and "c": with the terms alone, "c" would be read for the long id, and nothing for "c".
    st.write(vec![of("a".into(), 1), of("b".repeat(65_531), 2), of("c".into(), 3)]).unwrap();
    st.commit().unwrap();
    st.write(vec![of("d".into(), 4), of("e".repeat(65_530), 5)]).unwrap();
    st.commit().unwrap();
    assert_eq!(check_dictionaries(&st, "long")[1], 2 /* the trace ids of one segment of each index */);
    let q = TraceQuery { filter: TraceFilter { user_id: Some("u".into()), ..Default::default() }, ..Default::default() };
    testing::TERM_FILES.set(Some(|_| true));
    testing::LIST_WORK.set([0; 5]);
    let l = st.find_trace_ids(&q).unwrap();
    assert_eq!(l.trace_ids, ["e".repeat(65_530), "d".into(), "c".into(), "b".repeat(65_531), "a".into()]);
    let w = testing::LIST_WORK.get();
    assert_eq!((w[COLUMN_STRINGS], w[TERM_STRINGS]), (3, 2), "{w:?}");
    check_traces(&st, &q, "long");
    st.close().unwrap();
}

/// A field that is a column only (schema 12) has no term to look up, but a term query of it finds its documents in the
/// column. No list asks for one today; if one does, "no segment has the term" must not be its answer.
#[test]
fn a_term_of_a_field_with_no_terms_is_no_short_list() {
    let dir = Dir::new("no-terms");
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let mut r = Rng(3);
    for _ in 0..3 {
        st.upsert((0..50).map(|_| span(&mut r, false))).unwrap();
        st.commit().unwrap();
    }
    let ts = st.both().1;
    let at = st.find_traces(&TraceQuery { limit: 1, ..Default::default() }).unwrap().traces[0].started_at;
    testing::TERM_FILES.set(Some(|_| true));
    let q = TermQuery::new(Term::from_field_i64(st.fields.tr_started_at, at), IndexRecordOption::Basic);
    let (n, rows, _) = st.count_and_page(&ts, &q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, Sort::Newest, 50, None, &crate::packs::Set::none()).unwrap();
    let (old_n, old_rows, _) = st.old_count_and_page(&ts, &q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, Sort::Newest, 50, None).unwrap();
    assert!(n > 0 && n == old_n, "{n} {old_n}");
    assert!(rows.iter().map(|h| (&h.id, h.addr)).eq(old_rows.iter().map(|h| (&h.id, h.addr))));
    st.close().unwrap();
}

/// The release fixtures: stores that an earlier build of this format wrote.
#[test]
fn the_dictionaries_of_the_release_fixtures_agree() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores");
    let mut strings = 0;
    for name in ["v14-clean"] {
        let dir = Dir::new(name);
        for sub in ["", "traces", "wal"] {
            std::fs::create_dir_all(dir.0.join(sub)).unwrap();
            for e in std::fs::read_dir(root.join(name).join(sub)).unwrap().map(std::result::Result::unwrap).filter(|e| e.path().is_file()) {
                std::fs::copy(e.path(), dir.0.join(sub).join(e.file_name())).unwrap();
            }
        }
        // A build of a later format upgrades the fixture first (the test feature `test-next-format`).
        let upgrade = if testing::NEXT_FORMAT { crate::Upgrade::Auto } else { crate::Upgrade::Never };
        let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, upgrade, ..Default::default() }).unwrap();
        strings += check_dictionaries(&st, name)[0];
        for sort in [Sort::Newest, Sort::Oldest] {
            check_traces(&st, &TraceQuery { sort, limit: 1_000, ..Default::default() }, name);
        }
        st.close().unwrap();
    }
    assert!(strings > 20, "{strings}"); // an upgrade leaves out the deleted documents: 28 strings
}

/// A folder as a reader on a bucket is (crates/s3/src/reader.rs `S3File`): a read takes its blocks from a cache that
/// starts empty and fetches each run of missing blocks with one request.
#[derive(Clone, Debug)]
struct Fetched {
    inner: tantivy::directory::MmapDirectory,
    /// Of the spans or of the traces: both have files of one name (`meta.json`).
    traces: bool,
    block: usize,
    seen: Arc<Seen>,
}

#[derive(Debug, Default)]
struct Seen {
    have: std::sync::Mutex<HashSet<(bool, std::path::PathBuf, usize)>>,
    requests: AtomicU64,
    bytes: AtomicU64,
}

#[derive(Debug)]
struct FetchedFile {
    dir: Fetched,
    path: std::path::PathBuf,
    inner: Arc<dyn tantivy::directory::FileHandle>,
}

impl tantivy::HasLen for FetchedFile {
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl tantivy::directory::FileHandle for FetchedFile {
    fn read_bytes(&self, r: std::ops::Range<usize>) -> std::io::Result<tantivy::directory::OwnedBytes> {
        if !r.is_empty() {
            let (b, seen) = (self.dir.block, &self.dir.seen);
            let mut have = seen.have.lock().unwrap();
            let mut in_a_run = false;
            for i in r.start / b..=(r.end - 1) / b {
                let missing = have.insert((self.dir.traces, self.path.clone(), i));
                if missing {
                    seen.requests.fetch_add(u64::from(!in_a_run), Relaxed);
                    seen.bytes.fetch_add((self.inner.len().min((i + 1) * b) - i * b) as u64, Relaxed);
                }
                in_a_run = missing;
            }
        }
        Ok(tantivy::directory::OwnedBytes::new(self.inner.read_bytes(r)?.to_vec()))
    }
}

impl tantivy::Directory for Fetched {
    fn get_file_handle(&self, p: &std::path::Path) -> std::result::Result<Arc<dyn tantivy::directory::FileHandle>, tantivy::directory::error::OpenReadError> {
        Ok(Arc::new(FetchedFile { dir: self.clone(), path: p.to_path_buf(), inner: self.inner.get_file_handle(p)? }))
    }
    fn acquire_lock(&self, l: &tantivy::directory::Lock) -> std::result::Result<tantivy::directory::DirectoryLock, tantivy::directory::error::LockError> {
        self.inner.acquire_lock(l)
    }
    fn delete(&self, p: &std::path::Path) -> std::result::Result<(), tantivy::directory::error::DeleteError> {
        self.inner.delete(p)
    }
    fn exists(&self, p: &std::path::Path) -> std::result::Result<bool, tantivy::directory::error::OpenReadError> {
        self.inner.exists(p)
    }
    fn open_write(&self, p: &std::path::Path) -> std::result::Result<tantivy::directory::WritePtr, tantivy::directory::error::OpenWriteError> {
        self.inner.open_write(p)
    }
    fn atomic_read(&self, p: &std::path::Path) -> std::result::Result<Vec<u8>, tantivy::directory::error::OpenReadError> {
        self.inner.atomic_read(p)
    }
    fn atomic_write(&self, p: &std::path::Path, b: &[u8]) -> std::io::Result<()> {
        self.inner.atomic_write(p, b)
    }
    fn sync_directory(&self) -> std::io::Result<()> {
        self.inner.sync_directory()
    }
    fn watch(&self, c: tantivy::directory::WatchCallback) -> tantivy::Result<tantivy::directory::WatchHandle> {
        self.inner.watch(c)
    }
}

/// What a list reads after a cold open: the requests and the bytes of the first call, then of the same call again.
fn fetches<T: PartialEq + std::fmt::Debug>(root: &std::path::Path, block: usize, spread: u64, list: &dyn Fn(&Store) -> T) -> (T, [u64; 4]) {
    let seen = Arc::new(Seen::default());
    let root = testing::live(root);
    let folder = |traces: bool| Fetched { inner: tantivy::directory::MmapDirectory::open(if traces { root.join("traces") } else { root.clone() }).unwrap(), traces, block, seen: seen.clone() };
    let st = Store::open_on(folder(false), folder(true)).unwrap();
    testing::SPREAD_DOCS.set(spread);
    let now = || [seen.requests.load(Relaxed), seen.bytes.load(Relaxed)];
    let open = now();
    let answer = list(&st);
    let first = now();
    assert!(list(&st) == answer);
    let second = now();
    testing::SPREAD_DOCS.set(SPREAD_DOCS);
    st.close().unwrap();
    (answer, [first[0] - open[0], first[1] - open[1], second[0] - first[0], second[1] - first[1]])
}

/// Six segments of 6,000 traces, 300 users. The first list of one of them, and the newest trace.
fn six_segments(dir: &Dir) -> (TraceQuery, TraceRef) {
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let mut r = Rng(5);
    let mut at = 0;
    for _ in 0..6 {
        let spans = (0..6_000).map(|_| {
            at += 1;
            let mut s = Span::new(format!("{:016x}{:016x}", r.next(), r.next()), format!("{:016x}", r.next()), "agent_run", at);
            s.user_id = Some(format!("user-{}", r.below(300)));
            s.session_id = Some(format!("session-{:016x}", r.next()));
            s.name = format!("agent {}", r.below(40));
            s
        });
        st.write(spans.collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
    }
    let newest = st.find_traces(&TraceQuery { limit: 1, ..Default::default() }).unwrap().traces.remove(0);
    st.close().unwrap();
    (TraceQuery { filter: TraceFilter { user_id: Some("user-7".into()), ..Default::default() }, ..Default::default() }, newest)
}

/// A store whose folders fetch what they read (a bucket, the standby of a cluster): no list asks for more than before
/// ANU-132, cold or warm, whatever the size of a block. The open of a term dictionary reads all of it: nothing on a
/// memory map, every byte of it from a bucket.
#[test]
fn a_store_that_fetches_its_files_fetches_no_more_than_before() {
    let dir = Dir::new("fetched");
    let (of_user, newest) = six_segments(&dir);
    let next = fetches(&dir.0, 16 << 10, 0, &|st| st.find_traces(&of_user).unwrap().next_cursor).0;
    assert!(next.is_some());
    let queries = [
        ("the traces of one user", of_user.clone()),
        ("the next page", TraceQuery { cursor: next, ..of_user.clone() }),
        ("oldest first", TraceQuery { sort: Sort::Oldest, ..of_user.clone() }),
        ("with previews", TraceQuery { preview_chars: Some(200), ..of_user.clone() }),
        ("of everybody", TraceQuery::default()),
        ("of one session", TraceQuery { filter: TraceFilter { session_id: newest.session_id, ..Default::default() }, ..Default::default() }),
    ];
    let mut more = vec![];
    for block in [16 << 10, 64 << 10, 256 << 10] {
        for spread in [0, u64::MAX] {
            let mut check = |what: &str, new: [u64; 4], old: [u64; 4]| {
                println!("block {block}, spread at {spread}, {what}: requests and bytes first, then again: {old:?} before, {new:?} now");
                if new.iter().zip(&old).any(|(n, o)| n > o) {
                    more.push(format!("block {block}, spread at {spread}, {what}: {old:?} before, {new:?} now"));
                }
            };
            for (what, q) in &queries {
                let (old, before) = fetches(&dir.0, block, spread, &|st| said(st.old_find_traces(q)));
                let (new, now) = fetches(&dir.0, block, spread, &|st| said(st.find_traces(q)));
                assert!(new == old, "{what}\n new {new:?}\n old {old:?}");
                check(what, now, before);
                let (ids, now) = fetches(&dir.0, block, spread, &|st| st.find_trace_ids(q).unwrap().trace_ids);
                assert!(ids == old.unwrap().2.into_iter().map(|t| t.trace_id).collect::<Vec<_>>());
                check(&format!("{what}, the ids"), now, before);
            }
            let q = SearchQuery { filter: Filter { user_id: Some("user-7".into()), ..Default::default() }, ..Default::default() };
            let (old, before) = fetches(&dir.0, block, spread, &|st| st.old_search_query(&q).unwrap());
            let (new, now) = fetches(&dir.0, block, spread, &|st| st.search_query(&q).unwrap());
            assert!(new == old);
            check("the spans of one user", now, before);
        }
    }
    assert!(more.is_empty(), "{} lists fetch more than before:\n{}", more.len(), more.join("\n"));
}

/// The same for the joins of scores (F195): a store that fetches keeps the way that reads no new term file.
#[test]
fn a_score_condition_fetches_no_more_than_before() {
    let dir = Dir::new("fetched-scores");
    let (of_user, newest) = six_segments(&dir);
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let every = st.find_trace_ids(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().trace_ids;
    for part in every.chunks(12_000) {
        st.write_scores(part.iter().step_by(2).enumerate().map(|(i, t)| Score::new(t.clone(), "q", (i % 10) as f64, i as i64))).unwrap();
        st.commit().unwrap();
    }
    st.close().unwrap();
    let q = |max| vec![ScoreFilter { name: "q".into(), max, ..Default::default() }];
    let one = TraceFilter { trace_id: Some(newest.trace_id), ..Default::default() };
    let lists = [
        ("one user", TraceQuery { any_score: q(Some(3.0)), ..of_user.clone() }),
        ("one trace", TraceQuery { filter: one.clone(), any_score: q(None), ..Default::default() }),
        ("everybody", TraceQuery { any_score: q(Some(3.0)), ..Default::default() }),
    ];
    let sum = |traces, group_by| crate::ScoreAggregateQuery { score: q(None).remove(0), traces, group_by, ..Default::default() };
    let sums = [
        ("the scores of one user", sum(Some(of_user.filter), crate::ScoreGroupBy::All)),
        ("the scores of one trace", sum(Some(one), crate::ScoreGroupBy::All)),
        ("all scores by name", sum(None, crate::ScoreGroupBy::TraceField(crate::TraceField::Name))),
    ];
    type Call<'a> = Box<dyn Fn(&Store) -> String + 'a>;
    let mut calls: Vec<(&str, Call)> = vec![];
    calls.extend(lists.iter().map(|(what, q)| (*what, Box::new(move |st: &Store| format!("{:?}", st.find_traces(q).unwrap())) as Call)));
    calls.extend(sums.iter().map(|(what, q)| (*what, Box::new(move |st: &Store| format!("{:?}", st.aggregate_scores(q).unwrap())) as Call)));
    for block in [16 << 10, 256 << 10] {
        for (what, call) in &calls {
            testing::SCORE_JOIN.set(ScoreJoin::Before);
            let (old, before) = fetches(&dir.0, block, u64::MAX, call);
            testing::SCORE_JOIN.set(ScoreJoin::Product);
            let (new, now) = fetches(&dir.0, block, u64::MAX, call);
            println!("block {block}, {what}: requests and bytes first, then again: {before:?} before, {now:?} now");
            assert!(new == old, "{what}");
            assert!(now.iter().zip(&before).all(|(n, o)| n <= o), "{what}: {before:?} before, {now:?} now");
        }
    }
}

/// A cold disk, as after a start of the machine: every page of the files of the store leaves the page cache of the system.
#[cfg(target_os = "linux")]
fn forget(dir: &std::path::Path) {
    use std::os::fd::AsRawFd;
    for e in std::fs::read_dir(dir).unwrap().map(std::result::Result::unwrap) {
        if e.path().is_dir() {
            forget(&e.path());
        } else {
            let f = std::fs::File::open(e.path()).unwrap();
            f.sync_all().unwrap();
            // SAFETY: the descriptor belongs to `f`.
            assert_eq!(unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) }, 0);
        }
    }
}

/// The page faults that waited for the disk so far. `who`: RUSAGE_SELF, RUSAGE_THREAD.
#[cfg(target_os = "linux")]
fn waits(who: libc::c_int) -> u64 {
    // SAFETY: `getrusage` fills the struct that it is given.
    unsafe {
        let mut u = std::mem::zeroed::<libc::rusage>();
        assert_eq!(libc::getrusage(who, &mut u), 0);
        u.ru_majflt as u64
    }
}

/// The first list after a start of the machine waits for the disk no more often than before ANU-132, and a later one
/// reads the terms: the system was asked to load their files.
#[test]
#[cfg(target_os = "linux")]
fn a_cold_disk_costs_no_more_than_before() {
    let dir = Dir::new("cold");
    let (of_user, _) = six_segments(&dir);
    // On the thread of the test, so that the waits of the other tests do not count.
    let cold = |list: &dyn Fn(&Store) -> Vec<String>| {
        (0..5)
            .map(|_| {
                forget(&dir.0);
                let st = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
                testing::SPREAD_DOCS.set(u64::MAX);
                testing::LIST_WORK.set([0; 5]);
                let from = waits(libc::RUSAGE_THREAD);
                let ids = list(&st);
                let waited = waits(libc::RUSAGE_THREAD) - from;
                let terms = testing::LIST_WORK.get()[TERM_STRINGS];
                let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while terms == 0 && testing::LIST_WORK.get()[TERM_STRINGS] == 0 {
                    assert!(std::time::Instant::now() < end, "the lists never read the terms");
                    assert!(st.find_trace_ids(&of_user).unwrap().trace_ids == ids);
                }
                st.close().unwrap();
                (waited, terms, ids)
            })
            .collect::<Vec<_>>()
    };
    let ids = |l: Said| l.unwrap().2.into_iter().map(|t| t.trace_id).collect::<Vec<_>>();
    let old = cold(&|st| ids(said(st.old_find_traces(&of_user))));
    let before = old.iter().map(|r| r.0).max().unwrap();
    if before == 0 {
        println!("SKIPPED: the pages of this file system do not leave the memory");
        return;
    }
    for (what, now) in [("find_traces", cold(&|st| ids(said(st.find_traces(&of_user))))), ("find_trace_ids", cold(&|st| st.find_trace_ids(&of_user).unwrap().trace_ids))] {
        println!("{what}: [waits for the disk, strings from the terms] {:?}, {before} waits before", now.iter().map(|r| [r.0, r.1]).collect::<Vec<_>>());
        assert!(now.iter().all(|r| r.2 == old[0].2));
        assert!(now.iter().map(|r| r.0).min().unwrap() <= before);
    }
}

/// What a list reads from a local disk right after a restart: every page of the files of the store leaves the page
/// cache of the system first (`posix_fadvise`, Linux only), then the store is opened, then the list runs 41 times. Prints
/// numbers, checks the answers only. `STORE=<folder>` and `OF_USER=<id>`: a store that is there; else two stores of
/// 300,000 traces are made, with traces in time order (live traffic) and at random times (an import).
/// `cargo test --release -p magpiedb --lib cold_lists -- --ignored --nocapture`
#[test]
#[ignore]
#[cfg(target_os = "linux")]
fn cold_lists_on_a_local_disk() {
    /// [bytes read from the disk, page faults that waited for the disk] of this process so far.
    fn io() -> [u64; 2] {
        let text = std::fs::read_to_string("/proc/self/io").unwrap();
        let bytes = text.lines().find_map(|l| l.strip_prefix("read_bytes: ")).unwrap().trim().parse().unwrap();
        [bytes, waits(libc::RUSAGE_SELF)]
    }
    let mut made = vec![];
    let stores: Vec<(String, std::path::PathBuf, String)> = match std::env::var("STORE") {
        Ok(p) => vec![(p.clone(), p.into(), std::env::var("OF_USER").unwrap())],
        Err(_) => [("300,000 traces in time order", true), ("300,000 traces at random times", false)]
            .map(|(what, ordered)| {
                let dir = Dir::new(if ordered { "cold-ordered" } else { "cold-random" });
                let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::Os, ..Default::default() }).unwrap();
                let mut r = Rng(9);
                for c in 0..6 {
                    let spans = (0..50_000).map(|i| {
                        let at = if ordered { c * 50_000 + i } else { r.below(300_000) as i64 };
                        let mut s = Span::new(format!("{:016x}{:016x}", r.next(), r.next()), format!("{:016x}", r.next()), "agent_run", 1_700_000_000_000 + at * 1_000);
                        s.user_id = Some(format!("user-{:05}", r.below(2_000)));
                        s.session_id = Some(format!("{:016x}{:016x}", r.next(), r.next()));
                        s.name = format!("agent {}", r.below(40));
                        s
                    });
                    st.write(spans.collect::<Vec<_>>()).unwrap();
                    st.commit().unwrap();
                }
                st.close().unwrap();
                let path = dir.0.clone();
                made.push(dir);
                (what.to_string(), path, "user-00007".to_string())
            })
            .into(),
    };
    for (what, dir, user) in &stores {
        let mut sizes: Vec<u64> = std::fs::read_dir(dir.join("traces")).unwrap().map(std::result::Result::unwrap).filter(|e| e.path().extension().is_some_and(|x| x == "term")).map(|e| e.metadata().unwrap().len()).collect();
        sizes.sort_unstable();
        println!("{what}: the term files of the traces index: {sizes:?} bytes");
        let of_user = TraceQuery { filter: TraceFilter { user_id: Some(user.clone()), ..Default::default() }, ..Default::default() };
        let ids = |l: Said| l.unwrap().2.into_iter().map(|t| t.trace_id).collect::<Vec<_>>();
        type List<'a> = Box<dyn Fn(&Store) -> Vec<String> + 'a>;
        let queries = [("one user", of_user.clone()), ("one user, previews of 200", TraceQuery { preview_chars: Some(200), ..of_user }), ("everybody", TraceQuery::default())];
        for (name, q) in &queries {
            let spans = SearchQuery { filter: Filter { user_id: q.filter.user_id.clone(), ..Default::default() }, preview_chars: q.preview_chars, ..Default::default() };
            let span_ids = |l: crate::SpanList| l.spans.into_iter().map(|s| s.span_id).collect::<Vec<_>>();
            let ways: [(&str, List); 5] = [
                ("search_query before", Box::new(|st| span_ids(st.old_search_query(&spans).unwrap()))),
                ("search_query now", Box::new(|st| span_ids(st.search_query(&spans).unwrap()))),
                ("find_traces before", Box::new(|st| ids(said(st.old_find_traces(q))))),
                ("find_traces now", Box::new(|st| ids(said(st.find_traces(q))))),
                ("find_trace_ids", Box::new(|st| st.find_trace_ids(q).unwrap().trace_ids)),
            ];
            let mut answers = vec![];
            for (way, list) in &ways {
                let mut runs: Vec<[[u64; 2]; 5]> = vec![];
                let mut terms = [0; 4];
                for _ in 0..5 {
                    forget(dir);
                    let mut at = io();
                    let mut part = || {
                        let from = std::mem::replace(&mut at, io());
                        [at[0] - from[0], at[1] - from[1]]
                    };
                    let st = Store::open(dir, Options { read_only: true, ..Default::default() }).unwrap();
                    let open = part();
                    let mut calls = |n: usize, times: usize| {
                        testing::LIST_WORK.set([0; 5]);
                        for _ in 0..times {
                            answers.push(list(&st));
                        }
                        terms[n] += testing::LIST_WORK.get()[TERM_STRINGS];
                        std::thread::sleep(std::time::Duration::from_millis(500)); // the system reads a term file
                        part()
                    };
                    runs.push([open, calls(0, 1), calls(1, 1), calls(2, 38), calls(3, 1)]);
                    st.close().unwrap();
                }
                let range = |part: usize, n: usize| (runs.iter().map(|r| r[part][n]).min().unwrap(), runs.iter().map(|r| r[part][n]).max().unwrap());
                let show = |part: usize| format!("{:?} bytes, {:?} waits", range(part, 0), range(part, 1));
                println!("{what}; {name}; {way}: open {}; list 1 {}; list 2 {}; lists 3 to 40 {}; list 41 {}; strings from the terms in these four parts {terms:?}", show(0), show(1), show(2), show(3), show(4));
            }
            let (spans, traces) = answers.split_at(2 * 5 * 41);
            assert!([spans, traces].iter().all(|a| a.iter().all(|x| *x == a[0] && !x.is_empty())));
        }
    }
}

/// `internals::TraceReader` (the numbers of `/v1/traces/stats`, F194) against `find_traces`: the same traces for the
/// same query and limit, also when the cut goes through traces that start together, and the same count and error.
#[test]
fn the_numbers_are_those_of_the_traces_of_the_list() {
    use super::trace_numbers::TraceReader;
    let row = |t: &TraceRef| (t.started_at, t.ended_at, t.error_count, t.input_tokens, t.output_tokens, t.cost_nanos);
    let (mut cuts, mut errors, mut strings) = (0, 0, 0);
    for seed in 0..seeds() {
        let mut r = Rng(1_000 + seed);
        let long = seed % 4 == 0;
        let dir = Dir::new(&format!("numbers-{seed}"));
        let opts = Options { commit_interval: None, durability: Durability::None, writer_heap_bytes: 16_000_000, pieces: seed % 2 == 1, ..Default::default() };
        let st = Store::open(&dir.0, opts).unwrap();
        assert_eq!(TraceReader::new(&st).unwrap().ends().unwrap(), None);
        'store: for step in 0..15 {
            let ctx = format!("seed {seed} step {step}");
            for _ in 0..1 + r.below(3) {
                // Every trace has its own cost, so an answer with a wrong trace has a wrong row.
                let spans: Vec<Span> = (0..r.below(20))
                    .map(|_| {
                        let mut s = span(&mut r, false);
                        s.cost = Some(r.below(1 << 20) as f64 * 1e-6);
                        (s.input_tokens, s.output_tokens) = (r.below(1_000), r.below(1_000));
                        s.ended_at = r.chance(70).then_some(s.started_at + r.below(5_000) as i64);
                        s
                    })
                    .collect();
                st.upsert(spans).unwrap();
                if !goes_on(change(&st, &mut r, long), long, &ctx) {
                    break 'store;
                }
            }
            bounds(&mut r);
            let mut reader = TraceReader::new(&st).unwrap();
            let end = |sort| st.find_traces(&TraceQuery { sort, limit: 1, ..Default::default() }).unwrap().traces.first().map(|t| t.started_at);
            assert_eq!(reader.ends().unwrap(), end(Sort::Oldest).zip(end(Sort::Newest)), "{ctx}");
            let starts: Vec<i64> = st.find_traces(&TraceQuery { limit: 1_000, ..Default::default() }).unwrap().traces.iter().map(|t| t.started_at).collect();
            for _ in 0..12 {
                let near = |r: &mut Rng| if starts.is_empty() { 0 } else { r.pick(&starts) + r.below(3) as i64 - 1 };
                let (from, to) = (near(&mut r), near(&mut r));
                let (from, to) = (r.pick(&[i64::MIN, from]), r.pick(&[to, i64::MAX]));
                let (width, n) = (r.pick(&[1, 7, 60_000]), r.pick(&[1, 2, 5, 20, starts.len(), starts.len() + 1]));
                let held = |w: i128| starts.iter().filter(|&&at| at >= from && at < to && at as i128 >= to as i128 - w).count();
                let want = (0..65).map(|k| (width as i128) << k).find(|&w| held(w) >= n).map(|w| w.min(i64::MAX as i128) as i64);
                assert_eq!(reader.window_of(from, to, width, n).unwrap(), want, "{ctx}: from {from} to {to}, width {width}, {n} traces");
            }
            for _ in 0..12 {
                bounds(&mut r);
                let mut q = TraceQuery { sort: Sort::Newest, preview_chars: None, ..trace_query(&mut r) };
                q.limit = r.pick(&[0, 1, 2, 3, 5, 8, 13, 21, 34, 1_000]);
                if r.chance(5) {
                    q.filter.from = Some(5);
                    q.any_span.push(Filter { text: Some(Text::contains("")), ..Default::default() });
                }
                let want = st.find_traces(&q);
                testing::LIST_WORK.set([0; 5]);
                // What the reader does not use.
                let asked = TraceQuery { sort: r.pick(&[Sort::Newest, Sort::Oldest]), cursor: Some("no".into()), limit: 7, preview_chars: Some(3), ..q.clone() };
                let mut got = vec![];
                match (reader.newest(&asked, q.limit, &mut got), want) {
                    (Ok(n), Ok(want)) => {
                        // The check of steps reads ids of its own (steps.rs).
                        let read = if q.steps.is_empty() { testing::LIST_WORK.get()[COLUMN_STRINGS] } else { 0 };
                        let mut got: Vec<_> = got.iter().map(|t| (t.started_at, t.ended_at, t.error_count, t.input_tokens, t.output_tokens, t.cost_nanos)).collect();
                        let mut rows: Vec<_> = want.traces.iter().map(row).collect();
                        got.sort_unstable();
                        rows.sort_unstable();
                        assert_eq!((n, got), (want.count, rows), "{ctx}: {q:?}");
                        let next = want.next_cursor.map(|c| st.find_traces(&TraceQuery { cursor: Some(c), limit: 1, ..q.clone() }).unwrap().traces.remove(0).started_at);
                        let cut = q.limit > 0 && next == want.traces.last().map(|t| t.started_at);
                        assert!(cut || read == 0, "{ctx}: no tie at the cut, but {read} strings: {q:?}");
                        (cuts, strings) = (cuts + u64::from(cut), strings + read);
                    }
                    (Err(got), Err(want)) => {
                        assert_eq!(got.to_string(), want.to_string(), "{ctx}: {q:?}");
                        errors += 1;
                    }
                    (got, want) => panic!("{ctx}: {q:?}: {got:?}, {want:?}"),
                }
            }
        }
        st.close().unwrap();
    }
    println!("{cuts} cuts through traces that start together, {strings} strings read for them, {errors} errors");
    assert!(cuts > 200 && strings > 200 && errors > 20, "{cuts} {strings} {errors}");
}

/// The reader stays at its commit: writes, deletes and a purge between two calls change nothing.
#[test]
fn the_reader_of_numbers_stays_at_its_commit() {
    use super::trace_numbers::TraceReader;
    let dir = Dir::new("numbers-commit");
    let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let some = |from: i64| (from..from + 50).map(|i| Span::new(format!("t{i}"), "s", "agent_run", i)).collect::<Vec<_>>();
    st.write(some(0)).unwrap();
    st.commit().unwrap();
    let mut reader = TraceReader::new(&st).unwrap();
    let read = |reader: &mut TraceReader| {
        let mut out = vec![];
        let n = reader.newest(&TraceQuery::default(), 30, &mut out).unwrap();
        out.sort_by_key(|t| t.started_at);
        (reader.ends().unwrap(), n, out)
    };
    let before = read(&mut reader);
    assert_eq!((before.0, before.1, before.2.len(), before.2[0].started_at), (Some((0, 49)), 50, 30, 20));
    st.write(some(50)).unwrap();
    for i in 0..40 {
        st.delete_trace(&format!("t{i}")).unwrap();
    }
    st.commit().unwrap();
    st.purge_deleted().unwrap();
    assert_eq!(read(&mut reader), before);
    assert_eq!(read(&mut TraceReader::new(&st).unwrap()).1, 60);
    drop(reader);
    st.close().unwrap();
}

/// A store that fetches its files (a bucket): the numbers of its traces ask for no more than the pages of
/// `find_traces` that `/v1/traces/stats` read before F194.
#[test]
fn the_numbers_fetch_no_more_than_the_list() {
    use super::trace_numbers::TraceReader;
    let dir = Dir::new("numbers-fetched");
    let (of_user, _) = six_segments(&dir);
    for (what, q) in [("one user", of_user), ("everybody", TraceQuery::default()), ("a span", TraceQuery { any_span: vec![Filter { name: Some("agent 7".into()), ..Default::default() }], ..Default::default() })] {
        // More than all, and a cut.
        for limit in [100_000, 77] {
            for block in [16 << 10, 64 << 10, 256 << 10] {
                let (old, before) = fetches(&dir.0, block, SPREAD_DOCS, &|st| {
                    let mut rows: Vec<_> = st.find_traces(&TraceQuery { limit, ..q.clone() }).unwrap().traces.iter().map(|t| t.started_at).collect();
                    rows.sort_unstable();
                    rows
                });
                let (new, now) = fetches(&dir.0, block, SPREAD_DOCS, &|st| {
                    let mut rows = vec![];
                    TraceReader::new(st).unwrap().newest(&q, limit, &mut rows).unwrap();
                    let mut rows: Vec<_> = rows.iter().map(|t| t.started_at).collect();
                    rows.sort_unstable();
                    rows
                });
                assert_eq!(new, old, "{what}");
                println!("{what}, limit {limit}, block {block}: requests and bytes first, then again: {before:?} before, {now:?} now");
                assert!(now.iter().zip(&before).all(|(n, b)| n <= b), "{what}, limit {limit}, block {block}: {before:?} before, {now:?} now");
            }
        }
    }
}
