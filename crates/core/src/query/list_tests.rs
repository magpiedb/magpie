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
        _ if long && r.chance(3) => "L".repeat(65_531 + n as usize % 2), // too long for the term dictionary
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
/// on one thread, a list on the search threads.
fn bounds(r: &mut Rng) {
    testing::SPREAD_DOCS.set(r.pick(&[0, 0, SPREAD_DOCS]));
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

/// The list of spans, and the two lists of sessions (`find_sessions`, the traces of one session): the same code.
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
    let ts = st.both().1;
    let row = |h: Hit| (h.time, h.id, h.id2, h.addr);
    let sessions = BooleanQuery::intersection(vec![st.of_type(crate::span::DOC_SESSION)]);
    let of_one = term(st.fields.tr_session, &format!("session {}", r.below(6)));
    let limit = r.pick(&[1, 3, usize::MAX]);
    for (q, time, id, list) in [(&sessions as &dyn Query, f::SS_STARTED_AT, f::SS_ID, LIST_SESSIONS), (&*of_one, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES)] {
        let mut after: Option<String> = None;
        for page in 0..4 {
            let at = || after.as_deref().map(|c| Pos::decode(c, list, sort).unwrap());
            let (n, rows, next) = st.count_and_page(&ts, q, time, id, list, sort, limit, at()).unwrap();
            let (old_n, old_rows, old_next) = st.old_count_and_page(&ts, q, time, id, list, sort, limit, at()).unwrap();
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
/// a later commit can fail: "saved sums ... would go below zero". That is older than ANU-132 (F-Q5-1, "found on the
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
                let strings = Strings::new(seg, name, col.clone()).unwrap();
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
    // "b..." sorts between "a" and "c": with the terms alone, "c" would be read for the long id, and nothing for "c".
    st.write(vec![of("a".into(), 1), of("b".repeat(65_531), 2), of("c".into(), 3)]).unwrap();
    st.commit().unwrap();
    st.write(vec![of("d".into(), 4), of("e".repeat(65_530), 5)]).unwrap();
    st.commit().unwrap();
    assert_eq!(check_dictionaries(&st, "long")[1], 2 /* the trace ids of one segment of each index */);
    let q = TraceQuery { filter: TraceFilter { user_id: Some("u".into()), ..Default::default() }, ..Default::default() };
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
    let q = TermQuery::new(Term::from_field_i64(st.fields.tr_started_at, at), IndexRecordOption::Basic);
    let (n, rows, _) = st.count_and_page(&ts, &q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, Sort::Newest, 50, None).unwrap();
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
        let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        strings += check_dictionaries(&st, name)[0];
        for sort in [Sort::Newest, Sort::Oldest] {
            check_traces(&st, &TraceQuery { sort, limit: 1_000, ..Default::default() }, name);
        }
        st.close().unwrap();
    }
    assert!(strings > 40, "{strings}");
}
