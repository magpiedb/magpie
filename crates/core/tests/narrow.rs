//! The search inside a filter (ANU-72 build step 3, gate 4b; docs/DESIGN-PIECES.md "Gate 4b", point 9; D188 to
//! D191): a flat level with a text and a key tests the live documents of its shortest key's list directly.
//!
//! THE RULE OF THESE TESTS: every answer is the answer of a control store (pieces off, or whole texts) and of the
//! scan search on the same store (`testing::scan_search`, the reference). A test of a semantic rule runs on the
//! policy `Direct` (no fallback: a stop is an error), so that a wrong direct test cannot hide behind a right whole
//! answer; a test of the fuel or the budget runs on `Adaptive`, which falls back.

use magpiedb::testing::{HandPiece, HandText, Narrow};
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-narrow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A store with pieces and its control store with none.
fn two(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?], dirs))
}

/// Two stores opened with `pieces` off: the first gets layouts by hand, the second the whole texts.
fn two_by_hand(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-hand")), dir(&format!("{tag}-control"))];
    let opts = Options { pieces: false, ..manual() };
    Ok(([Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts)?], dirs))
}

fn close(stores: [Store; 2], dirs: [std::path::PathBuf; 2]) -> Result<()> {
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn run(tag: &str, from: usize, n: usize) -> String {
    (from..from + n).map(|i| format!("{tag}w{i}")).collect::<Vec<_>>().join(" ")
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history and a new message, and answers.
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            let mut s = sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer);
            s.session_id = Some(format!("session-{}", &trace[..2]));
            s.user_id = Some(format!("user-{}", trace.len()));
            s
        })
        .collect()
}

fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// The store on its policy, the scan of the store and the control: one answer. Returns the count.
fn same(st: &Store, control: &Store, f: &Filter) -> u64 {
    let got = answer(st, f);
    let was = testing::scan_search(st, true);
    let scan = answer(st, f);
    testing::scan_search(st, was);
    let want = answer(control, f);
    assert_eq!(got, want, "{f:?}: the search");
    assert_eq!(scan, want, "{f:?}: the scan search");
    control.count(f).unwrap_or(0)
}

/// One count on the store with the log of the fuel on: (the counts of that call, the log of its charges).
fn logged(st: &Store, f: &Filter) -> ([u64; testing::FAST_COUNT], Vec<(String, u64)>) {
    testing::log_fuel(st, true);
    let before = testing::fast_counts(st);
    let _ = st.count(f);
    let n = since(st, before);
    testing::log_fuel(st, false);
    (n, testing::fuel_log(st))
}

/// The counts of a store since `before`.
fn since(st: &Store, before: [u64; testing::FAST_COUNT]) -> [u64; testing::FAST_COUNT] {
    let now = testing::fast_counts(st);
    std::array::from_fn(|i| now[i] - before[i])
}

const DIRECT: usize = 15;
const WHOLE: usize = 16;
const NO_FUEL: usize = 17;
const NO_ROOM: usize = 18;
const TESTED: usize = 19;
const YES: usize = 20;
const HOLDS: usize = 22;
const OVER: usize = 23;
const POSITIONS: usize = 24;
const CURSORS: usize = 25;
const NO_TRY: usize = 26;
const CELLS: usize = 9;

fn lay(first: u64, pieces: &[(Option<u64>, &str)]) -> (String, HandText) {
    let mut text = String::new();
    let mut layout = HandText { first, pieces: Vec::new() };
    for (to, w) in pieces {
        text.push_str(w);
        layout.pieces.push(match to {
            None => HandPiece::Own(w.len()),
            Some(n) => HandPiece::Pointer(*n, w.len()),
        });
    }
    (text, layout)
}

/// Writes the spans to a store laid out by hand (their layouts: input, output) and to its control (whole texts).
fn put_hand(stores: &[Store; 2], spans: &[(Span, [Option<HandText>; 2])]) -> Result<()> {
    for (st, by_hand) in stores.iter().zip([true, false]) {
        if by_hand {
            testing::BY_HAND.with_borrow_mut(|m| {
                for (s, l) in spans.iter().filter(|x| x.1.iter().any(Option::is_some)) {
                    m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back(l.clone());
                }
            });
        }
        st.write(spans.iter().map(|x| x.0.clone()).collect::<Vec<_>>())?;
        st.commit()?;
    }
    Ok(())
}

fn with(f: Filter, t: Text) -> Filter {
    Filter { text: Some(t), ..f }
}

fn tid(t: &str) -> Filter {
    Filter { trace_id: Some(t.into()), ..Default::default() }
}

/// T2: a phrase next to a trace id: the candidates are the live spans of the trace in a segment, and no cell of B
/// is made (the direct path reads no other trace). With a miss, a near miss, and a phrase of another trace.
#[test]
fn a_phrase_next_to_a_trace_id_tests_the_trace_only() -> Result<()> {
    let (stores, dirs) = two("trace")?;
    for t in 0..4 {
        let spans = chat(&format!("t{t}"), t * 1_000, 8, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let before = testing::fast_counts(&stores[0]);
    let finds = [
        (tid("t1"), Text::phrase(&format!("{} {}", run("t1a2", 37, 3), run("t1q3", 0, 3)))),
        (tid("t1"), Text::phrase(&run("t1q0", 5, 14))),
        (tid("t2"), Text::words("t2a4w7")),
        (tid("t1"), Text::phrase("t1q0w5 t1q0w7")),
        (tid("t1"), Text::phrase(&run("t2q0", 5, 4))),
        (tid("t3"), Text::phrase("no such words")),
    ];
    for (f, t) in &finds {
        same(&stores[0], &stores[1], &with(f.clone(), t.clone()));
    }
    let n = since(&stores[0], before);
    assert!(n[DIRECT] > 0 && n[TESTED] > 0 && n[YES] > 0 && n[HOLDS] > 0, "the direct path answered: {n:?}");
    assert_eq!((n[CELLS], n[NO_FUEL], n[NO_ROOM], n[OVER]), (0, 0, 0, 0), "no cell of B, no stop, no step over its charge: {n:?}");
    // Each segment's candidates are the spans of the trace in it: 8 for each call of the query (count, search,
    // and the scan run of `same` does not enter the direct path).
    assert!(n[TESTED] <= 8 * 2 * finds.len() as u64, "only the trace's spans were tested: {n:?}");
    close(stores, dirs)
}

/// An owner of six pieces of six words (numbers 1 to 6), and spans that point to them in the same trace and hour.
fn hand_hour(stores: &[Store; 2], name_of_owner: &str) -> Result<()> {
    let p: Vec<String> = (1..=6).map(|i| words(&format!("p{i}"), 6)).collect();
    let own = words("own", 6);
    let ps = |i: usize| p[i - 1].as_str();
    let mut owner = sp("t", "owner", 1_000, "", "");
    let (text, l) = lay(1, &(1..=6).map(|i| (None, ps(i))).collect::<Vec<_>>());
    (owner.input, owner.name) = (text, name_of_owner.into());
    let mut a = sp("t", "a", 1_010, "", "");
    let (text, la) = lay(100, &[(Some(1), ps(1)), (Some(2), ps(2)), (Some(3), ps(3)), (None, &own)]);
    (a.input, a.name) = (text, "reader".into());
    let mut b = sp("t", "b", 1_020, "", "");
    let x = words("x", 3);
    let (text, lb) = lay(200, &[(Some(5), ps(5)), (None, &x), (Some(2), ps(2))]);
    (b.input, b.name) = (text, "reader".into());
    let mut c = sp("t", "c", 1_030, "", "");
    let y = words("y", 3);
    let (text, lc) = lay(300, &[(None, &y), (Some(4), ps(4))]);
    (c.output, c.name) = (text, "reader".into());
    put_hand(stores, &[(owner, [Some(l), None]), (a, [Some(la), None]), (b, [Some(lb), None]), (c, [None, Some(lc)])])
}

/// T3 and T5: the direct test of a phrase in texts with pointers, on the policy `Direct`: inside a piece, over a
/// seam, over three pieces, long and short, near misses, a match in the output only, own text of a pointer text;
/// the key `name` that the owner does not have (the owners are never filtered by the keys).
#[test]
fn the_direct_test_of_a_phrase_with_pointers() -> Result<()> {
    let (stores, dirs) = two_by_hand("pointers")?;
    hand_hour(&stores, "writer")?;
    testing::narrow(&stores[0], Narrow::Direct);
    let before = testing::fast_counts(&stores[0]);
    let phrases = [
        "p2w1 p2w2 p2w3".to_string(),
        "p1w5 p2w0".to_string(),
        format!("p1w5 {} p3w0", run("p2", 0, 6)),
        format!("p1w4 p1w5 {} p3w0 p3w1", run("p2", 0, 6)),
        "p5w5 xw0 xw1 xw2 p2w0".to_string(),
        "p1w5 p3w0".to_string(),
        "p2w5 p2w0".to_string(),
        "p4w1 p4w2".to_string(),
        "yw2 p4w0 p4w1".to_string(),
        "ownw2 ownw3".to_string(),
        "p3w5 ownw0".to_string(),
        "p6w0 p6w1".to_string(),
    ];
    let mut found = 0;
    for ph in &phrases {
        for key in [tid("t"), Filter { name: Some("reader".into()), ..Default::default() }, Filter { trace_id: Some("t".into()), name: Some("reader".into()), ..Default::default() }] {
            found += same(&stores[0], &stores[1], &with(key, Text::phrase(ph)));
        }
        same(&stores[0], &stores[1], &with(tid("t"), Text::words(ph)));
    }
    let n = since(&stores[0], before);
    assert!(found >= 20 && n[HOLDS] > 0 && n[YES] > 0 && n[DIRECT] > 0, "found {found}, counts {n:?}");
    assert_eq!(n[OVER], 0, "{n:?}");
    close(stores, dirs)
}

/// T8, T9, T10: the scope. A level with `and`, `or` or `not` (with or without a text in them), `contains`,
/// `prefix` and `errorText` take the whole answer: no direct work. The word limit of `contains` next to a trace id
/// is the error of today's search, on every policy.
#[test]
fn the_scope_of_a_key() -> Result<()> {
    let (stores, dirs) = two("scope")?;
    for t in 0..2 {
        let spans = chat(&format!("s{t}"), t * 1_000, 6, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let t = Text::phrase(&run("s1q1", 3, 4));
    let not_direct = [
        Filter { not: Some(Box::new(tid("s0"))), ..with(tid("s1"), t.clone()) },
        Filter { or: Some(vec![tid("s1"), tid("s0")]), ..with(Filter::default(), t.clone()) },
        Filter { and: vec![with(Filter::default(), t.clone())], ..tid("s1") },
        Filter { or: Some(vec![]), ..with(tid("s1"), t.clone()) },
        Filter { error_text: Some(Text::words("boom")), ..with(tid("s1"), t.clone()) },
        with(tid("s1"), Text::contains("1q1w")),
        with(tid("s1"), Text::prefix("s1q1")),
    ];
    for policy in [Narrow::Adaptive, Narrow::Direct] {
        testing::narrow(&stores[0], policy);
        let before = testing::fast_counts(&stores[0]);
        for f in &not_direct {
            same(&stores[0], &stores[1], f);
        }
        let n = since(&stores[0], before);
        assert_eq!((n[DIRECT], n[TESTED], n[CURSORS]), (0, 0, 0), "{policy:?}: no direct work: {n:?}");
    }
    // A flat child (of an `and`, an `or`, a `not`) with its own key and text is a level of its own, narrowed by
    // itself: its answer is exact, and no key crosses to another level.
    for f in [
        Filter { and: vec![with(tid("s1"), t.clone())], ..Default::default() },
        Filter { not: Some(Box::new(with(tid("s1"), t.clone()))), ..Default::default() },
        Filter { or: Some(vec![with(tid("s1"), t.clone()), with(tid("s0"), t.clone())]), ..Default::default() },
    ] {
        let before = testing::fast_counts(&stores[0]);
        same(&stores[0], &stores[1], &f);
        assert!(since(&stores[0], before)[DIRECT] > 0, "the flat child of {f:?}");
    }
    testing::narrow(&stores[0], Narrow::Adaptive);
    // T9: 9,000 words of the form a<n>a in another span of the segment: `contains("a a")` expands beyond the limit
    // on the original segment; the candidate of the trace id has few such words. Today's error, on every policy.
    let many: String = (0..9_000).map(|i| format!("a{i}a ")).collect();
    for st in &stores {
        st.write(vec![sp("big", "x", 9_000, &many, ""), sp("small", "y", 9_001, "a1a a2a", "")])?;
        st.commit()?;
    }
    let f = with(tid("small"), Text::contains("a a"));
    let want = answer(&stores[1], &f);
    assert!(want.contains("Err"), "the control refuses it: {want}");
    for policy in [Narrow::Adaptive, Narrow::Direct, Narrow::Whole] {
        testing::narrow(&stores[0], policy);
        assert_eq!(answer(&stores[0], &f), want, "{policy:?}");
    }
    testing::narrow(&stores[0], Narrow::Adaptive);
    close(stores, dirs)
}

/// T11 and T12: `k` (the length of the shortest key's list, deleted documents too) against `T`, and a time range
/// next to a trace id (spans exactly at `from`, taken, and at `to`, not taken: a VALUE for each candidate).
#[test]
fn k_t_and_a_time_range() -> Result<()> {
    let (stores, dirs) = two("k")?;
    // Two traces of one session in one segment; then the second is deleted: its 8 documents stay in the list of the
    // session (deleted), and the first keeps its pointers (a delete of another trace rewrites nothing of it).
    let mut spans = chat("k1", 1_000, 8, 40);
    spans.extend(chat("k2", 2_000, 8, 40));
    for s in &mut spans {
        s.session_id = Some("S".into());
    }
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
        st.delete_trace("k2")?;
        st.commit()?;
    }
    let session = Filter { session_id: Some("S".into()), ..Default::default() };
    let f = with(session.clone(), Text::phrase(&format!("{} {}", run("k1a2", 37, 3), run("k1q3", 0, 3))));
    for (t, direct) in [(8, false), (15, false), (16, true)] {
        testing::narrow_threshold(&stores[0], t);
        let before = testing::fast_counts(&stores[0]);
        same(&stores[0], &stores[1], &f);
        let n = since(&stores[0], before);
        // 8 live candidates, but `k` counts the 8 deleted ones too: 16.
        assert_eq!((n[DIRECT] > 0, n[WHOLE] > 0), (direct, !direct), "T = {t}: {n:?}");
        // The direct path tests the LIVE documents only (8 for each of the two calls of `same` that narrow): a
        // deleted one would never reach an answer (every reader skips it), but it is work the path must not do.
        if direct {
            assert_eq!(n[TESTED], 2 * 8, "T = {t}: only the live candidates are tested: {n:?}");
        }
    }
    testing::narrow_threshold(&stores[0], 0);
    for (from, to) in [(Some(1_002), Some(1_005)), (Some(1_000), None), (None, Some(1_003)), (Some(1_005), Some(1_005))] {
        let g = Filter { from, to, ..with(tid("k1"), Text::phrase(&format!("{} {}", run("k1a2", 37, 3), run("k1q3", 0, 3)))) };
        same(&stores[0], &stores[1], &with(Filter { from, to, ..tid("k1") }, Text::words("k1q2w4")));
        same(&stores[0], &stores[1], &g);
        let (n, log) = logged(&stores[0], &g);
        assert!(n[DIRECT] > 0, "{from:?} {to:?}: {n:?}");
        // One VALUE of `started_at` for each candidate more than the same query with no range.
        let (_, plain) = logged(&stores[0], &Filter { from: None, to: None, ..g.clone() });
        let values = |l: &[(String, u64)]| l.iter().filter(|(p, _)| p == "Value").count();
        assert!(values(&log) >= values(&plain) + 8, "{from:?} {to:?}: a VALUE of started_at for each of the 8 candidates: {log:?} {plain:?}");
    }
    close(stores, dirs)
}

/// T13: the fuel (policy `Adaptive`). A small `F`: the direct path stops and the whole answer answers; then every
/// later segment of the call takes the whole answer with no try. With `F` fixed and more unrelated documents, the
/// charges grow, and the refusal comes before the primitive it cannot pay (no cursor opened, no positions read).
#[test]
fn the_fuel() -> Result<()> {
    let (stores, dirs) = two("fuel")?;
    for t in 0..3 {
        let spans = chat(&format!("f{t}"), t * 1_000, 8, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let f = with(tid("f1"), Text::phrase(&format!("{} {}", run("f1a2", 37, 3), run("f1q3", 0, 3))));
    testing::narrow_fuel(&stores[0], 300);
    let before = testing::fast_counts(&stores[0]);
    same(&stores[0], &stores[1], &f);
    let n = since(&stores[0], before);
    assert!(n[NO_FUEL] > 0 && n[NO_TRY] > 0 && n[DIRECT] == 0, "a stop for no fuel, then no try: {n:?}");
    // F fixed, many more unrelated spans in the segment of the trace: the refusal comes before a cursor or a
    // positions read that it cannot pay.
    for st in &stores {
        st.write((0..3_000).map(|i| sp("other", &format!("o{i}"), 5_000 + i, &format!("f1a2w37 f1a2w38 f1a2w39 f1q3w0 f1q3w1 f1q3w2 z{i}"), "")).collect::<Vec<_>>())?;
        st.write(chat("f9", 9_000, 8, 40))?;
        st.commit()?;
    }
    let g = with(tid("f9"), Text::phrase(&format!("{} {}", run("f9a2", 37, 3), run("f9q3", 0, 3))));
    let mut spent = Vec::new();
    for steps in [0, 2_000, 20_000] {
        testing::narrow_fuel(&stores[0], steps);
        same(&stores[0], &stores[1], &g);
        let (n, log) = logged(&stores[0], &g);
        let count = |what: &str| log.iter().filter(|(p, _)| p == what).count() as u64;
        assert!(n[CURSORS] <= count("Open"), "{steps}: every cursor was paid before it was opened: {n:?} {log:?}");
        assert!(n[POSITIONS] <= count("Positions"), "{steps}: every positions read was paid before: {n:?} {log:?}");
        spent.push((log.iter().map(|x| x.1).sum::<u64>(), n[DIRECT], n[NO_FUEL]));
    }
    assert!(spent[1].0 <= 2_000 && spent[2].0 <= 20_000, "the fuel bounds what is spent: {spent:?}");
    // A sweep of the fuel: at some values the refusal falls on an OPEN or a POSITIONS. At every value, the reads of
    // Tantivy of the call (counted AT the read) are at most the charges paid for them: no read before its charge.
    let mut stops = 0;
    for steps in (200..40_000).step_by(397) {
        testing::narrow_fuel(&stores[0], steps);
        let (n, log) = logged(&stores[0], &g);
        let reads = testing::fuel_reads(&stores[0]);
        let paid = |what: &str| log.iter().filter(|(p, _)| p == what).count() as u64;
        assert!(reads[0] <= paid("Open") && reads[1] <= paid("Positions"), "fuel {steps}: reads {reads:?}, paid {} opens and {} positions", paid("Open"), paid("Positions"));
        stops += n[NO_FUEL];
    }
    assert!(stops > 20, "the sweep stopped the direct path at many places: {stops}");
    assert!(spent[0].1 > 0 && spent[1].2 > 0, "the default fuel answers, 2,000 steps stop: {spent:?}");
    testing::narrow_fuel(&stores[0], 0);
    close(stores, dirs)
}

/// T14 and T16: one search budget for a call (two parts of one `Words` share it), and the leases of the direct
/// path go before the fallback (a direct budget of one byte: no room, the whole answer, nothing of the direct path
/// left in the store's count).
#[test]
fn one_ask_for_a_call_and_the_leases_go_first() -> Result<()> {
    let (stores, dirs) = two("ask")?;
    for t in 0..2 {
        let spans = chat(&format!("a{t}"), t * 1_000, 8, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    // Two parts of one call (an `and` of the same flat level twice, with no key: two parts of gate 4, the same cells). The smallest search budget
    // in which ONE of them needs no fallback is found first; in it, the cells that the first phrase of one call
    // keeps leave too little for the second: the second falls back. (With a budget for each part, as before gate 4b, both fit.)
    let p1 = with(Filter::default(), Text::phrase(&run("a1q1", 2, 3)));
    let p2 = p1.clone();
    let f = Filter { and: vec![p1.clone(), p2.clone()], ..Default::default() };
    same(&stores[0], &stores[1], &f);
    let mut one = 16usize;
    loop {
        testing::search_budget(&stores[0], one);
        let before = testing::fast_counts(&stores[0]);
        same(&stores[0], &stores[1], &p1);
        same(&stores[0], &stores[1], &p2);
        if since(&stores[0], before)[4] == 0 {
            break;
        }
        one += 16;
        assert!(one < 64 << 20, "a budget for one phrase");
    }
    testing::search_budget(&stores[0], one);
    let before = testing::fast_counts(&stores[0]);
    same(&stores[0], &stores[1], &f);
    let n = since(&stores[0], before);
    assert!(n[4] > 0, "the two parts of one call share its search budget ({} bytes for one): {n:?}", one);
    testing::search_budget(&stores[0], 0);
    // T16: a direct budget that the list of candidates fits and the work of `holds` does not: a stop for no room
    // after the direct path reserved; nothing of it is left in the store's count after the call (the parts of
    // the segments, made by the first call, stay).
    let g = with(tid("a1"), Text::phrase(&format!("{} {}", run("a1a2", 37, 3), run("a1q3", 0, 3))));
    same(&stores[0], &stores[1], &g);
    let used = testing::state_used(&stores[0]);
    let _ = used;
    testing::direct_budget(&stores[0], 512);
    let before = (testing::fast_counts(&stores[0]), testing::state_used(&stores[0]));
    same(&stores[0], &stores[1], &g);
    let n = since(&stores[0], before.0);
    assert!(n[NO_ROOM] > 0 && n[DIRECT] == 0, "no room: the whole answer: {n:?}");
    assert_eq!(testing::state_used(&stores[0]), before.1, "nothing of the direct path is left in the count");
    testing::direct_budget(&stores[0], 0);
    close(stores, dirs)
}

/// T17 and T18: a store with no pieces never narrows (no look, no count, no budget); a span join of a trace query
/// with its own key and text is narrowed, a summary trace id with an `anySpan` text is not.
#[test]
fn no_pieces_and_the_joins_of_a_trace_query() -> Result<()> {
    let (stores, dirs) = two("joins")?;
    let spans = chat("j1", 1_000, 8, 40);
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    let t = Text::phrase(&format!("{} {}", run("j1a2", 37, 3), run("j1q3", 0, 3)));
    same(&stores[0], &stores[1], &with(tid("j1"), t.clone()));
    assert_eq!((testing::fast_counts(&stores[1]), testing::state_used(&stores[1])), ([0; testing::FAST_COUNT], 0), "a store with no pieces");
    let trace = |q: &TraceQuery| -> Vec<String> { stores.iter().map(|st| format!("{:?}", st.find_traces(q).map(|l| (l.count, l.traces.iter().map(|x| x.trace_id.clone()).collect::<Vec<_>>())))).collect() };
    let joined = TraceQuery { any_span: vec![with(tid("j1"), t.clone())], ..Default::default() };
    let before = testing::fast_counts(&stores[0]);
    let got = trace(&joined);
    assert_eq!(got[0], got[1]);
    assert!(since(&stores[0], before)[DIRECT] > 0, "the span join with its own key and text is narrowed");
    let summary = TraceQuery { filter: TraceFilter { trace_id: Some("j1".into()), ..Default::default() }, any_span: vec![with(Filter::default(), t.clone())], ..Default::default() };
    let before = testing::fast_counts(&stores[0]);
    let got = trace(&summary);
    assert_eq!(got[0], got[1]);
    assert_eq!(since(&stores[0], before)[DIRECT], 0, "a summary trace id is not copied to the spans (4c)");
    close(stores, dirs)
}

/// T4: two words at one position (a JSON escape), Han and Thai text, a word too long to index inside a phrase, on
/// the policy `Direct`, with texts that point to an owner's pieces.
#[test]
fn escape_variants_han_thai_and_long_words_in_the_direct_test() -> Result<()> {
    let (stores, dirs) = two("escapes")?;
    testing::narrow(&stores[0], Narrow::Direct);
    let bs = char::from(92); // a backslash
    let long = "x".repeat(300);
    // Long enough to be cut (a few KB), so that the second span points to the first.
    let head = words("esc", 700);
    let texts = [
        format!("{head}see{bs}nRefund policy here {}", words("tail", 700)),
        format!("{head}see Refund policy here {}", words("tail", 700)),
        format!("{head}退款政策在这里 นโยบายการคืนเงิน see {long} refund {}", words("tail", 700)),
    ];
    // Short texts with no pointer in the same traces AND segments (the MATCH of the direct path): the two forms of an
    // escaped word at one position are two requirements.
    // (The last has both words, but `refund` at another place: only the rule "each word at its offset" refuses it.)
    let short = [format!("see{bs}nRefund policy here"), "see Refund policy here".to_string(), "see nrefund policy here".to_string(), "see nrefund policy here refund".to_string()];
    for (i, t) in texts.iter().enumerate() {
        let tr = format!("e{i}");
        let mut spans = vec![sp(&tr, "owner", 1_000, t, ""), sp(&tr, "pointer", 1_100, &format!("{t}{}", words(&format!("own{i}"), 80)), "")];
        spans.extend(short.iter().enumerate().map(|(j, s)| sp(&tr, &format!("short{j}"), 2_000 + j as i64, s, "")));
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let before = testing::fast_counts(&stores[0]);
    let mut found = 0;
    for i in 0..3 {
        for q in [format!("see{bs}nRefund policy"), format!("see{bs}nRefund"), format!("{} see{bs}nRefund policy here tailw0", run("esc", 690, 10)), "see refund".into(), "退款政策".into(), "นโยบาย".into(), format!("see {long} refund"), "escw699 see".into()] {
            found += same(&stores[0], &stores[1], &with(tid(&format!("e{i}")), Text::phrase(&q)));
        }
    }
    let n = since(&stores[0], before);
    assert!(found >= 6 && n[DIRECT] > 0 && n[HOLDS] > 0, "found {found}: {n:?}");
    close(stores, dirs)
}

/// T6: a number with no live owner in its trace hour (a store laid out by hand, damaged on purpose): the direct path
/// gives the error of damage, as the scan does; it is no fallback.
#[test]
fn a_number_with_no_live_owner_is_an_error() -> Result<()> {
    let (stores, dirs) = two_by_hand("damage")?;
    let p = words("p", 6);
    let own = words("own", 6);
    // The owner of number 1 is in ANOTHER trace: in the trace hour of the pointer no live span owns it (the real
    // writer never does this: a pointer names a piece of its own trace and hour).
    let mut owner = sp("u", "owner", 1_000, "", "");
    let (text, l) = lay(1, &[(None, &p)]);
    owner.input = text;
    let mut a = sp("t", "a", 1_010, "", "");
    let (text, la) = lay(100, &[(Some(1), &p), (None, &own)]);
    a.input = text;
    put_hand(&stores, &[(owner, [Some(l), None]), (a, [Some(la), None])])?;
    let f = with(tid("t"), Text::phrase("pw5 ownw0"));
    let was = testing::scan_search(&stores[0], true);
    let scan = answer(&stores[0], &f);
    testing::scan_search(&stores[0], was);
    testing::narrow(&stores[0], Narrow::Direct);
    let direct = answer(&stores[0], &f);
    assert!(scan.contains("Err") && direct.contains("Err") && direct.contains("damaged"), "the scan: {scan}; the direct path: {direct}");
    testing::narrow(&stores[0], Narrow::Adaptive);
    close(stores, dirs)
}

/// T7: two live copies of one span id with different texts (they differ in the first characters of each text, so in
/// every preview, and at the end of the input): each physical document is tested alone (no look by span id). Pages
/// of one row (one ends between the copies); between pages 1 and 2 a REAL merge (a delete of another trace of the
/// same segments, then `purge_deleted`: every span segment is new), between pages 2 and 3 the `refresh` of a
/// read-only follower, which reads the pages from 3 on; the saved cursor goes on after each. Every page (ids,
/// previews of 60 characters, whole texts, the cursor) and so the order are the control's.
#[test]
fn two_copies_of_one_span_id_and_a_cursor() -> Result<()> {
    let (stores, dirs) = two("copies")?;
    let spans = chat("cc", 1_000, 6, 40);
    let mut copy = spans[4].clone();
    copy.input = format!("{}{}{}", words("copyhead", 2), spans[4].input, words("copyextra", 30));
    copy.output = format!("{}{}", words("copyout", 2), spans[4].output);
    let texts = [Text::phrase(&run("ccq2", 3, 4)), Text::phrase(&run("copyextra", 2, 4)), Text::words("ccq4w1")];
    // For each text a trace of its own in every segment: its delete and `purge_deleted` write them all again.
    let other = |i: usize, id: &str| sp(&format!("dd{i}"), id, 1_000, &words("dd", 5), "");
    // The copy in the same segment as the first (one write, one commit), and once more in a segment of its own.
    for st in &stores {
        let mut all = spans.clone();
        all.push(copy.clone());
        all.extend((0..texts.len()).map(|i| other(i, "a")));
        st.write(all)?;
        st.commit()?;
        let mut again = vec![copy.clone()];
        again.extend((0..texts.len()).map(|i| other(i, "b")));
        st.write(again)?;
        st.commit()?;
    }
    let follower = Store::open(&dirs[0], Options { read_only: true, ..Default::default() })?;
    testing::narrow(&stores[0], Narrow::Direct);
    testing::narrow(&follower, Narrow::Direct);
    let ids = |st: &Store| -> Result<Vec<String>> { Ok(st.segments()?.into_iter().filter(|x| x.index == "spans").map(|x| x.id).collect()) };
    // One page of one row: the rows with previews of 60 characters, the same rows with whole texts, the cursor.
    let page = |st: &Store, f: &Filter, cursor: &Option<String>| -> Result<(Vec<SpanRef>, Vec<SpanRef>, Option<String>)> {
        let q = |n| SearchQuery { filter: f.clone(), sort: Sort::Newest, limit: 1, cursor: cursor.clone(), preview_chars: Some(n) };
        let (short, whole) = (st.search_query(&q(60))?, st.search_query(&q(usize::MAX))?);
        assert_eq!(short.next_cursor, whole.next_cursor, "{f:?}: the cursor does not depend on the previews");
        Ok((short.spans, whole.spans, short.next_cursor))
    };
    let (before, before_f) = (testing::fast_counts(&stores[0]), testing::fast_counts(&follower));
    let (mut merges, mut refreshed) = (0, 0);
    for (i, t) in texts.into_iter().enumerate() {
        let f = with(tid("cc"), t);
        same(&stores[0], &stores[1], &f);
        let (mut cursor, mut control, mut rows) = (None, None, Vec::new());
        for n in 1.. {
            let st = if n >= 3 { &follower } else { &stores[0] };
            let got = page(st, &f, &cursor)?;
            let want = page(&stores[1], &f, &control)?;
            assert_eq!(got, want, "{f:?}: page {n}");
            rows.extend(got.0);
            (cursor, control) = (got.2, want.2);
            if cursor.is_none() {
                break;
            }
            match n {
                1 => {
                    let old = ids(&stores[0])?;
                    for st in &stores {
                        st.delete_trace(&format!("dd{i}"))?;
                        st.commit()?;
                        st.purge_deleted()?;
                    }
                    let new = ids(&stores[0])?;
                    assert!(old.iter().all(|x| !new.contains(x)), "{f:?}: every span segment is new after the merge: {old:?} {new:?}");
                    merges += 1;
                }
                2 => {
                    follower.refresh()?;
                    assert_eq!(ids(&follower)?, ids(&stores[0])?, "{f:?}: the follower sees the merge");
                    refreshed += 1;
                }
                _ => {}
            }
        }
        assert_eq!(rows.len() as u64, stores[1].count(&f)?, "{f:?}: the walk gives each row once");
        if i == 0 {
            // The three documents of c04 (the first, the copy twice) are all in the walk, and the previews that the
            // pages compare tell the first from the copy, in the input and in the output.
            let c4: Vec<&SpanRef> = rows.iter().filter(|r| r.span_id == "c04").collect();
            let inputs: std::collections::BTreeSet<_> = c4.iter().map(|r| &r.input_preview).collect();
            let outputs: std::collections::BTreeSet<_> = c4.iter().map(|r| &r.output_preview).collect();
            assert!(c4.len() == 3 && inputs.len() == 2 && outputs.len() == 2, "{c4:?}");
        }
    }
    // A merge for each text (2 rows or more: the copy twice, ...), a refresh for the two texts with 3 rows or more.
    assert_eq!((merges, refreshed), (3, 2), "a merge and a refresh between pages");
    let (n, nf) = (since(&stores[0], before), since(&follower, before_f));
    assert!(n[DIRECT] > 0 && n[HOLDS] > 0 && nf[DIRECT] > 0 && nf[HOLDS] > 0, "the direct path answered, with pointers: {n:?} {nf:?}");
    testing::narrow(&stores[0], Narrow::Adaptive);
    follower.close()?;
    close(stores, dirs)
}

const COL_OPENS: usize = 28;
const COL_HITS: usize = 29;

/// D195: the columns of the pieces of a segment are kept across queries. A warm query opens no column; a delete-only
/// commit keeps the segment ids (a hit, and the answers follow the new live set); a merge makes new segments (opened
/// once, then kept); a read-only store refreshed between queries keeps its own parts.
#[test]
fn the_columns_of_a_segment_are_kept() -> Result<()> {
    let (stores, dirs) = two("kept")?;
    for t in 0..4 {
        let spans = chat(&format!("t{t}"), t * 1_000, 8, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let g = with(tid("t1"), Text::phrase(&format!("{} {}", run("t1a2", 37, 3), run("t1q3", 0, 3))));
    let warm = |what: &str| {
        let before = testing::fast_counts(&stores[0]);
        same(&stores[0], &stores[1], &g);
        let n = since(&stores[0], before);
        assert!(n[DIRECT] > 0, "{what}: the direct path answered: {n:?}");
        assert_eq!(n[COL_OPENS], 0, "{what}: a warm query opens no column: {n:?}");
        assert!(n[COL_HITS] > 0, "{what}: it found the kept parts: {n:?}");
    };
    same(&stores[0], &stores[1], &g); // cold: the parts are made
    warm("warm");
    // A delete-only commit: the same segments, another live set.
    for st in &stores {
        st.delete_trace("t2")?;
        st.commit()?;
    }
    warm("after a delete-only commit");
    // A merge: new segments, opened once, then kept.
    for st in &stores {
        st.purge_deleted()?;
    }
    same(&stores[0], &stores[1], &g);
    warm("after a merge");
    close(stores, dirs)
}

const POS_OPENS: usize = 30;

fn chats(stores: &[Store; 2], names: &[&str], outputs: bool) -> Result<()> {
    for (t, name) in names.iter().enumerate() {
        let mut spans = chat(name, t as i64 * 1_000, 8, 40);
        if !outputs {
            spans.iter_mut().for_each(|s| s.output.clear());
        }
        for st in stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    Ok(())
}

fn phrase_of(t: &str) -> Filter {
    with(tid(t), Text::phrase(&format!("{} {}", run(&format!("{t}a2"), 37, 3), run(&format!("{t}q3"), 0, 3))))
}

/// D195, one builder: four calls at once on cold segments make each kept part ONCE (the opens of four cold calls are
/// those of one); and the parts of the segments of a store refreshed read-only are found by its next queries.
#[test]
fn four_cold_calls_and_a_read_only_refresh() -> Result<()> {
    let (stores, dirs) = two("cold4")?;
    chats(&stores, &["t0", "t1", "t2", "t3"], true)?;
    let g = phrase_of("t1");
    let want = stores[1].count(&g)?;
    let opens_of = |calls: usize| -> u64 {
        testing::state_budget(&stores[0], 0); // drops every part nobody holds: cold again
        let before = testing::fast_counts(&stores[0]);
        std::thread::scope(|s| {
            let all: Vec<_> = (0..calls).map(|_| s.spawn(|| stores[0].count(&g).unwrap())).collect();
            all.into_iter().for_each(|h| assert_eq!(h.join().unwrap(), want));
        });
        let n = since(&stores[0], before);
        n[COL_OPENS] + n[POS_OPENS]
    };
    let one = opens_of(1);
    assert!(one > 0, "a cold call opens");
    assert_eq!(opens_of(4), one, "four cold calls at once open as one");
    // A read-only store on the same folder, refreshed after the writer commits a new segment: its unchanged
    // segments keep their parts; the next query opens only for the new one, the one after it nothing.
    let follower = Store::open(&dirs[0], Options { read_only: true, ..Default::default() })?;
    assert_eq!(follower.count(&g)?, want);
    assert_eq!(follower.count(&g)?, want);
    for st in &stores {
        st.write(chat("t4", 4_000, 8, 40))?;
        st.commit()?;
    }
    follower.refresh()?;
    let before = testing::fast_counts(&follower);
    assert_eq!(follower.count(&g)?, want);
    let n = since(&follower, before);
    assert!(n[COL_HITS] > 0, "the parts of the unchanged segments are found after the refresh: {n:?}");
    let before = testing::fast_counts(&follower);
    let h = phrase_of("t4");
    assert_eq!(follower.count(&h)?, stores[1].count(&h)?);
    assert_eq!(follower.count(&h)?, stores[1].count(&h)?);
    let n = since(&follower, before);
    assert!(n[COL_OPENS] <= 7 * 5, "the new segment is opened once: {n:?}");
    drop(follower);
    close(stores, dirs)
}

/// D195, the snapshot: an old query (held after its first segment) keeps its own segments while a purge replaces
/// them; a new query answers for the new ones; the old query then makes the part of its second segment LATE (after
/// the new query's prune), and ends with its own answer; the next query sweeps every part of the gone segments.
#[test]
fn an_old_query_across_a_merge_and_a_late_part() -> Result<()> {
    let (stores, dirs) = two("late")?;
    // Two segments, each with a chat and a trace that is deleted later (so that the purge rewrites both).
    for (t, at) in [("x", 0), ("y", 5_000)] {
        let mut spans = chat(&format!("l{t}"), at, 8, 40);
        spans.push(sp(&format!("gone{t}"), "g", at + 900, "gone", ""));
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    // A short phrase of both chats with no key: gate 4's whole answer, which holds at its first segment.
    let f = Filter { text: Some(Text::words("lxq1w3 lyq1w3")), ..Default::default() };
    let g = Filter { or: Some(vec![phrase_of("lx"), phrase_of("ly")]), ..Default::default() };
    // The old query: the same two phrases with no key (gate 4's whole answer, which has the hold).
    let text_of = |q: &Filter| Filter { text: q.text.clone(), ..Default::default() };
    let g_old = Filter { or: Some(vec![text_of(&phrase_of("lx")), text_of(&phrase_of("ly"))]), ..Default::default() };
    let want = (stores[1].count(&f)?, stores[1].count(&g)?, stores[1].count(&g_old)?);
    testing::state_parts(&stores[0]); // starts the list
    let hold = std::sync::Arc::new(testing::Hold::default());
    testing::fast_hold(&stores[0], hold.clone());
    let wait = |what: &dyn Fn() -> bool| {
        let t = std::time::Instant::now();
        while !what() {
            assert!(t.elapsed() < std::time::Duration::from_secs(60), "waited one minute");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let late = std::thread::scope(|s| -> Result<u64> {
        let old = s.spawn(|| stores[0].search(&g_old, Sort::Newest, 100).map(|v| v.len()));
        wait(&|| hold.waiting.load(std::sync::atomic::Ordering::Relaxed));
        for st in &stores {
            st.delete_trace("gonex")?;
            st.delete_trace("goney")?;
            st.commit()?;
            st.purge_deleted()?;
        }
        assert_eq!(stores[0].count(&g)?, want.1, "a new query on the new segments");
        let before = testing::fast_counts(&stores[0]);
        hold.release.store(true, std::sync::atomic::Ordering::Relaxed);
        let got = old.join().unwrap()?;
        assert_eq!(got as u64, want.2, "the old query answers for its own commit");
        Ok(since(&stores[0], before)[COL_OPENS])
    })?;
    assert!(late > 0, "the old query made the part of its second segment late (after the new query's prune)");
    // The next queries, keyed ones only (the direct path, which prunes for each query; the whole answer prunes
    // too), sweep the parts of the gone segments: nobody holds them now.
    let _ = &f;
    same(&stores[0], &stores[1], &g);
    same(&stores[0], &stores[1], &g);
    let kept = testing::state_parts(&stores[0]).iter().filter(|p| p.0 == "columns").count();
    let segments = stores[0].segments()?.iter().filter(|s| s.index == "spans").count();
    assert!(kept <= segments, "{kept} kept column parts for {segments} segments: the parts of the gone segments were swept");
    close(stores, dirs)
}

/// D195, positions: a segment whose texts have an input only, and one whose texts have an output only (a text field
/// with no postings has no positions file): a phrase next to a trace id, on the policy Direct, in both.
#[test]
fn segments_with_input_only_and_output_only() -> Result<()> {
    let (stores, dirs) = two("one-field")?;
    chats(&stores, &["i0"], false)?;
    let mut spans = chat("o0", 9_000, 8, 40);
    for s in spans.iter_mut() {
        s.output = std::mem::take(&mut s.input);
    }
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    testing::narrow(&stores[0], Narrow::Direct);
    let before = testing::fast_counts(&stores[0]);
    for t in ["i0", "o0"] {
        same(&stores[0], &stores[1], &phrase_of(t));
        same(&stores[0], &stores[1], &with(tid(t), Text::phrase(&run(&format!("{t}q2"), 3, 4))));
    }
    assert!(since(&stores[0], before)[DIRECT] > 0, "the direct path answered");
    testing::narrow(&stores[0], Narrow::Adaptive);
    close(stores, dirs)
}
