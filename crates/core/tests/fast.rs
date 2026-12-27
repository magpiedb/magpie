//! The fast search of pieces (ANU-72 build step 3, gate 4; docs/DESIGN-PIECES.md 6.1 to 6.4, 6.7, 12.1 check 3 and
//! 12.2): `Word`, `Within`, the phrase (A, B, C, D), the reader state and its budget, the way back to the scan.
//!
//! THE RULE OF THESE TESTS: every answer of the fast search is the answer of a control store (pieces off, or whole
//! texts), and the answer of the scan search on the same store (`testing::scan_search`, the reference).

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use magpiedb::testing::{HandPiece, HandText};
use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-fast-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A store with pieces and its control store with none.
fn two(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts.clone() })?], dirs))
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

/// Made-up words: `n` words with the tag, so that the cutter finds many places to cut (crates/core/docs/agent-pieces.md).
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// `n` words of the tag from word `from` on, as one phrase.
fn run(tag: &str, from: usize, n: usize) -> String {
    (from..from + n).map(|i| format!("{tag}w{i}")).collect::<Vec<_>>().join(" ")
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history (every input and output before it) and a new message, and answers.
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// The count of a filter and the spans of its list (the 1,000 newest), or the error.
fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// The fast search of `st`, the scan search of `st` and the control: one answer. Returns the count.
fn same(st: &Store, control: &Store, f: &Filter) -> u64 {
    let fast = answer(st, f);
    let was = testing::scan_search(st, true);
    let scan = answer(st, f);
    testing::scan_search(st, was);
    let want = answer(control, f);
    assert_eq!(fast, want, "{f:?}: the fast search");
    assert_eq!(scan, want, "{f:?}: the scan search");
    control.count(f).unwrap_or(0)
}

/// The counts of the fast search of a store since `before` (`testing::FAST_NAMES`).
fn fast_since(st: &Store, before: [u64; testing::FAST_COUNT]) -> [u64; testing::FAST_COUNT] {
    let now = testing::fast_counts(st);
    std::array::from_fn(|i| now[i] - before[i])
}

/// A phrase of the words of a chat that crosses a border of two messages: `n` last words of `a` and `m` first of `b`.
fn over(a: &str, b: &str, n: usize, m: usize, size: usize) -> String {
    format!("{} {}", run(a, size - n, n), run(b, 0, m))
}

/// Chats whose calls send their whole history: every kind of the fast search (one word, phrases inside a piece and
/// over a seam, of 9 positions or fewer and of 10 or more, `contains` and `prefix` of one word, words of several
/// parts) gives the control's answer and the scan's, in several segments, also on the search threads. The fast
/// search answered every kind, never fell back, and D tested spans against their recipes.
#[test]
fn the_fast_search_answers_as_the_scan_and_the_control() -> Result<()> {
    let (stores, dirs) = two("kinds", &manual())?;
    for t in 0..3 {
        let spans = chat(&format!("t{t}"), t * 1_000, 8, 50);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] > 10 && seen[4] > 10, "texts with a pointer, stitches: {seen:?}");
    let before = testing::fast_counts(&stores[0]);
    let mut finds = vec![
        Text::words("t0q0w3"),
        Text::words("t1a2w10 t1q4w3"),
        Text::phrase("t0q0w5 t0q0w6 t0q0w7"),
        Text::phrase(&run("t0q0", 10, 16)),
        Text::contains("1a2w4"),
        Text::contains("q3w1"),
        Text::prefix("t2q4"),
        Text::prefix("t2a7w4"),
        Text::phrase("no such words"),
        Text::phrase(&format!("{} t9q0w1", run("t0q0", 0, 12))),
    ];
    for (a, b) in [("t1a2", "t1q3"), ("t0q5", "t0a5"), ("t2a6", "t2q7"), ("t1q0", "t1a0")] {
        for (n, m) in [(1, 1), (4, 5), (8, 1), (6, 10), (12, 12), (30, 30)] {
            finds.push(Text::phrase(&over(a, b, n, m, 50)));
        }
    }
    // A whole message with words on both sides: over two borders.
    finds.push(Text::phrase(&format!("t1a1w48 t1a1w49 {} t1a2w0 t1a2w1", run("t1q2", 0, 50))));
    let mut none = Vec::new();
    for t in &finds {
        if same(&stores[0], &stores[1], &text(t.clone())) == 0 {
            none.push(t.clone());
        }
        let f = text(t.clone());
        assert_eq!(testing::count_on_threads(&stores[0], &f, 4)?, stores[1].count(&f)?, "{t:?} on the search threads");
    }
    assert!(none.len() <= 2, "the texts are there but for the two made up: {none:?}");
    let n = fast_since(&stores[0], before);
    assert!(n[0] > 0 && n[1] > 0 && n[2] > 0, "each kind answered by the fast search: {n:?}");
    assert_eq!(n[3..6], [0, 0, 0], "no segment fell back to the scan: {n:?}");
    assert!(n[11] > 0 && n[12] > 0, "D tested spans and found some: {n:?}");
    // The control (pieces off) answered every query too: it never entered the fast search and holds nothing of it.
    assert_eq!((testing::fast_counts(&stores[1]), testing::state_used(&stores[1])), ([0; testing::FAST_COUNT], 0), "a store with no pieces searches as before");
    close(stores, dirs)
}

/// A text laid out by hand (`testing::BY_HAND`): the own pieces take the numbers from `first` on.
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

/// Writes the spans to a store laid out by hand (the layouts of their inputs) and to its control (whole texts).
fn put_hand(stores: &[Store; 2], spans: &[(Span, Option<HandText>)], upsert: bool) -> Result<()> {
    for (st, by_hand) in stores.iter().zip([true, false]) {
        if by_hand {
            testing::BY_HAND.with_borrow_mut(|m| {
                for (s, l) in spans.iter().filter(|x| x.1.is_some()) {
                    m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([l.clone(), None]);
                }
            });
        }
        let all: Vec<Span> = spans.iter().map(|x| x.0.clone()).collect();
        if upsert { st.upsert(all)? } else { st.write(all)? };
        st.commit()?;
    }
    Ok(())
}

/// Two stores opened with `pieces` off: the first gets layouts by hand, the second the whole texts.
fn two_by_hand(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-hand")), dir(&format!("{tag}-control"))];
    let opts = Options { pieces: false, ..manual() };
    Ok(([Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts)?], dirs))
}

/// A text with a pointer whose W is empty (every word of its pointer piece is in its own text too): a phrase over
/// the seam of its pointer piece and its own piece must still be tested (D) and found (C for a short one). The span
/// is alone in its segment, so the segment has no words field at all: "no word in W, no candidate" is wrong.
#[test]
fn a_pointer_text_with_an_empty_w() -> Result<()> {
    let (stores, dirs) = two_by_hand("empty-w")?;
    let first = words("e", 40);
    // The same words in another order: all of them are in the own piece of the second span.
    let mixed: String = (0..40).rev().map(|i| format!("ew{i} ")).collect();
    put_hand(&stores, &[(sp("t", "owner", 1_000, &first, ""), Some(lay(1, &[(None, &first)]).1))], false)?;
    put_hand(&stores, &[(sp("t", "pointer", 1_100, &format!("{first}{mixed}"), ""), Some(lay(5, &[(Some(1), &first), (None, &mixed)]).1))], false)?;
    let rows = testing::pieces_of(&stores[0])?;
    let p = rows.iter().find(|r| r.span_id == "pointer").expect("the span");
    assert!(p.texts[0].has_recipe && p.texts[0].words.is_empty() && !p.pointers.is_empty(), "a text with a pointer and an empty W: {:?}", p.texts[0].words.len());
    let before = testing::fast_counts(&stores[0]);
    for t in [format!("{} ew39 ew38", run("e", 37, 3)), format!("{} ew39 ew38 ew37 ew36 ew35 ew34", run("e", 30, 10)), format!("{} ew39", run("e", 20, 20))] {
        assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&t))), 1, "{t}");
    }
    let n = fast_since(&stores[0], before);
    assert!(n[11] >= 2 && n[12] >= 2 && n[13] >= 1, "D tested the span and C found it: {n:?}");
    close(stores, dirs)
}

/// Dead documents: an owner written again with the same numbers (as a text kept by gate 3c will be), so a dead and
/// a live document own the same pieces; a span with pointers written again with another text (its old version is
/// dead and still in the list of `r_piece`); a span of another trace deleted. No dead document is an answer, in a
/// count of one word too (the sum of two lists holds only with no deleted document), and after a purge.
#[test]
fn dead_owners_and_dead_pointers() -> Result<()> {
    let (stores, dirs) = two_by_hand("dead")?;
    let (a, b, c) = (words("da", 40), words("db", 40), words("dc", 40));
    let owner = |at: i64| (sp("t", "O", at, &format!("{a}{b}{c}"), ""), Some(lay(1, &[(None, &a), (None, &b), (None, &c)]).1));
    let mine = words("mine", 30);
    let pointer = (sp("t", "P", 1_100, &format!("{b}{mine}{a}"), ""), Some(lay(10, &[(Some(2), &b), (None, &mine), (Some(1), &a)]).1));
    // The owner, then the owner again with the same layout: the same numbers in a new document, the old one dead
    // (nothing pointed to them yet: no hard case). Then the span that points to them.
    put_hand(&stores, &[owner(1_000), (sp("u", "other", 1_000, &words("other", 300), ""), None)], false)?;
    put_hand(&stores, &[owner(1_000)], true)?;
    // Q points to the owner too, in the segment of P: when P is written again, that segment has a recipe, a dead
    // document and a live one.
    let qown = words("qown", 30);
    let q = (sp("t", "Q", 1_200, &format!("{a}{qown}"), ""), Some(lay(20, &[(Some(1), &a), (None, &qown)]).1));
    put_hand(&stores, &[pointer, q], false)?;
    let finds = || {
        vec![
            Text::phrase(&run("da", 30, 10)),
            Text::phrase(&format!("{} {}", run("db", 34, 6), run("mine", 0, 6))),
            Text::phrase(&format!("{} {}", run("mine", 25, 5), run("da", 0, 5))),
            Text::phrase("dbw39 dcw0"),
            Text::words("daw3"),
            Text::words("dbw3"),
            Text::words("minew3"),
            Text::words("pw3"),
            Text::prefix("dcw1"),
            Text::contains("w39"),
        ]
    };
    let check = || {
        for t in finds() {
            same(&stores[0], &stores[1], &text(t.clone()));
        }
    };
    check();
    let rows = testing::pieces_of(&stores[0])?;
    assert!(rows.iter().any(|r| r.span_id == "P" && !r.pointers.is_empty()), "P points to the owner");
    assert!(stores[0].segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "the old owner is a dead document");
    // The pointer span again, with another text: its old version is dead, with its pointers.
    let p2 = (sp("t", "P", 1_100, &words("p", 300), ""), None);
    put_hand(&stores, &[p2], true)?;
    for st in &stores {
        st.delete_trace("u")?;
        st.commit()?;
    }
    assert!(stores[0].segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "dead documents in the segments");
    check();
    for st in &stores {
        st.purge_deleted()?;
    }
    check();
    close(stores, dirs)
}

/// Segments that a merge puts in the order of time, which is not the order of the piece numbers: each commit writes
/// chats that start earlier than those of the commit before. After the merges (at `close`), every answer is the
/// control's and the scan's.
#[test]
fn merges_that_change_the_order() -> Result<()> {
    let dirs = [dir("merge-pieces"), dir("merge-control")];
    let open = |i: usize| Store::open(&dirs[i], Options { pieces: i == 0, ..manual() });
    let stores = [open(0)?, open(1)?];
    let commits = 10;
    for k in 0..commits {
        let spans = chat(&format!("m{k}"), (commits - k) as i64 * 3_600_000, 4, 30);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    for st in stores {
        st.close()?;
    }
    let stores = [open(0)?, open(1)?];
    let segs = stores[0].segments()?.iter().filter(|s| s.index == "spans").count();
    assert!(segs < commits, "{segs} segments after {commits} commits: no merge ran, so the test says nothing about a merge");
    // The numbers are not in the order of the documents of a merged segment.
    let rows = testing::pieces_of(&stores[0])?;
    let firsts: Vec<u64> = rows.iter().filter_map(|r| r.texts[0].own.first().copied()).collect();
    assert!(firsts.windows(2).any(|w| w[1] < w[0]), "the merge kept the order of the numbers: the test says nothing about another order");
    let before = testing::fast_counts(&stores[0]);
    for k in [0, 4, 9] {
        let m = format!("m{k}");
        for t in [Text::phrase(&over(&format!("{m}a1"), &format!("{m}q2"), 6, 6, 30)), Text::phrase(&over(&format!("{m}q0"), &format!("{m}a0"), 2, 3, 30)), Text::words(&format!("{m}a2w7")), Text::prefix(&format!("{m}q3w2"))] {
            assert!(same(&stores[0], &stores[1], &text(t.clone())) > 0, "{t:?}");
        }
    }
    let n = fast_since(&stores[0], before);
    assert!(n[0] > 0 && n[1] > 0 && n[2] > 0, "{n:?}");
    close(stores, dirs)
}

/// A text condition next to a filter that picks few spans (one trace): the text goes last in the AND, so a segment
/// with no span of the trace asks no text search (no part of the reader state is made for it); the answers are the
/// control's.
#[test]
fn a_filter_that_picks_few_spans_next_to_the_text() -> Result<()> {
    let (stores, dirs) = two("filter", &manual())?;
    for t in 0..6 {
        let spans = chat(&format!("f{t}"), t * 1_000, 5, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let segs = stores[0].segments()?.iter().filter(|s| s.index == "spans").count();
    assert!(segs >= 4, "{segs} segments");
    for t in [Text::phrase(&over("f2a1", "f2q2", 6, 6, 40)), Text::phrase("f2q0w3 f2q0w4"), Text::words("f2a3w9"), Text::contains("2a3w1")] {
        let before = testing::fast_counts(&stores[0]);
        let f = Filter { trace_id: Some("f2".into()), text: Some(t.clone()), ..Default::default() };
        assert!(same(&stores[0], &stores[1], &f) > 0, "{t:?}");
        let n = fast_since(&stores[0], before);
        // Three runs of the query (the fast search, the scan, and the count of `same`), each in the one segment
        // of the trace, for each text field.
        assert!(n[..3].iter().sum::<u64>() <= 2 * 2, "{t:?}: the fast search ran only where the trace is: {n:?}");
    }
    close(stores, dirs)
}

/// A store whose chats are in several segments, for the tests of the budget.
fn budget_store(tag: &str, traces: usize, calls: usize) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let (stores, dirs) = two(tag, &manual())?;
    for t in 0..traces {
        let spans = chat(&format!("b{t}"), t as i64 * 1_000, calls, 40);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    Ok((stores, dirs))
}

/// What the reader state holds: every part, cell and work alive is in the count, the count is the sum of their
/// reservations, each reservation covers what its containers allocated, and the count is under the budget.
fn state_holds(st: &Store, budget: usize, when: &str) {
    let parts = testing::state_parts(st);
    let reserved: usize = parts.iter().map(|p| p.1).sum();
    let allocated: usize = parts.iter().map(|p| p.2).sum();
    assert!(parts.iter().all(|p| p.1 >= p.2), "{when}: a part allocated more than it reserved: {parts:?}");
    assert_eq!(testing::state_used(st), reserved, "{when}: the count of the budget is not the sum of what is alive: {parts:?}");
    assert!(allocated <= budget && reserved <= budget, "{when}: {allocated} bytes allocated, {reserved} reserved, budget {budget}");
}

/// Releases a hold on every way out of a test (a search that waits keeps its store from closing).
struct LetGo(Vec<Arc<testing::Hold>>);
impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.iter().for_each(|h| h.release.store(true, Relaxed));
    }
}

fn wait_for(what: &dyn Fn() -> bool) {
    let t = std::time::Instant::now();
    while !what() {
        assert!(t.elapsed() < std::time::Duration::from_secs(60), "the test waited for one minute");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// 6.7 point 8: two searches held on two segments by a test hook (`testing::fast_hold`), each holding its parts and
/// cells, under a small budget. The bytes the state allocated (the capacities of its containers) never pass the
/// budget, the count is the sum of what is alive, and both answers are the control's.
#[test]
fn two_searches_under_one_budget() -> Result<()> {
    let (stores, dirs) = budget_store("two-searches", 5, 6)?;
    testing::state_parts(&stores[0]); // starts the list
    let fs = [text(Text::phrase(&over("b1a2", "b1q3", 6, 6, 40))), text(Text::phrase(&over("b3q1", "b3a1", 2, 3, 40)))];
    // The kept columns and positions files of the segments (D195) are made first and measured: the budget is 6,000
    // bytes more than they reserve, so that the cells and the work of the searches are what it holds back.
    for f in &fs {
        stores[0].count(f)?;
    }
    let kept: usize = testing::state_parts(&stores[0]).iter().filter(|p| p.0 == "columns" || p.0 == "positions files").map(|p| p.1).sum();
    let budget = 6_000 + kept;
    testing::state_budget(&stores[0], budget);
    let st = Arc::new(stores);
    let holds = [Arc::new(testing::Hold::default()), Arc::new(testing::Hold::default())];
    let _guard = LetGo(holds.to_vec());
    let mut threads = Vec::new();
    for (h, f) in holds.iter().zip(&fs) {
        testing::fast_hold(&st[0], h.clone());
        let (st2, f2) = (st.clone(), f.clone());
        threads.push(std::thread::spawn(move || st2[0].count(&f2).unwrap()));
        wait_for(&|| h.waiting.load(Relaxed));
        state_holds(&st[0], budget, "a search held");
    }
    state_holds(&st[0], budget, "two searches held");
    // A third search while the two are held, with no room but what they hold (`state_budget` drops every part that
    // nobody holds): it must fall back to the scan, never take a part that a search holds. Its answer is the
    // control's.
    let tight = testing::state_used(&st[0]);
    testing::state_budget(&st[0], tight);
    let third = text(Text::phrase(&over("b4a0", "b4q1", 3, 3, 40)));
    assert_eq!(st[0].count(&third)?, st[1].count(&third)?);
    state_holds(&st[0], tight, "a third search next to two held");
    holds.iter().for_each(|h| h.release.store(true, Relaxed));
    let got: Vec<u64> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(got, fs.iter().map(|f| st[1].count(f).unwrap()).collect::<Vec<_>>());
    assert!(got.iter().all(|n| *n > 0));
    state_holds(&st[0], tight, "after the searches");
    let [a, b] = Arc::into_inner(st).expect("the threads are done");
    close([a, b], dirs)
}

/// 6.7 point 4: the cell of a source segment Y (the matches of a phrase in the texts it owns) is alone over the
/// budget, while the parts of the target X fit. X is answered by the scan of ITS candidates (never of Y), with the
/// control's answer, and the search did not wait.
#[test]
fn a_source_segment_over_the_budget() -> Result<()> {
    let (stores, dirs) = two("source", &manual())?;
    // Y: an owner whose text has the phrase in each of its pieces: its cell has a range for each.
    let owner: String = (0..400).map(|i| format!("fill{i} the same phrase here ")).collect();
    for st in &stores {
        st.write(vec![sp("t", "owner", 1_000, &owner, "")])?;
        st.commit()?;
        // X: spans that point to it.
        st.write((0..4).map(|i| sp("t", &format!("p{i}"), 1_100 + i, &format!("{owner}{}", words(&format!("x{i}"), 60)), "")).collect::<Vec<_>>())?;
        st.commit()?;
    }
    let f = text(Text::phrase("the same phrase here"));
    // The cell of Y holds hundreds of ranges (16 bytes each); the parts of a segment are about a hundred bytes.
    testing::state_budget(&stores[0], 1_500);
    let (before, read) = (testing::fast_counts(&stores[0]), testing::scan_read(&stores[0])[0]);
    assert_eq!(stores[0].count(&f)?, stores[1].count(&f)?);
    let n = fast_since(&stores[0], before);
    assert_eq!(n[4], 1, "X fell back: {n:?}");
    assert_eq!(testing::scan_read(&stores[0])[0] - read, 4, "the scan read the 4 texts with a pointer of X, and nothing of Y");
    assert_eq!(testing::scan_turns(&stores[0])[1], 0, "no scan waited");
    testing::state_budget(&stores[0], 0);
    assert_eq!(same(&stores[0], &stores[1], &f), 5);
    close(stores, dirs)
}

/// V4: 1,000 words of 204 bytes with one start of 200 bytes, only in the words field of a segment (their spans are
/// in another segment). On disk the word list keeps the start once; in memory the list of these words is 204,000
/// bytes. The bytes reserved for it are at least what its containers allocated.
#[test]
fn compressed_dictionary_reservation_counts_live_capacity() -> Result<()> {
    let (stores, dirs) = two("dictionary", &manual())?;
    let start = "z".repeat(200);
    let long: String = (0..1_000).map(|i| format!("{start}{i:04} ")).collect();
    for st in &stores {
        st.write(vec![sp("t", "owner", 1_000, &long, "")])?;
        st.commit()?;
        st.write(vec![sp("t", "pointer", 1_100, &format!("{long}{}", words("own", 80)), "")])?;
        st.commit()?;
    }
    let p = testing::pieces_of(&stores[0])?.into_iter().find(|r| r.span_id == "pointer").expect("the span");
    // (The last piece of the long text and the start of the own words are one own piece: its words are not in W.)
    let in_w = p.texts[0].words.iter().filter(|w| w.starts_with(&start)).count();
    assert!(in_w >= 900, "the long words are in W: {in_w}");
    testing::state_parts(&stores[0]);
    for t in [Text::prefix(&format!("{start}05")), Text::contains("zzz0999"), Text::prefix("zz")] {
        same(&stores[0], &stores[1], &text(t));
    }
    let parts = testing::state_parts(&stores[0]);
    let list = parts.iter().filter(|p| p.0 == "words").max_by_key(|p| p.2).expect("the words that only W has");
    assert!(list.2 >= in_w * 204, "the list in memory: {list:?}");
    assert!(list.1 >= list.2, "the reservation counts what the list allocated: {list:?}");
    close(stores, dirs)
}

/// A trace hour with many spans that own pieces (the map of its owners is long) and texts that point to the piece
/// of the first and then have one of their own: a seam, so a phrase of 10 positions or more over it is tested by D.
/// Laid out by hand (the numbers from `base` on); the stores are those of `two_by_hand`.
fn big_hour(stores: &[Store; 2], trace: &str, base: u64, at: i64, spans: usize) -> Result<()> {
    let first = words(&format!("{trace}h"), 60);
    let mut all = vec![(sp(trace, "head", at, &first, ""), Some(lay(base, &[(None, &first)]).1))];
    for i in 0..spans {
        let t = words(&format!("{trace}s{i}x"), 20);
        all.push((sp(trace, &format!("s{i:04}"), at + 1 + i as i64, &t, ""), Some(lay(base + 1 + i as u64, &[(None, &t)]).1)));
    }
    for i in 0..4 {
        let own = words(&format!("{trace}p{i}"), 60);
        all.push((sp(trace, &format!("p{i}"), at + 5_000 + i as i64, &format!("{first}{own}"), ""), Some(lay(base + 10_000 + i, &[(Some(base), &first), (None, &own)]).1)));
    }
    put_hand(stores, &all, false)
}

/// A search budget with room for the cells of a phrase of 15 words (the matcher reserves a list and its places for
/// each word, 15 x 1,888 bytes, before it makes them: the gate 4c review) and not for the work of D on top of them.
/// It was 1,000 bytes when the matcher's lists were not reserved.
const FILL: usize = 40_000;

/// 6.7 points 4 and 5 (V5 in its form of gate 4): a query fills cells and the parts of its segments, then the work
/// of D does not fit its budget (its lists, or the map of a trace hour of 200 spans): the segment falls back to the scan, which
/// takes the scan lock at once (nothing waits) while the query holds its cells, and ends with the control's answer.
/// Then a query on an old searcher over a commit: an export with a text condition made before a commit and read
/// after it gives the lines of the commit it was made on.
#[test]
fn a_query_that_falls_back_after_it_filled_cells() -> Result<()> {
    let (stores, dirs) = two_by_hand("fills")?;
    big_hour(&stores, "g", 1, 1_000, 200)?;
    let f = text(Text::phrase(&format!("{} {}", run("gh", 50, 10), run("gp2", 0, 5))));
    testing::search_budget(&stores[0], FILL);
    let before = testing::fast_counts(&stores[0]);
    let got = std::thread::scope(|s| {
        let h = s.spawn(|| stores[0].count(&f).unwrap());
        let t = std::time::Instant::now();
        while !h.is_finished() {
            assert!(t.elapsed() < std::time::Duration::from_secs(60), "the query waited for one minute");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.join().unwrap()
    });
    assert_eq!(got, stores[1].count(&f)?);
    assert_eq!(got, 1);
    let n = fast_since(&stores[0], before);
    assert!(n[9] > 0 && n[4] > 0, "cells made, then the segment fell back: {n:?}");
    assert_eq!(testing::scan_turns(&stores[0])[1], 0, "the scan did not wait");
    // An export made on the commit before, read after another commit.
    let export = stores[0].export(&ExportQuery { filter: f.clone() })?;
    let late = sp("g", "late", 1_000 + 9_000, &format!("{} {}", run("gh", 50, 10), run("gp2", 0, 5)), "");
    stores[0].write(vec![late])?;
    stores[0].commit()?;
    let lines = |e: Export| -> Result<usize> { Ok(e.collect::<Result<String>>()?.lines().count()) };
    assert_eq!(lines(export)?, 1, "the export reads the commit it was made on");
    assert_eq!(stores[0].count(&f)?, 2, "the new commit has the late span");
    testing::search_budget(&stores[0], 0);
    close(stores, dirs)
}

/// 6.7 point 2: a search holds parts of a segment (a test hold) while a commit and a purge replace the segment and
/// the searcher. The parts it holds are still counted, also after a search on the new searcher made its own and
/// the cache forgot the old ones; when the held search ends (with the answer of its own commit), they go.
#[test]
fn a_lease_over_a_commit_that_replaces_the_searcher() -> Result<()> {
    let (stores, dirs) = budget_store("lease", 2, 6)?;
    testing::state_parts(&stores[0]); // starts the list
    let f = text(Text::phrase(&over("b0a2", "b0q3", 6, 6, 40)));
    let want = stores[1].count(&f)?;
    let hold = Arc::new(testing::Hold::default());
    let _guard = LetGo(vec![hold.clone()]);
    testing::fast_hold(&stores[0], hold.clone());
    std::thread::scope(|s| -> Result<()> {
        // A check that fails in here lets the held search go: the scope waits for it, and `_guard` is dropped after
        // the scope (the test waited for ever when the count of the budget was wrong, 2026-12-27).
        let _go = LetGo(vec![hold.clone()]);
        let held = s.spawn(|| stores[0].count(&f).unwrap());
        wait_for(&|| hold.waiting.load(Relaxed));
        let held_bytes = testing::state_used(&stores[0]);
        assert!(held_bytes > 0);
        state_holds(&stores[0], usize::MAX, "a search held");
        // The span that matches is written again with another text, and the purge writes the segments again.
        for st in &stores {
            st.upsert(vec![sp("b0", "c03", 3, &words("new", 300), "")])?;
            st.commit()?;
            st.purge_deleted()?;
        }
        assert!(stores[0].count(&f)? < want, "the new searcher has one match fewer");
        state_holds(&stores[0], usize::MAX, "a search on the new searcher, the old one held");
        assert!(testing::state_used(&stores[0]) >= held_bytes, "the parts the held search holds are counted");
        hold.release.store(true, Relaxed);
        assert_eq!(held.join().unwrap(), want, "the held search answers for its own commit");
        Ok(())
    })?;
    // A new search: the cache forgets the parts of the segments that are gone.
    let used = testing::state_used(&stores[0]);
    same(&stores[0], &stores[1], &f);
    state_holds(&stores[0], usize::MAX, "after the held search");
    assert!(testing::state_used(&stores[0]) < used + 1, "the parts of the old segments went");
    close(stores, dirs)
}

/// 6.7 point 7 with the fast search: one query on the search threads, over several segments that each fill cells
/// and then fall back (the work of D does not fit), goes through the scan lock one batch at a time and ends; its
/// answers are the control's; the scan of a worker never waits for a lease of the query.
#[test]
fn parallel_segment_fallback_releases_query_leases() -> Result<()> {
    let (stores, dirs) = two_by_hand("parallel")?;
    for part in 0..5u64 {
        big_hour(&stores, &format!("q{part}"), 1 + part * 100_000, part as i64 * 100_000, 100)?;
    }
    let segments = stores[0].segments()?.iter().filter(|s| s.index == "spans").count();
    assert!(segments >= 4, "{segments} segments");
    testing::search_budget(&stores[0], FILL);
    let before = testing::fast_counts(&stores[0]);
    let parts: Vec<String> = (0..5).map(|p| format!("{} {}", run(&format!("q{p}h"), 50, 10), run(&format!("q{p}p1"), 0, 5))).collect();
    for p in &parts {
        let f = text(Text::phrase(p));
        let got = std::thread::scope(|s| {
            let h = s.spawn(|| testing::count_on_threads(&stores[0], &f, 4).unwrap());
            let t = std::time::Instant::now();
            while !h.is_finished() {
                assert!(t.elapsed() < std::time::Duration::from_secs(60), "the query waited for one minute");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            h.join().unwrap()
        });
        assert_eq!(got, stores[1].count(&f)?);
        assert_eq!(got, 1);
    }
    let n = fast_since(&stores[0], before);
    assert!(n[9] > 0 && n[4] >= 5, "cells made, then segments fell back: {n:?}");
    let turns = testing::scan_turns(&stores[0]);
    assert_eq!(turns[0], 1, "one batch in work at a time: {turns:?}");
    testing::search_budget(&stores[0], 0);
    close(stores, dirs)
}

/// C is the phrase query on the stitches of a span, for 9 positions or fewer only. The slots of two stitches are 17
/// positions apart: a phrase of more positions (here 18: two words with 16 words too long to index between them)
/// would match the last word of one stitch and the first of the next, which are not so in the text.
#[test]
fn a_phrase_of_10_positions_is_not_looked_for_in_the_stitches() -> Result<()> {
    let (stores, dirs) = two_by_hand("stitch-slots")?;
    let (a, n, b) = (words("sa", 20), words("sn", 20), words("sb", 20));
    let owner = (sp("t", "O", 1_000, &format!("{a}{b}"), ""), Some(lay(1, &[(None, &a), (None, &b)]).1));
    // P: A, its own N, then B: two seams. Slot 0 is the seam N|B (B's first 8 words at 16..23), slot 1 the seam A|N
    // (A's last 8 words at 40..47).
    let pointer = (sp("t", "P", 1_100, &format!("{a}{n}{b}"), ""), Some(lay(10, &[(Some(1), &a), (None, &n), (Some(2), &b)]).1));
    put_hand(&stores, &[owner, pointer], false)?;
    let long = "y".repeat(300);
    let holes = vec![long.as_str(); 16].join(" ");
    // The 8th word of B and the 8th last word of A: 17 positions apart in the stitches, in the other order in the text.
    let f = text(Text::phrase(&format!("sbw7 {holes} saw12")));
    assert_eq!(same(&stores[0], &stores[1], &f), 0);
    // A phrase of 9 positions over the seam N|B is found in the stitch.
    assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&format!("{} {}", run("sn", 15, 5), run("sb", 0, 4))))), 1);
    close(stores, dirs)
}

/// A query with a JSON escape (two words at one position: `nrefund` and `refund`) over texts with pointers: each
/// word at its place is a requirement of its own, in the own text, in the cells of B and in the tests of D.
#[test]
fn escape_variants_at_one_position_with_pointers() -> Result<()> {
    let (stores, dirs) = two("escapes", &manual())?;
    let bs = char::from(92); // a backslash
    let head = words("esc", 120);
    let with = format!("{head}see{bs}nRefund policy here {}", words("tail", 120));
    let without = format!("{head}see Refund policy here {}", words("tail", 120));
    let only_n = format!("{head}see nrefund policy here {}", words("tail", 120));
    for (i, t) in [&with, &without, &only_n].into_iter().enumerate() {
        let tr = format!("e{i}");
        let spans = vec![sp(&tr, "owner", 1_000, t, ""), sp(&tr, "pointer", 1_100, &format!("{t}{}", words(&format!("own{i}"), 80)), "")];
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    for q in [format!("see{bs}nRefund policy"), format!("see{bs}nRefund"), format!("{} see{bs}nRefund policy here tailw0", run("esc", 110, 10)), "see refund".to_string()] {
        same(&stores[0], &stores[1], &text(Text::phrase(&q)));
    }
    close(stores, dirs)
}

/// `Within` reads the word list of the text field (with frequencies) and of W (without) in one segment. Found on
/// a real store (`real-lmcache-new`): one reader of blocks for both lists read the list of W as a list with
/// frequencies, and a list of more than one block (128 spans) ended in a panic of Tantivy. Here 150 spans point to
/// one owner: the word `commonw` of the owner is only in W of their segment (150 spans), and `commonx` is in their
/// own texts.
#[test]
fn within_reads_the_lists_of_the_text_and_of_w() -> Result<()> {
    let (stores, dirs) = two("within-lists", &manual())?;
    // `commonw` in the first piece of the owner: a pointer of every span (their last piece of it is cut again).
    let owner = format!("{}commonw {}", words("ow", 20), words("ox", 400));
    for st in &stores {
        st.write(vec![sp("t", "owner", 1_000, &owner, "")])?;
        st.commit()?;
        st.write((0..150).map(|i| sp("t", &format!("p{i:03}"), 1_100 + i, &format!("{owner}commonx {}", words(&format!("p{i}x"), 40)), "")).collect::<Vec<_>>())?;
        st.commit()?;
    }
    let p = testing::pieces_of(&stores[0])?;
    assert!(p.iter().filter(|r| r.texts[0].words.iter().any(|w| w == "commonw")).count() >= 140, "commonw is in W of the spans that point to the owner");
    for t in [Text::prefix("common"), Text::contains("ommon"), Text::prefix("commonw"), Text::words("commonw")] {
        assert!(same(&stores[0], &stores[1], &text(t.clone())) >= 140, "{t:?}");
    }
    close(stores, dirs)
}

/// An owner text of more than 256 own pieces has two runs in its column (`p_in`: a run holds at most 256 numbers).
/// D finds the owner of a piece of the second run in the map of the trace hour: a phrase of 10 positions or more
/// over the seam of that piece and the own text of a span that points to it, in another segment; and B finds a phrase
/// inside that piece. Laid out by hand: 300 small pieces.
#[test]
fn an_owner_text_of_two_runs() -> Result<()> {
    let (stores, dirs) = two_by_hand("two-runs")?;
    // Pieces of 20 words: a phrase at the start of a piece is no part of the stitch of the seam after it.
    let pieces: Vec<String> = (0..300).map(|i| words(&format!("r{i}x"), 20)).collect();
    let owner_text: String = pieces.concat();
    let layout: Vec<(Option<u64>, &str)> = pieces.iter().map(|p| (None, p.as_str())).collect();
    let owner = (sp("t", "O", 1_000, &owner_text, ""), Some(lay(1, &layout).1));
    let mine = words("mine", 20);
    // P: piece 291 of the owner (number 291: the second run), then its own text.
    let pointer = (sp("t", "P", 1_100, &format!("{}{mine}", pieces[290]), ""), Some(lay(1_000, &[(Some(291), &pieces[290]), (None, &mine)]).1));
    // Two commits: the owner and P in two segments (the range of the numbers that the owner's segment owns must
    // reach the end of its second run, not only its first numbers).
    put_hand(&stores, &[owner], false)?;
    put_hand(&stores, &[pointer], false)?;
    assert!(testing::pieces_of(&stores[0])?.iter().any(|r| r.span_id == "P" && r.pointers == [291]), "P points to piece 291");
    let before = testing::fast_counts(&stores[0]);
    for t in [format!("{} {}", run("r290x", 14, 6), run("mine", 0, 6)), format!("{} {}", run("r290x", 12, 8), run("mine", 0, 3)), run("r290x", 1, 6)] {
        assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&t))), 1 + t.starts_with("r290xw1 ") as u64, "{t}");
    }
    let n = fast_since(&stores[0], before);
    assert!(n[11] >= 2 && n[12] >= 2, "D tested and found P: {n:?}");
    close(stores, dirs)
}

/// D tests EVERY word of the phrase, also those more than 8 positions from the seam (no stitch holds them): a
/// phrase whose last 16 words are in the span over the seam of its pointer piece and its own piece, and whose first 4
/// words are in the span but elsewhere, is no answer. The first 4 words are in other spans of the segment too, so
/// the anchor of D (the word with the shortest lists) is a word after them, in the pointer piece.
#[test]
fn d_tests_every_word_of_the_phrase() -> Result<()> {
    let (stores, dirs) = two_by_hand("every-word")?;
    let a = words("a", 40);
    let b = format!("{}xw0 xw1 xw2 xw3 {}", words("b", 30), words("c", 10));
    put_hand(&stores, &[(sp("t", "O", 1_000, &a, ""), Some(lay(1, &[(None, &a)]).1))], false)?;
    put_hand(
        &stores,
        &[(sp("t", "P", 1_100, &format!("{a}{b}"), ""), Some(lay(10, &[(Some(1), &a), (None, &b)]).1)), (sp("u", "Q", 1_200, "xw0 xw1 xw2 xw3", ""), None)],
        false,
    )?;
    let before = testing::fast_counts(&stores[0]);
    let wrong = format!("xw0 xw1 xw2 xw3 {} {}", run("a", 32, 8), run("b", 0, 8));
    assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&wrong))), 0, "the first words are not before the seam");
    let right = format!("{} {}", run("a", 28, 12), run("b", 0, 8));
    assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&right))), 1);
    let n = fast_since(&stores[0], before);
    assert!(n[11] >= 2, "D tested the span: {n:?}");
    close(stores, dirs)
}

/// A word in every span of a segment, in the own text of some and in W of the others (the two lists never share a
/// span, I2): the fast search answers "every span" without a walk of the lists, and the answer is the control's.
#[test]
fn a_word_in_every_span() -> Result<()> {
    let (stores, dirs) = two("every-span", &manual())?;
    let first = format!("everyw {}", words("e", 300));
    for st in &stores {
        st.write(vec![sp("t", "owner", 1_000, &first, "")])?;
        st.commit()?;
        // One segment: spans that point to the first piece (the word in their W) and one that has it in its own text.
        let mut spans: Vec<Span> = (0..5).map(|i| sp("t", &format!("p{i}"), 1_100 + i, &format!("{first}{}", words(&format!("p{i}x"), 40)), "")).collect();
        spans.push(sp("u", "own", 1_200, "everyw is here", ""));
        st.write(spans)?;
        st.commit()?;
    }
    let p = testing::pieces_of(&stores[0])?;
    assert!(p.iter().filter(|r| r.texts[0].words.iter().any(|w| w == "everyw")).count() == 5, "the word is in W of the five spans that point");
    assert_eq!(same(&stores[0], &stores[1], &text(Text::words("everyw"))), 7);
    // A word in all but one span of that segment (in W of the five): their lists do not cover it.
    assert_eq!(same(&stores[0], &stores[1], &text(Text::words("ew7"))), 6);
    close(stores, dirs)
}

/// An owner whose own text has a gap (its own pieces, a pointer run, its own pieces again) and a span that points
/// to its pieces after the gap. B maps a match in the owner to its own pieces by the ends of the pieces (`o_in`),
/// which count the gap: a phrase inside a piece after the gap is found in the span that points to it.
#[test]
fn an_owner_with_a_gap() -> Result<()> {
    let (stores, dirs) = two("owner-gap", &manual())?;
    // A long middle text: the cuts of the owner's text line up again with those of the first span after a while.
    let (x, a, b) = (words("x", 3_000), words("a", 300), words("b", 300));
    for st in &stores {
        st.write(vec![sp("t", "first", 1_000, &x, "")])?;
        st.commit()?;
        st.write(vec![sp("t", "owner", 1_100, &format!("{a}{x}{b}"), "")])?;
        st.commit()?;
        st.write(vec![sp("t", "pointer", 1_200, &format!("{a}{x}{b}"), "")])?;
        st.commit()?;
    }
    let rows = testing::pieces_of(&stores[0])?;
    let owner = rows.iter().find(|r| r.span_id == "owner").expect("the owner");
    assert!(owner.texts[0].ends.iter().any(|e| e.1) && owner.texts[0].values.contains(&0), "the owner's own text has a gap");
    let p = rows.iter().find(|r| r.span_id == "pointer").expect("the span");
    assert!(p.texts[0].own.len() < 2, "the span points to the owner's pieces: own {:?}", p.texts[0].own);
    // Also in the owner's last piece: an end that left out the gap would place it after the last piece.
    for t in [run("b", 150, 5), run("b", 200, 3), run("a", 100, 4), run("b", 296, 4)] {
        assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&t))), 2, "{t}");
    }
    close(stores, dirs)
}

/// Planted bug N12 of gate 4b: the places of a word in an owner are reserved before they are read. The first piece
/// of the owner has the word `zz` 40,000 times; a phrase of 11 positions over the seams of a span that points to it
/// makes D read the places of `zz` in the owner (160 KB). While the search is held, every part has reserved at least
/// what it allocated, and the count of the budget is their sum.
#[test]
fn the_places_of_a_word_in_an_owner_are_reserved() -> Result<()> {
    let (stores, dirs) = two_by_hand("places")?;
    // 40,000 places (160 KB): more than the slack of the other reservations of the work of D (about 66 KB here).
    let a1 = format!("{}{}", words("h", 50), "zz ".repeat(40_000));
    let a2 = words("t", 6);
    let b = words("o", 60);
    put_hand(&stores, &[(sp("t", "owner", 1_000, &format!("{a1}{a2}"), ""), Some(lay(1, &[(None, &a1), (None, &a2)]).1))], false)?;
    put_hand(&stores, &[(sp("t", "pointer", 1_100, &format!("{a1}{a2}{b}"), ""), Some(lay(10, &[(Some(1), &a1), (Some(2), &a2), (None, &b)]).1))], false)?;
    let f = text(Text::phrase(&format!("zz zz {} {}", run("t", 0, 6), run("o", 0, 3))));
    testing::state_parts(&stores[0]); // starts the list
    let want = stores[1].count(&f)?;
    assert_eq!(want, 1, "the pointer has the whole phrase");
    let before = testing::fast_counts(&stores[0]);
    let hold = Arc::new(testing::Hold::default());
    let _guard = LetGo(vec![hold.clone()]);
    testing::fast_hold(&stores[0], hold.clone());
    // The parts are read while the search is held, and the hold goes BEFORE any check: a failed check must not
    // leave the held search waiting (the scope would wait for it for ever).
    let (parts, used) = std::thread::scope(|s| {
        let held = s.spawn(|| stores[0].count(&f).unwrap());
        wait_for(&|| hold.waiting.load(Relaxed));
        let seen = (testing::state_parts(&stores[0]), testing::state_used(&stores[0]));
        hold.release.store(true, Relaxed);
        assert_eq!(held.join().unwrap(), want);
        seen
    });
    assert!(parts.iter().all(|p| p.1 >= p.2), "a part allocated more than it reserved while D held its work: {parts:?}");
    assert_eq!(used, parts.iter().map(|p| p.1).sum::<usize>(), "the count of the budget is the sum of what is alive: {parts:?}");
    let n = fast_since(&stores[0], before);
    assert!(n[11] > 0, "D tested the pointer: {n:?}");
    close(stores, dirs)
}

/// D tests only the spans inside the time range of the filter level (D455): five spans of a trace have the
/// phrase over the seam of their pointer piece and their own piece, and the filter asks for the time of one. The
/// answer is the control's and the scan's, and D tested ONE span for the count and one for the list (without the
/// rule: five each). With no range D tests all five. A and B are not narrowed: a phrase inside the owner's piece
/// finds the spans of the range through B though the owner is outside it.
#[test]
fn d_tests_only_the_spans_in_the_time_range() -> Result<()> {
    let (stores, dirs) = two_by_hand("d-range")?;
    let a = words("a", 40);
    put_hand(&stores, &[(sp("t", "O", 1_000, &a, ""), Some(lay(1, &[(None, &a)]).1))], false)?;
    let pointers: Vec<(Span, Option<HandText>)> = (0..5u64)
        .map(|i| {
            let b = format!("{}{}", words("b", 10), words(&format!("u{i}x"), 20));
            (sp("t", &format!("P{i}"), 1_100 + 100 * i as i64, &format!("{a}{b}"), ""), Some(lay(10 + 10 * i, &[(Some(1), &a), (None, &b)]).1))
        })
        .collect();
    put_hand(&stores, &pointers, false)?;
    let phrase = format!("{} {}", run("a", 28, 12), run("b", 0, 8));
    for (from, to, want, tested) in [(Some(1_300), Some(1_301), 1, 2), (Some(1_200), Some(1_400), 2, 4), (Some(1_301), None, 2, 4), (None, Some(1_100), 0, 0), (None, None, 5, 10)] {
        let f = Filter { text: Some(Text::phrase(&phrase)), from, to, ..Default::default() };
        let before = testing::fast_counts(&stores[0]);
        assert_eq!(answer(&stores[0], &f), answer(&stores[1], &f), "{from:?} {to:?}: the fast search");
        let n = fast_since(&stores[0], before);
        assert_eq!((stores[1].count(&f)?, n[11], n[12], n[4]), (want, tested, tested, 0), "{from:?} {to:?}: the count, the spans D tested, its answers, no way back: {n:?}");
        assert_eq!(same(&stores[0], &stores[1], &f), want, "{from:?} {to:?}");
        // A phrase inside the owner's piece (A for the owner, B for the five spans): the range is the level's
        // alone, never a filter of the cell (the owner is outside every range here, and B still finds the spans).
        let inner = Filter { text: Some(Text::phrase(&run("a", 5, 12))), from, to, ..Default::default() };
        assert_eq!(same(&stores[0], &stores[1], &inner), want + (from.is_none() && to.is_some_and(|t| t > 1_000)) as u64 + (from.is_none() && to.is_none()) as u64, "{from:?} {to:?}: inside the owner's piece");
    }
    close(stores, dirs)
}

/// The work of D starts again past what it keeps (D454): 60 traces, in each an owner of 3,000 pieces (the ends
/// of its pieces are 24 KiB in the work) and a span with the phrase over the seam of its pointer piece and its own
/// piece. All of them in the work at once are 1.4 MiB and more; with the rule the work holds at most 1 MiB and what
/// one trace adds when the search ends, it started again, and the answer is the control's and the scan's.
#[test]
fn the_work_of_d_starts_again_past_what_it_keeps() -> Result<()> {
    let (stores, dirs) = two_by_hand("d-again")?;
    let pieces: Vec<String> = (0..2_999).map(|k| words(&format!("p{k}x"), 8)).chain([words("z", 12)]).collect();
    let owner_text: String = pieces.concat();
    let layout: Vec<(Option<u64>, &str)> = pieces.iter().map(|p| (None, p.as_str())).collect();
    let mine = words("m", 10);
    let mut spans = Vec::new();
    for i in 0..60u64 {
        let (trace, base) = (format!("t{i}"), 1 + 10_000 * i);
        spans.push((sp(&trace, "O", 1_000, &owner_text, ""), Some(lay(base, &layout).1)));
        spans.push((sp(&trace, "P", 1_100, &format!("{}{mine}", pieces[2_999]), ""), Some(lay(base + 5_000, &[(Some(base + 2_999), &pieces[2_999]), (None, &mine)]).1)));
    }
    put_hand(&stores, &spans, false)?;
    let f = text(Text::phrase(&format!("{} {}", run("z", 0, 12), run("m", 0, 8))));
    let before = testing::fast_counts(&stores[0]);
    assert_eq!(same(&stores[0], &stores[1], &f), 60);
    let n = fast_since(&stores[0], before);
    assert!(n[11] >= 120 && n[12] >= 120 && n[4] == 0 && n[37] >= 2, "D tested and found the 60 spans for the count and for the list, and its work started again: {n:?}");
    // What the work holds when the search of a segment ends.
    testing::state_parts(&stores[0]); // starts the list
    let hold = Arc::new(testing::Hold::default());
    let _guard = LetGo(vec![hold.clone()]);
    testing::fast_hold(&stores[0], hold.clone());
    let parts = std::thread::scope(|s| {
        let held = s.spawn(|| stores[0].count(&f).unwrap());
        wait_for(&|| hold.waiting.load(Relaxed));
        let seen = testing::state_parts(&stores[0]);
        hold.release.store(true, Relaxed);
        assert_eq!(held.join().unwrap(), 60);
        seen
    });
    let work: Vec<_> = parts.iter().filter(|p| p.0 == "work of D").collect();
    assert!(!work.is_empty() && work.iter().all(|p| p.1 >= p.2 && p.1 <= (1 << 20) + (64 << 10) + (200 << 10)), "the work of D holds at most what it keeps, one trace more and its cursors (20 words, 8 KiB each): {parts:?}");
    close(stores, dirs)
}

/// D reads the owners of a later candidate that lie BEFORE its cursors (D457): the owner of trace `b` is the
/// first document of its segment and the owner of trace `a` the second; the span of `a` is tested first (its owner
/// moves the cursors of every word of the phrase to the second document), then the span of `b`, whose owner is
/// before them: each cursor starts again from its kept copy. Both spans are answers (a cursor that stayed where it
/// was finds no place in the first owner, and the span of `b` is lost).
#[test]
fn d_finds_an_owner_before_its_cursors() -> Result<()> {
    let (stores, dirs) = two_by_hand("d-rewind")?;
    let a = words("a", 40);
    let b = words("b", 20);
    put_hand(&stores, &[(sp("b", "O", 1_000, &a, ""), Some(lay(1, &[(None, &a)]).1)), (sp("a", "O", 1_001, &a, ""), Some(lay(101, &[(None, &a)]).1))], false)?;
    put_hand(
        &stores,
        &[
            (sp("a", "P", 1_100, &format!("{a}{b}"), ""), Some(lay(110, &[(Some(101), &a), (None, &b)]).1)),
            (sp("b", "P", 1_101, &format!("{a}{b}"), ""), Some(lay(10, &[(Some(1), &a), (None, &b)]).1)),
        ],
        false,
    )?;
    let before = testing::fast_counts(&stores[0]);
    assert_eq!(same(&stores[0], &stores[1], &text(Text::phrase(&format!("{} {}", run("a", 28, 12), run("b", 0, 8))))), 2);
    let n = fast_since(&stores[0], before);
    assert!(n[11] >= 4 && n[12] >= 4 && n[38] > 0 && n[4] == 0, "D tested and found both spans, and cursors started again: {n:?}");
    close(stores, dirs)
}
