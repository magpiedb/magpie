//! The tight pack, gate 7: lists, the work limit and the memory of packs (ANU-157; docs/pack-design.md sections 8.3
//! to 8.7 and 13; docs/agent-pack-lists.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_lists -- --nocapture`
//!
//! THE RULE OF THESE TESTS: a control store gets the same writes and never a pack. Every list of the store with
//! packs is the list of the control: every page, in both orders, with every size of a page. The stop rule of the
//! gate: one page that differs, memory over the limit, a call that never ends, a refusal that depends on the threads.
//!
//! The counts of the searches and the memory account are of the whole process: every test takes one lock.
//!
//! Made-up text only. More seeds: `PACK_LISTS_SEEDS=8..100`.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

include!("pack_lists_support/base.rs");

use std::sync::Mutex;

/// One test at a time: the counts and the account are of the process.
static ONE: Mutex<()> = Mutex::new(());
fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn list_seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_LISTS_SEEDS") {
        Ok(v) => {
            let (a, b) = v.split_once("..").expect("PACK_LISTS_SEEDS=from..to");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..8,
    }
}

/// Every page of a list of spans, from the first to the one with no cursor. An error ends the list and stands in it.
fn span_pages(st: &Store, fl: &Filter, sort: Sort, limit: usize, previews: Option<usize>) -> (String, u64) {
    let (mut cursor, mut rows, mut pages) = (None, Vec::new(), 0u64);
    loop {
        match st.search_query(&SearchQuery { filter: fl.clone(), sort, limit, cursor: cursor.take(), preview_chars: previews }) {
            Ok(list) => {
                assert!(list.spans.len() <= limit, "a page of {} rows for a limit of {limit}", list.spans.len());
                rows.push(format!("[{}]", list.spans.into_iter().map(|s| format!("{}/{}@{}{}", s.trace_id, s.span_id, s.started_at, s.input_preview.map_or(String::new(), |p| format!("~{p}~{}", s.output_preview.unwrap_or_default())))).collect::<Vec<_>>().join(" ")));
                pages += 1;
                match list.next_cursor {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
                assert!(pages < 100_000, "a list that never ends");
            }
            Err(e) => {
                rows.push(format!("ERROR {e}"));
                break;
            }
        }
    }
    (rows.join(" "), pages)
}

/// Every page of a list of traces.
fn trace_pages(st: &Store, q: &Value, sort: Sort, limit: usize, ids: bool) -> String {
    let (mut cursor, mut rows, mut pages): (Option<String>, Vec<String>, u64) = (None, Vec::new(), 0);
    loop {
        let mut tq: TraceQuery = serde_json::from_value(q.clone()).unwrap_or_else(|e| panic!("{q}: {e}"));
        (tq.sort, tq.limit, tq.cursor) = (sort, limit, cursor.take());
        let page = match ids {
            true => st.find_trace_ids(&tq).map(|l| (format!("{} of {:?}", l.trace_ids.join(","), l.count), l.next_cursor)),
            false => st.find_traces(&tq).map(|l| (format!("{} of {}", l.traces.iter().map(|t| format!("{}@{}", t.trace_id, t.started_at)).collect::<Vec<_>>().join(","), l.count), l.next_cursor)),
        };
        match page {
            Ok((row, next)) => {
                rows.push(format!("[{row}]"));
                pages += 1;
                match next {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
                assert!(pages < 100_000, "a list that never ends");
            }
            Err(e) => {
                rows.push(format!("ERROR {e}"));
                break;
            }
        }
    }
    rows.join(" ")
}

/// The lists of one filter, each with a name: lists of spans (two orders, three sizes of a page, one with previews)
/// and lists of traces (two orders, with the count of all).
fn lists(st: &Store, f: &Value) -> Vec<(String, String)> {
    let fl = filter(f);
    let mut out = Vec::new();
    for sort in [Sort::Newest, Sort::Oldest] {
        for limit in [1, 4, 25] {
            out.push((format!("spans, {sort:?}, pages of {limit}"), span_pages(st, &fl, sort, limit, None).0));
        }
        out.push((format!("spans with previews, {sort:?}, pages of 3"), span_pages(st, &fl, sort, 3, Some(24)).0));
        out.push((format!("traces, {sort:?}, pages of 2"), trace_pages(st, &json!({"anySpan": [f]}), sort, 2, false)));
    }
    out.push(("trace ids, pages of 3".into(), trace_pages(st, &json!({"anySpan": [f]}), Sort::Newest, 3, true)));
    out.push(("traces by their root, pages of 3".into(), trace_pages(st, &json!({"root": f}), Sort::Oldest, 3, false)));
    out
}

fn same_lists(when: &str, f: &Value, got: &[(String, String)], want: &[(String, String)]) {
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(160)..(at + 160).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs for the filter {f}\nwith packs ({} bytes): {:?}\nthe control ({} bytes): {:?}", a.len(), show(a), b.len(), show(b));
        }
    }
}

/// The frames that the searches of packs opened so far, and their plain bytes.
fn opened() -> (u64, u64) {
    let c = testing::pack_search_counts();
    (c[4], c[5])
}

/// A world of many small packs: runs, a pack for every two or three of them, dead rows, late spans, deleted runs.
fn world(seed: u64, tag: &str) -> (Pair, Rng) {
    let mut rng = Rng(0x7157_0000 + seed);
    let pieces = seed % 3 != 0;
    let mut p = Pair::new(&format!("{tag}{seed}"), pieces);
    let n = 14 + rng.below(8);
    traffic(&mut p, &mut rng, "a", n);
    let all = p.live_traces();
    let packed: Vec<String> = all.iter().filter(|_| !rng.one_in(5)).cloned().collect();
    let mut at = 0;
    while at < packed.len() {
        let n = 1 + rng.below(3);
        p.publish(&packed[at..(at + n).min(packed.len())]);
        at += n;
    }
    // Dead rows, late spans next to packed ones, a deleted packed run, and runs that stay live.
    for trace in packed.iter().step_by(3).take(5) {
        let mut spans = p.control().get_trace(trace).unwrap();
        spans.truncate(1 + rng.below(3));
        for s in &mut spans {
            match rng.below(3) {
                0 => {}
                1 => (s.input, s.output) = (words(&mut rng, 12, 1), words(&mut rng, 30, 1)),
                _ => (s.input, s.output) = (String::new(), String::new()),
            }
        }
        p.write(spans, true);
        let late = run(&mut rng, trace, 2, 9 * HOUR).into_iter().map(|mut s| {
            s.span_id = format!("late-{}", s.span_id);
            s
        });
        p.write(late.collect(), false);
    }
    if let Some(gone) = packed.get(1) {
        for st in p.both() {
            st.delete_trace(gone).unwrap();
        }
    }
    traffic(&mut p, &mut rng, "b", 3);
    // Some of the late spans go into packs of their own.
    let all = p.live_traces();
    let again: Vec<String> = all.iter().filter(|_| rng.one_in(3)).cloned().collect();
    for chunk in again.chunks(4) {
        p.publish(chunk);
    }
    p.commit();
    (p, rng)
}

/// THE PROPERTY TEST OF THE GATE. The random questions of gate 6b as lists: every page of each, in both orders,
/// against the control. Then the same lists in another order of the packs with another number of threads, and with
/// a memory account that has room for one pack: the same pages, the same frames, the same plain bytes.
#[test]
fn random_questions_as_lists_have_the_pages_of_the_control() {
    let _one = alone();
    let (mut filters, mut with_rows, mut refused, mut answers, mut orders, mut narrow_runs) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut texts = [0u64; 7];
    let before = testing::pack_search_counts();
    let mut memory_counts = [0u64; 8];
    for seed in list_seeds() {
        testing::CUT_ALL.set(seed % 2 == 0);
        let (mut p, mut rng) = world(seed, "lists");
        let rule = testing::pack_rule(p.packed()).unwrap();
        assert!(rule.packs >= 3 && rule.dead_rows > 0, "seed {seed}: {rule:?}");
        for round in 0..2 {
            for i in 0..18 {
                let f = tree(&mut rng, &p.pool, 1, &mut texts);
                let when = format!("seed {seed}, round {round}, filter {i}");
                let want = lists(p.control(), &f);
                testing::pack_search_order(1, 0);
                let start = opened();
                let got = lists(p.packed(), &f);
                let work = (opened().0 - start.0, opened().1 - start.1);
                same_lists(&when, &f, &got, &want);
                filters += 1;
                answers += want.len() as u64;
                refused += u64::from(want[0].1.starts_with("ERROR"));
                with_rows += u64::from(want[0].1 != "[]" && !want[0].1.starts_with("ERROR"));
                // Another order of the packs, another number of threads: the same pages, and the same frames.
                let (threads, order) = (1 + rng.below(8), rng.next() | 1);
                testing::pack_search_order(threads, order);
                let start = opened();
                let again = lists(p.packed(), &f);
                let work_again = (opened().0 - start.0, opened().1 - start.1);
                same_lists(&format!("{when}, {threads} threads, order {order:x}"), &f, &again, &want);
                assert_eq!(work_again, work, "{when}: the frames and the plain bytes with {threads} threads and the order {order:x}, filter {f}");
                orders += 1;
                // Room for one pack: every pack is asked alone, and the same frames open.
                if i % 3 == 0 {
                    let was = testing::set_pack_memory(5 << 20, 4 << 20);
                    let start = opened();
                    let narrow = lists(p.packed(), &f);
                    let work_narrow = (opened().0 - start.0, opened().1 - start.1);
                    let state = testing::pack_memory();
                    testing::set_pack_memory(was.0, was.1);
                    same_lists(&format!("{when}, memory for one pack"), &f, &narrow, &want);
                    assert_eq!(work_narrow, work, "{when}: the frames and the plain bytes with memory for one pack, filter {f}");
                    assert!(state.high <= state.limit, "{when}: the account held {} bytes, over its limit of {}", state.high, state.limit);
                    assert_eq!(state.counts[5], 0, "{when}: a reservation over the limit");
                    for (sum, n) in memory_counts.iter_mut().zip(state.counts) {
                        *sum += n;
                    }
                    narrow_runs += 1;
                }
                testing::pack_search_order(0, 0);
            }
            if round == 0 {
                // A reopen, and every run that is left in packs.
                p.reopen();
                p.publish(&p.live_traces());
            }
        }
        testing::CUT_ALL.set(false);
    }
    let after = testing::pack_search_counts();
    let searched: Vec<String> = testing::PACK_SEARCH_NAMES.iter().zip(after.iter().zip(before)).map(|(name, (a, b))| format!("{name}: {}", a - b)).collect();
    println!("pack_lists: {filters} filters ({with_rows} with a row in the control, {refused} refused by both), {answers} lists compared page by page, {orders} filters again in another order of the packs, {narrow_runs} with memory for one pack; kinds of text {texts:?}");
    println!("pack_lists: the searches of packs: {}", searched.join("; "));
    println!("pack_lists: the account in the runs with memory for one pack: {}", testing::PACK_MEMORY_NAMES.iter().zip(memory_counts).map(|(n, c)| format!("{n}: {c}")).collect::<Vec<_>>().join("; "));
    if list_seeds() == (0..8) {
        assert!(with_rows >= 100, "too few filters with a row: {with_rows}");
        assert!(texts.iter().all(|n| *n >= 20), "a kind of text was asked too seldom: {texts:?}");
        // The lists stopped early, the lane was used, and packs went for room.
        assert!(after[8] > before[8] && after[9] > before[9], "no list stopped before a pack or a frame");
        assert!(memory_counts[3] > 0 && memory_counts[2] > 0, "the lane or the eviction never ran: {memory_counts:?}");
    }
}

/// A store whose packs lie one after the other in time: `packs` packs of `runs` runs each. Every span has the word
/// `common` and the phrase `needle of pack <n>`; `shared words` stand in every span, apart from each other.
fn timeline(tag: &str, packs: usize, runs: usize, opts: Option<Options>) -> Pair {
    let mut p = Pair::new(tag, true);
    if let Some(opts) = opts {
        p.opts = opts;
        p.reopen();
    }
    for k in 0..packs {
        let mut traces = Vec::new();
        for r in 0..runs {
            let trace = format!("t{k:03}-{r}");
            let at = (k * runs + r) as i64 * 10_000;
            let spans: Vec<Span> = (0..3)
                .map(|i| {
                    let mut s = Span::new(&trace, format!("{trace}-s{i}"), "tool_call", at + i * 100);
                    s.input = format!("common filler{k}; {LONG} {i}; the needle of pack {k} run {r}. {}tail{i}", "padding ".repeat(90));
                    s.output = format!("answer {i} of run {r}");
                    s
                })
                .collect();
            p.write(spans, false);
            traces.push(trace);
        }
        p.publish(&traces);
    }
    p
}

/// A phrase of ten words that every span of `timeline` has. It is longer than the lists of a pack (8 words), so
/// the lists are sure of no row and every row needs its text.
const LONG: &str = "shared words of every step alpha beta gamma delta epsilon zeta";

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}
fn phrase(w: &str) -> Filter {
    Filter { text: Some(Text::Phrase(w.into())), ..Default::default() }
}

/// A list of the newest rows asks the newest packs only, and opens frames only while one can have a row of the
/// page. Each next page goes on from its cursor and asks no pack that lies before it.
#[test]
fn a_list_of_the_newest_rows_stops_before_the_old_packs() {
    let _one = alone();
    let p = timeline("early", 40, 2, None);
    assert_eq!(testing::pack_rule(p.packed()).unwrap().packs, 40);
    let delta = |f: &dyn Fn() -> String| -> (String, [u64; 16]) {
        let before = testing::pack_search_counts();
        let got = f();
        let after = testing::pack_search_counts();
        (got, std::array::from_fn(|i| after[i] - before[i]))
    };
    for sort in [Sort::Newest, Sort::Oldest] {
        // One word: the lists answer, no frame opens, and only the first group of packs is asked.
        let fl = word("common");
        let page = |st: &Store, limit: usize| said(st.search_query(&SearchQuery { filter: fl.clone(), sort, limit, ..Default::default() }));
        let (got, d) = delta(&|| page(p.packed(), 5));
        assert_eq!(got, page(p.control(), 5), "{sort:?}");
        assert_eq!((d[1], d[4]), (testing::PACK_FIRST_GROUP as u64, 0), "{sort:?}: packs asked and frames opened for a page of 5: {d:?}");
        assert_eq!(d[8], 40 - testing::PACK_FIRST_GROUP as u64, "{sort:?}: packs that were not asked: {d:?}");
        // A phrase whose rows need their text: the frames of the best packs only.
        let fl = phrase(LONG);
        let page = |st: &Store, limit: usize| said(st.search_query(&SearchQuery { filter: fl.clone(), sort, limit, ..Default::default() }));
        let (got, top) = delta(&|| page(p.packed(), 5));
        assert_eq!(got, page(p.control(), 5), "{sort:?}");
        let (_, all) = delta(&|| said(p.packed().count(&fl)));
        assert!(top[4] > 0 && top[4] * 4 <= all[4], "{sort:?}: a page of 5 opened {} frames, and the count {}", top[4], all[4]);
        assert!(top[1] <= testing::PACK_FIRST_GROUP as u64 && top[8] >= 36, "{sort:?}: {top:?}");
        // A page of 2: the first frame of the best pack has its rows, and no other frame of that pack opens.
        let (got, two) = delta(&|| page(p.packed(), 2));
        assert_eq!(got, page(p.control(), 2), "{sort:?}");
        assert!(two[9] > 0 && two[4] < top[4], "{sort:?}: a page of 2 opened {} frames and left {} closed", two[4], two[9]);
        // Every page to the end: the list of the control, and no pack before the cursor is asked again.
        let (want, _) = span_pages(p.control(), &fl, sort, 7, None);
        let before = testing::pack_search_counts();
        let (got, pages) = span_pages(p.packed(), &fl, sort, 7, None);
        let after = testing::pack_search_counts();
        assert_eq!(got, want, "{sort:?}");
        let asked = after[1] - before[1];
        assert!(pages >= 30 && asked <= pages * 8, "{sort:?}: {pages} pages asked {asked} packs: each page asks the packs near its cursor");
    }
    // A page larger than the list that is kept in groups asks every pack, as a count does.
    let fl = word("common");
    let big = testing::PACK_TOP_MOST + 1;
    let (got, d) = delta(&|| said(p.packed().search_query(&SearchQuery { filter: fl.clone(), limit: big, ..Default::default() })));
    assert_eq!(got, said(p.control().search_query(&SearchQuery { filter: fl.clone(), limit: big, ..Default::default() })));
    assert_eq!(d[1], 40, "{d:?}");
}

/// THE WORK LIMIT (8.4). A count over it is refused before a frame opens, with the bytes that it needs. A list is
/// refused when its frames pass the limit in the middle of a page: an error, never a short page. The refusal is
/// the same with every number of threads, in every order of the packs, and with memory for one pack.
#[test]
fn a_call_over_the_work_limit_is_refused_and_says_so() {
    let _one = alone();
    // What the whole count must read, with no limit that matters.
    let free = timeline("limit-free", 12, 2, None);
    let fl = phrase(LONG);
    let before = opened();
    let all = free.packed().count(&fl).unwrap();
    let (frames, need) = (opened().0 - before.0, opened().1 - before.1);
    assert_eq!(all, free.control().count(&fl).unwrap());
    assert!(frames >= 12 && need > 4_000, "{frames} frames, {need} bytes");
    drop(free);

    // Half of it: a first group of four packs fits, twelve packs do not.
    let small = need / 2;
    let opts = Options { commit_interval: None, durability: Durability::None, pack_scan_bytes: small, ..Default::default() };
    let p = timeline("limit", 12, 2, Some(opts));
    let refusal = |r: String| {
        assert!(r.starts_with("ERROR invalid query: text: this search"), "{r}");
        assert!(r.contains("over the limit of") && r.contains("pack_scan_bytes"), "{r}");
        r
    };
    let mut seen: Vec<[String; 4]> = Vec::new();
    for (threads, order, narrow) in [(1, 0, false), (2, 7, false), (4, 99, false), (8, 12345, false), (3, 5, true), (1, 0, true)] {
        testing::pack_search_order(threads, order);
        let was = narrow.then(|| testing::set_pack_memory(5 << 20, 4 << 20));
        // A count: refused before a frame opens, and the words say the bytes that it needs.
        let before = testing::pack_search_counts();
        let count = refusal(said(p.packed().count(&fl)));
        let after = testing::pack_search_counts();
        assert_eq!((after[4] - before[4], after[10] - before[10]), (0, 1), "a refused count opened a frame");
        assert!(count.contains(&format!("must read {need} bytes")) && count.contains(&format!("the limit of {small} bytes")), "{count}");
        // A list of traces costs what a count costs.
        let traces = refusal(said(p.packed().find_traces(&serde_json::from_value(json!({"anySpan": [{"text": {"phrase": LONG}}]})).unwrap())));
        // A small page stays under the limit: the page of the control.
        let one = said(p.packed().search_query(&SearchQuery { filter: fl.clone(), limit: 2, ..Default::default() }));
        assert_eq!(one, said(p.control().search_query(&SearchQuery { filter: fl.clone(), limit: 2, ..Default::default() })));
        // A page that needs more frames than the limit: an error, never the rows that were found so far.
        let page = refusal(said(p.packed().search_query(&SearchQuery { filter: fl.clone(), limit: 60, ..Default::default() })));
        assert!(page.contains("for the first rows of its list and must read more"), "{page}");
        // All pages of a small size: each page is under the limit, so the whole list comes.
        let (pages, _) = span_pages(p.packed(), &fl, Sort::Newest, 3, None);
        assert_eq!(pages, span_pages(p.control(), &fl, Sort::Newest, 3, None).0);
        // One word needs no frame: never refused.
        assert_eq!(p.packed().count(&word("common")).unwrap(), p.control().count(&word("common")).unwrap());
        if let Some(was) = was {
            let state = testing::pack_memory();
            testing::set_pack_memory(was.0, was.1);
            assert!(state.high <= state.limit && state.counts[5] == 0, "{state:?}");
        }
        seen.push([count, traces, one, page]);
    }
    testing::pack_search_order(0, 0);
    assert!(seen.iter().all(|s| *s == seen[0]), "a refusal that depends on the threads, the order or the memory: {seen:?}");
}

/// Every record of the log of a store, as a log sink gets it.
#[derive(Default)]
struct Tape(Mutex<Vec<(u64, Vec<u8>)>>);
impl LogSink for Tape {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(self.0.lock().unwrap().last().map_or(SinkHolds::Nothing, |r| SinkHolds::UpTo(r.0)))
    }
    fn keep(&self, _: u64, _: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let mut kept = self.0.lock().unwrap();
        for r in records.iter() {
            kept.push((r.seq(), r.blocks().flatten().copied().collect()));
        }
        Ok(())
    }
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &to.join(e.file_name())),
            false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

/// A DELETE BY A FILTER AND THE WORK LIMIT (8.4). Over the limit at its first run: refused, nothing is deleted, and
/// the log says so, so a later open with any limit deletes nothing. Under the limit at its first run: it runs, and
/// a replay of its record runs it again also when the limit of that open is smaller.
#[test]
fn a_delete_by_a_filter_over_the_work_limit_live_and_at_a_replay() {
    let _one = alone();
    let dir = Dir::new("limit-delete");
    let first = dir.0.join("first");
    let tape = std::sync::Arc::new(Tape::default());
    let opts = |scan: u64| Options { commit_interval: None, durability: Durability::Disk, pack_scan_bytes: scan, ..Default::default() };
    let st = Store::open(&first, Options { log_sink: Some(tape.clone()), ..opts(u64::MAX) }).unwrap();
    for t in 0..8i64 {
        let spans: Vec<Span> = (0..3)
            .map(|i| {
                let mut s = Span::new(format!("t{t}"), format!("s{i}"), "tool_call", t * 1000 + i);
                s.input = format!("common filler{t} step {i}; {} one two three four five six; tail", if t % 2 == 0 { "please remove this run" } else { "please keep this run" });
                s
            })
            .collect();
        st.write(spans).unwrap();
        st.commit().unwrap();
        testing::publish_packs(&st, &[format!("t{t}")], Some(small_shape())).unwrap();
    }
    let fl = phrase("please remove this run one two three four five six");
    let before = opened();
    assert_eq!(st.count(&fl).unwrap(), 12);
    let need = opened().1 - before.1;
    assert!(need > 0, "the phrase must need frames");
    st.close().unwrap();
    // The store before any delete: three copies of its folder.
    let copies: Vec<PathBuf> = ["refused", "ran", "no-outcome", "no-outcome-with-room"].iter().map(|n| dir.0.join(n)).collect();
    for c in &copies {
        copy_dir(&first, c);
    }
    let what = DeleteTraces::Filter(TraceFilter { any_span: vec![fl.clone()], ..Default::default() });
    let traces = |st: &Store| st.find_trace_ids(&TraceQuery { limit: 100, sort: Sort::Oldest, ..Default::default() }).unwrap().trace_ids;
    let all: Vec<String> = (0..8).map(|t| format!("t{t}")).collect();
    let kept: Vec<String> = (0..8).filter(|t| t % 2 == 1).map(|t| format!("t{t}")).collect();

    // 1. Over the limit at the first run: refused, and the log says so.
    let st = Store::open(&copies[0], opts(need - 1)).unwrap();
    let e = st.delete_traces(&what).unwrap_err().to_string();
    assert!(e.starts_with("invalid query: text: this search must read") && e.contains("pack_scan_bytes"), "{e}");
    assert_eq!(traces(&st), all, "a refused delete took a trace");
    st.close().unwrap();
    // The next open has no limit that matters: the record is in the log as refused, and nothing is deleted.
    let st = Store::open(&copies[0], opts(u64::MAX)).unwrap();
    assert_eq!(traces(&st), all, "a delete that was refused in its first run ran at a replay");
    st.close().unwrap();

    // 2. Under the limit at the first run: the records of the delete, as the log has them.
    let at = tape.0.lock().unwrap().len();
    let st = Store::open(&first, Options { log_sink: Some(tape.clone()), ..opts(need) }).unwrap();
    assert_eq!(st.delete_traces(&what).unwrap().traces_deleted, 4);
    assert_eq!(traces(&st), kept);
    st.close().unwrap();
    let records: Vec<(u64, Vec<u8>)> = tape.0.lock().unwrap()[at..].to_vec();
    assert_eq!(records.len(), 2, "a delete and its outcome");
    // A replay with the outcome "ran", in an open with a limit of 1 byte: the limit is lifted, the same traces go.
    // And a replay of a log that stops before the outcome: that open decides, with its own limit.
    for (c, n, scan, want) in [(&copies[1], 2, 1, &kept), (&copies[2], 1, 1, &all), (&copies[3], 1, need, &kept)] {
        let wal = testing::live(c).join("wal");
        std::fs::create_dir_all(&wal).unwrap();
        for (seq, bytes) in &records[..n] {
            std::fs::write(wal.join(format!("{seq:020}.log")), bytes).unwrap();
        }
        let st = Store::open(c, opts(scan)).unwrap();
        assert_eq!(&traces(&st), want, "{c:?}: {n} records of the delete, a limit of {scan} bytes");
        st.close().unwrap();
        if want == &all {
            // The open decided "refused" and wrote it down: the delete is over for every later open.
            let st = Store::open(c, opts(u64::MAX)).unwrap();
            assert_eq!(&traces(&st), want, "{c:?}: the outcome of the open was not kept");
            st.close().unwrap();
        }
    }
}

/// 200 PACKS WITH ROOM FOR 5. The account has room for the readers of five packs and the work of one thread. Counts
/// and lists over all 200 are those of the control; packs leave memory and come back; the account is never over
/// its limit, and nothing is forced.
#[test]
fn two_hundred_packs_with_room_for_five() {
    let _one = alone();
    let p = timeline("two-hundred", 200, 1, None);
    assert_eq!(testing::pack_rule(p.packed()).unwrap().packs, 200);
    // The size of one open pack, and of its open.
    p.packed().count(&word("common")).unwrap();
    let (open_now, reader, bound) = testing::pack_loaded(p.packed()).unwrap();
    assert_eq!(open_now, 200, "with the start limit every pack stays open");
    assert!(reader > 0 && bound >= reader);
    // Room: five opens, and what one thread needs for one pack and one frame (the sets, the states, the frame).
    let work = 3 << 20;
    let (limit, floor) = (5 * bound + 2 * work, work);
    let was = testing::set_pack_memory(limit, floor);
    assert_eq!(testing::pack_loaded(p.packed()).unwrap().0, 0, "a smaller limit lets every open pack go");
    let mut most_open = 0;
    let filters = [word("common"), phrase(LONG), phrase("needle of pack 17"), word("filler150"), Filter { text: Some(Text::Contains("eedle of pa".into())), ..Default::default() }];
    for (round, threads) in [1usize, 4, 8].into_iter().enumerate() {
        testing::pack_search_order(threads, round as u64 * 77);
        for fl in &filters {
            assert_eq!(said(p.packed().count(fl)), said(p.control().count(fl)), "{fl:?}");
            most_open = most_open.max(testing::pack_loaded(p.packed()).unwrap().0);
            for sort in [Sort::Newest, Sort::Oldest] {
                assert_eq!(span_pages(p.packed(), fl, sort, 40, None).0, span_pages(p.control(), fl, sort, 40, None).0, "{fl:?} {sort:?}");
                most_open = most_open.max(testing::pack_loaded(p.packed()).unwrap().0);
            }
            let q = json!({"anySpan": [serde_json::to_value(fl).unwrap()]});
            assert_eq!(trace_pages(p.packed(), &q, Sort::Newest, 50, false), trace_pages(p.control(), &q, Sort::Newest, 50, false), "{fl:?}");
        }
        // A whole trace by its id reads its pack through the same account.
        assert_eq!(said(p.packed().get_trace("t150-0")), said(p.control().get_trace("t150-0")));
    }
    testing::pack_search_order(0, 0);
    let state = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    println!(
        "pack_lists: 200 packs, a reader of {reader} bytes and an open of at most {bound} bytes; limit {limit}, floor {floor}; the most held {}; at most {most_open} packs open after a call; {}",
        state.high,
        testing::PACK_MEMORY_NAMES.iter().zip(state.counts).map(|(n, c)| format!("{n}: {c}")).collect::<Vec<_>>().join("; ")
    );
    assert!(state.high <= limit, "the account held {} bytes, over its limit of {limit}", state.high);
    assert_eq!(state.counts[5], 0, "a reservation over the limit");
    assert!(most_open <= (limit - floor) / reader.max(1), "{most_open} packs were open at once");
    assert!(state.counts[2] > 200 && state.counts[6] > 400, "packs must leave memory and come back: {:?}", state.counts);
}

/// A DELETE, AN UPDATE AND A PUBLISH NEXT TO A READER. Readers walk every page of lists while a writer replaces
/// packed spans, deletes runs and publishes packs. The rows of the runs that nobody touches are in every list, in
/// their order, once each. A read-only store that follows reads too.
#[test]
fn a_delete_an_update_and_a_publish_next_to_a_reader() {
    let _one = alone();
    let mut p = Pair::new("next-to", true);
    // The quiet runs: written once, some packed at the start, some packed while the readers run.
    for t in 0..24 {
        let spans: Vec<Span> = (0..4)
            .map(|i| {
                let mut s = Span::new(format!("quiet{t:02}"), format!("q{t:02}-{i}"), "tool_call", t * 1000 + i);
                s.input = format!("steady words of quiet run {t}; marker quietmark step {i}.");
                s.output = "done quietly".into();
                s
            })
            .collect();
        p.write(spans, false);
    }
    // The busy runs: the writer replaces their spans, deletes them, writes them again.
    let busy = |t: i64, round: i64| -> Vec<Span> {
        (0..3)
            .map(|i| {
                let mut s = Span::new(format!("busy{t:02}"), format!("b{t:02}-{i}"), "tool_call", 500 + t * 1000 + i);
                s.input = format!("steady words of busy run {t} round {round}; marker busymark step {i}.");
                s
            })
            .collect()
    };
    for t in 0..12 {
        p.write(busy(t, 0), false);
    }
    p.commit();
    let quiet: Vec<String> = (0..24).map(|t| format!("quiet{t:02}")).collect();
    p.publish(&quiet[..8]);
    let want_quiet = |sort: Sort| span_pages(p.control(), &word("quietmark"), sort, 1000, None).0;
    let want = [want_quiet(Sort::Newest), want_quiet(Sort::Oldest)];
    assert_eq!(want[0].matches('/').count(), 96);
    let reader_store = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let lists = AtomicU64::new(0);
    let packed = p.packed();
    std::thread::scope(|s| {
        for r in 0..3 {
            let (stop, lists, want, reader_store) = (&stop, &lists, &want, &reader_store);
            s.spawn(move || {
                let st = if r == 2 { reader_store } else { packed };
                let mut k = 0usize;
                while !stop.load(Relaxed) {
                    k += 1;
                    if r == 2 {
                        st.refresh().unwrap();
                    }
                    let (sort, w) = if k % 2 == 0 { (Sort::Newest, &want[0]) } else { (Sort::Oldest, &want[1]) };
                    // One page of everything: the rows of one commit.
                    let (all, _) = span_pages(st, &word("quietmark"), sort, 1000, None);
                    assert_eq!(&all, w, "reader {r}: the quiet rows in one page");
                    // Small pages: each page is of a later commit, and the quiet rows do not change.
                    let (pages, _) = span_pages(st, &phrase("marker quietmark step"), sort, 7, None);
                    let rows: Vec<&str> = pages.split(['[', ']', ' ']).filter(|x| !x.is_empty()).collect();
                    let whole: Vec<&str> = w.split(['[', ']', ' ']).filter(|x| !x.is_empty()).collect();
                    assert_eq!(rows, whole, "reader {r}: the quiet rows page by page");
                    // The busy rows: a list of one commit has each span once at most, in its order.
                    let list = st.search_query(&SearchQuery { filter: word("steady"), sort, limit: 1000, ..Default::default() }).unwrap();
                    let mut ids: Vec<(i64, String)> = list.spans.iter().map(|s| (s.started_at, s.span_id.clone())).collect();
                    let sorted = ids.windows(2).all(|w| if sort == Sort::Newest { w[0].0 >= w[1].0 } else { w[0].0 <= w[1].0 });
                    assert!(sorted, "reader {r}: a list out of its order");
                    ids.sort();
                    let n = ids.len();
                    ids.dedup();
                    assert_eq!(ids.len(), n, "reader {r}: a span twice in one list");
                    assert!(n >= 96, "reader {r}: quiet rows are missing from a list of {n} rows");
                    lists.fetch_add(3, Relaxed);
                }
            });
        }
        // The writer: 12 rounds of a publish, an update of packed spans, a delete, a write.
        let mut rng = Rng(77);
        for round in 1..=12i64 {
            let t = rng.below(12) as i64;
            packed.upsert(busy(t, round)).unwrap();
            packed.commit().unwrap();
            testing::publish_packs(packed, &[format!("busy{t:02}"), format!("busy{:02}", (t + 1) % 12)], Some(small_shape())).unwrap();
            if round <= 8 {
                testing::publish_packs(packed, &quiet[8 + 2 * (round as usize - 1)..8 + 2 * round as usize], Some(small_shape())).unwrap();
            }
            let gone = rng.below(12) as i64;
            packed.delete_trace(&format!("busy{gone:02}")).unwrap();
            packed.upsert(busy((gone + 5) % 12, round)).unwrap();
            if round % 3 == 0 {
                packed.delete_traces(&DeleteTraces::Filter(TraceFilter { any_span: vec![phrase(&format!("busy run {}", (gone + 2) % 12))], ..Default::default() })).unwrap();
            }
            packed.commit().unwrap();
            // The readers get some lists at every commit.
            let seen = lists.load(Relaxed);
            let wait = std::time::Instant::now();
            while lists.load(Relaxed) < seen + 6 && wait.elapsed() < std::time::Duration::from_secs(60) {
                std::thread::yield_now();
            }
        }
        stop.store(true, Relaxed);
    });
    let n = lists.load(Relaxed);
    println!("pack_lists: {n} lists next to 12 rounds of an update, a publish, a delete; {:?}", testing::pack_rule(p.packed()).unwrap());
    assert!(n >= 72, "the readers got {n} lists");
    assert!(testing::pack_rule(p.packed()).unwrap().packs >= 20);
    drop(reader_store);
}

/// Finding 6 of the review of gate 6a: a long phrase read the same pages of the lists again and again (31,972 reads
/// for one word 4,000 times). Now a word of a part is read once, and the longer lists stop at `PART_PAGES` pages
/// for one part. The count is the same.
#[test]
fn a_long_phrase_reads_a_bounded_number_of_pages() {
    use magpiedb::internals::pack::read::Pack;
    use magpiedb::internals::pack::search::{Limits, Question, Rows, PART_PAGES};
    use magpiedb::internals::pack::util::{Bits, Res};
    use magpiedb::internals::pack::write::Writer;
    struct All;
    impl Rows for All {
        fn dead(&self, _: usize) -> Option<&Bits> {
            None
        }
        fn start(&self, _: usize, _: usize) -> Res<i64> {
            Ok(0)
        }
        fn fact(&self, _: usize, _: &Filter) -> Res<Bits> {
            unreachable!()
        }
    }
    let _one = alone();
    let dir = Dir::new("pages");
    let three = ["alpha", "beta", "gamma"];
    let long = |n: usize| (0..n).map(|i| three[i % 3]).collect::<Vec<_>>().join(" ");
    let mut w = Writer::new(&dir.0, small_shape()).unwrap();
    for k in 0..120 {
        // Every row has the long run of words; every third row is cut short of 2,000 words.
        let n = if k % 3 == 0 { 1_500 } else { 3_000 };
        assert!(w.row(&format!("row{k} starts. {} ends row{k}", long(n)), "ok", k as i64).unwrap().is_none());
        if k % 4 == 3 {
            w.end_trace().unwrap();
        }
    }
    let path = dir.0.join("1.pack");
    w.finish(&path, 1, 1).unwrap();
    let pack = Pack::open(Box::new(std::fs::read(&path).unwrap()), 1, 1).unwrap();
    assert!(pack.lists() >= 3, "the pack has no longer lists: {}", pack.lists());
    let mut most = 0;
    for (words, rows) in [(2, 120), (30, 120), (400, 120), (1_500, 120), (2_000, 80), (2_999, 80), (3_001, 0)] {
        let q = Question::new(&phrase(&long(words))).unwrap();
        let (n, work) = q.count(&[&pack], &All, &Limits { threads: 1, ..Default::default() }).unwrap();
        assert_eq!(n, rows, "a phrase of {words} words");
        // Three different words: three reads of list 1. Then the longer lists, with their bound.
        assert!(work.pages <= 3 + PART_PAGES + pack.lists() as u64, "a phrase of {words} words read {} pages of lists", work.pages);
        most = most.max(work.pages);
    }
    println!("pack_lists: a phrase of up to 3,001 words read at most {most} pages of lists (the bound of one part: {PART_PAGES})");
}

/// ROWS AT ONE TIME ARE ORDERED BY THEIR IDS, which a pack does not know. Many spans of many packs and of live
/// runs start at the same millisecond, and the smallest ids are in the packs that are asked last. Every page of
/// every size is the page of the control: no pack and no frame at the time of the cut or of the cursor is left
/// out, and none after it is left out because rows before the cursor were counted.
///
/// Two worlds. `mixed`: every run has all three times of the store. Not mixed: three packs and their frames share
/// one time, and the next three packs have the next time.
#[test]
fn rows_at_one_time_come_in_the_order_of_their_ids() {
    let _one = alone();
    for mixed in [false, true] {
        rows_at_one_time(mixed);
    }
}

fn rows_at_one_time(mixed: bool) {
    let mut p = Pair::new(&format!("ties-{mixed}"), true);
    for k in 0..14usize {
        let mut traces = Vec::new();
        for r in 0..2 {
            // Few times for all spans of the store. The ids fall while the packs rise.
            let trace = format!("t{:02}-{r}", 40 - k);
            let spans: Vec<Span> = (0..4)
                .map(|i| {
                    let at = if mixed { [1_000, 1_000, 2_000, 3_000][(k + i) % 4] } else { 1_000 * (k as i64 / 3) };
                    let mut s = Span::new(&trace, format!("s{:03}-{r}-{i}", 500 - 7 * k - i), "tool_call", at);
                    s.input = format!("common filler{k}; {LONG} {i}; {}tail", "padding ".repeat(90));
                    s
                })
                .collect();
            p.write(spans, false);
            traces.push(trace);
        }
        // Two of each seven runs stay live, next to the packs.
        if k % 7 != 3 {
            p.publish(&traces);
        }
    }
    p.commit();
    assert_eq!(testing::pack_rule(p.packed()).unwrap().packs, 12);
    let before = testing::pack_search_counts();
    let mut lists = 0;
    for fl in [word("common"), phrase(LONG), Filter { text: Some(Text::Words("common".into())), from: Some(1_000), to: Some(2_001), ..Default::default() }] {
        for sort in [Sort::Newest, Sort::Oldest] {
            for limit in [1, 2, 3, 5, 8, 13, 40] {
                for (threads, order) in [(1, 0), (4, limit as u64 * 31 + 1)] {
                    testing::pack_search_order(threads, order);
                    assert_eq!(span_pages(p.packed(), &fl, sort, limit, None).0, span_pages(p.control(), &fl, sort, limit, None).0, "mixed {mixed}: {fl:?}, {sort:?}, pages of {limit}, {threads} threads");
                    lists += 1;
                }
            }
        }
    }
    testing::pack_search_order(0, 0);
    let after = testing::pack_search_counts();
    // With mixed times every pack has a row at the best time, so no pack can be left out: the pages are the proof.
    println!("pack_lists: times mixed in a run: {mixed}: {lists} lists of rows at few times, page by page; packs asked {}, packs not asked {}, frames not opened {}", after[1] - before[1], after[8] - before[8], after[9] - before[9]);
}
