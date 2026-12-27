//! Many traces open at once (ANU-72 step C; F173.1 to F173.4, D676 to D679): a company with many agents has every agent's
//! trace in work at the same time. What a trace costs in the writer's memory, what the writer does when the tables do not
//! fit, and that nothing of it changes an answer.
//!
//! THE RULE OF THESE TESTS: a control store with no pieces gets the same calls, and every answer is the same; the invariants
//! of pieces hold on what the index says (`shared/invariants.rs`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

/// The counters of `testing` are of the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("magpie-open-traces-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The options of a store whose commits are the calls of the test. (Small blocks of documents: a load takes room for one.)
fn manual(pieces: bool) -> Options {
    Options { commit_interval: None, durability: Durability::None, load_memory_bytes: Some(0), docstore_block_bytes: 16 << 10, pieces, ..Default::default() }
}

/// `w`: the writer's account, in bytes (0: that of the product). A load may take what is free of it.
fn open(dir: &Path, o: Options, w: usize) -> Store {
    testing::WRITER_BYTES.set(w);
    piece_memory::set_test_limit("reload", (w > 0).then_some(32 << 20));
    let st = Store::open(dir, o).unwrap();
    testing::WRITER_BYTES.set(0);
    piece_memory::set_test_limit("reload", None);
    st
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}

/// A text that nothing else has, of words that many texts have.
fn own(r: &mut Rng, bytes: usize) -> String {
    let mut t = String::new();
    while t.len() < bytes {
        t.push_str(&format!("word{} ", r.below(5_000)));
    }
    t
}

fn span(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    Span { input: input.into(), output: output.into(), ended_at: Some(at + 3), ..Span::new(trace, id, "llm_call", at) }
}

/// Step `k` of every agent, then the next step: so all traces are open at the same time. Each step sends the chat until
/// then and gets an answer.
struct Agents {
    chats: Vec<String>,
    r: Rng,
}

impl Agents {
    fn new(n: usize) -> Agents {
        Agents { chats: vec![String::new(); n], r: Rng(7) }
    }
    fn step(&mut self, k: usize) -> Vec<Span> {
        let (chats, r) = (&mut self.chats, &mut self.r);
        chats
            .iter_mut()
            .enumerate()
            .map(|(t, chat)| {
                chat.push_str(&own(r, 1_500));
                let answer = own(r, 400);
                let s = span(&format!("t{t}"), &format!("s{t}-{k}"), (t * 100 + k) as i64, chat, &answer);
                chat.push_str(&answer);
                s
            })
            .collect()
    }
}

/// The same spans and the same answers.
fn same(when: &str, with: &Store, without: &Store) {
    let lines = |st: &Store| {
        let export: String = st.export(&ExportQuery::default()).unwrap().collect::<Result<_>>().unwrap();
        let mut lines: Vec<String> = export.lines().map(String::from).collect();
        lines.sort_unstable();
        lines
    };
    assert!(lines(with) == lines(without), "{when}: other spans");
    // The summaries: the writer makes them from the facts that it remembers.
    let traces = |st: &Store| st.find_traces(&TraceQuery { limit: 1_000_000, ..Default::default() }).unwrap().traces;
    let (a, b) = (traces(with), traces(without));
    let other = a.iter().zip(&b).find(|(a, b)| a != b);
    assert!(a.len() == b.len() && other.is_none(), "{when}: {} and {} traces, other summaries: {other:?}", a.len(), b.len());
    for text in [Text::words("word7"), Text::words("word17 word4000"), Text::contains("7 word1"), Text::prefix("word12")] {
        let f = Filter { text: Some(text.clone()), ..Default::default() };
        assert_eq!(with.count(&f).unwrap(), without.count(&f).unwrap(), "{when}: {text:?}");
    }
    invariants::check(with).unwrap_or_else(|e| panic!("{when}: {e}"));
}

/// Of `testing::PIECE_NAMES` and of the counts of the budget.
const POINTERS: usize = 3;
const LOADED: usize = 24;
const REFUSED: usize = 6;
const EVICTED: usize = 7;
const ROOM_COMMITS: usize = 9;

/// 4,000 agents at once in a writer's account of 4 MiB: 1,048 bytes for each. That is 125,000 agents in the account of
/// the product. Their tables fit, so nothing is pushed out and nothing is read back. (With a table of three hash maps a
/// trace of `small` took about 2,500 bytes, and this store pushed tables out from the second step on.)
#[test]
fn the_tables_of_thousands_of_open_traces_fit() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = (Dir::new("fit"), Dir::new("fit-off"));
    let (with, without) = (open(&a.0, manual(true), 4 << 20), open(&b.0, manual(false), 0));
    let mut agents = Agents::new(4_000);
    for k in 0..4 {
        for part in agents.step(k).chunks(500) {
            with.write(part.to_vec()).unwrap();
            without.write(part.to_vec()).unwrap();
        }
        with.commit().unwrap();
        without.commit().unwrap();
    }
    let (p, c, w) = (testing::piece_counts(&with), testing::budget_counts(&with), testing::reload_accounts(&with));
    eprintln!("4,000 agents: {} new pieces, {} pointers, W {} now, {} at the most ({} a trace)", p[2], p[POINTERS], w[0], w[1], w[0] / 4_000);
    assert!(p[POINTERS] > 4_000 * 2, "the steps point to the steps before: {p:?}");
    assert_eq!((c[EVICTED], c[ROOM_COMMITS], p[LOADED]), (0, 0, 0), "tables pushed out, commits for room, tables read back");
    same("4,000 agents", &with, &without);
}

/// Six steps of so many agents, each step a commit, into both stores. Gives the writes and the bytes of their texts.
fn steps(agents: usize, with: &Store, without: &Store) -> (u64, u64) {
    let mut agents = Agents::new(agents);
    let (mut writes, mut text) = (0u64, 0u64);
    for k in 0..6 {
        for part in agents.step(k).chunks(500) {
            (writes, text) = (writes + part.len() as u64, text + part.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum::<u64>());
            with.write(part.to_vec()).unwrap();
            without.write(part.to_vec()).unwrap();
        }
        with.commit().unwrap();
        without.commit().unwrap();
    }
    (writes, text)
}

/// 3,000 agents in an account with room for the tables of two thirds of them. The tables that were not used for the longest
/// time go, and the facts of their traces stay (D677): no commit reads the spans of these traces from the index again.
/// (Before, each of these traces was read again: its facts and its tables were one unit.)
#[test]
fn the_facts_of_a_trace_stay_when_its_tables_go() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = (Dir::new("small-w"), Dir::new("small-w-off"));
    let (with, without) = (open(&a.0, manual(true), 2 << 20), open(&b.0, manual(false), 0));
    let read = testing::work_now()[3];
    let (writes, _) = steps(3_000, &with, &without);
    let read = testing::work_now()[3] - read;
    let (p, c) = (testing::piece_counts(&with), testing::budget_counts(&with));
    eprintln!("3,000 agents, no room: {writes} writes, {} tables pushed out, {} loads, {} refused for room, {} commits for room, {read} facts read again", c[EVICTED], p[LOADED], c[REFUSED], c[ROOM_COMMITS]);
    assert!(c[EVICTED] > 1_500 && p[LOADED] > 0 && c[REFUSED] > 1_000, "the test needs a store with no room: {c:?} {p:?}");
    assert_eq!((read, c[ROOM_COMMITS]), (0, 0), "facts of these traces read from the index again, and commits only for the room");
    same("no room", &with, &without);
}

/// 3,000 agents and a cache for the facts of 100 of them: every write finds its trace with no tables. (A company with more
/// spans in its open traces than `trace_cache_spans`.) A load costs the work of writing tens of kilobytes of text, for a
/// pointer or two: so the loads get a part of the work of the index and no more (the purse, D678). Not one load for each
/// write, as it was: 15,000 loads here.
#[test]
fn the_loads_are_a_small_part_of_the_work() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = (Dir::new("small-cache"), Dir::new("small-cache-off"));
    // (The blocks of the product: a load unpacks one for each span that it reads.)
    let o = |pieces| Options { trace_cache_spans: 600, docstore_block_bytes: 1 << 20, ..manual(pieces) };
    let (with, without) = (open(&a.0, o(true), 0), open(&b.0, o(false), 0));
    let (writes, text) = steps(3_000, &with, &without);
    let p = testing::piece_counts(&with);
    eprintln!("3,000 agents, a cache of 600 spans: {writes} writes of {text} bytes, {} loads, {} documents of them read", p[LOADED], p[27]);
    assert!(p[LOADED] > 100 && p[LOADED] < writes / 4, "{} loads for {writes} writes", p[LOADED]);
    same("a small cache", &with, &without);
}

/// A store that has no piece yet, and more open traces than it remembers: every trace is forgotten before its second step.
/// The first text that repeats loads its trace, also when no trace ever had a piece. (Before, a store with no piece made no
/// load, and with no load it never got its first piece: nothing was shared for as long as the traffic was like this. The
/// same for a store that was made with the option off.)
#[test]
fn a_store_with_no_piece_yet_shares_too() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = (Dir::new("first-piece"), Dir::new("first-piece-off"));
    let (with, without) = (open(&a.0, Options { trace_cache_spans: 50, ..manual(true) }, 0), open(&b.0, manual(false), 0));
    let mut agents = Agents::new(200);
    for k in 0..5 {
        for part in agents.step(k).chunks(25) {
            for st in [&with, &without] {
                st.write(part.to_vec()).unwrap();
                st.commit().unwrap();
            }
        }
    }
    let p = testing::piece_counts(&with);
    eprintln!("200 agents, all forgotten: {} loads, {} pointers", p[LOADED], p[POINTERS]);
    assert!(p[LOADED] > 20 && p[POINTERS] > 5, "{p:?}");
    same("the first piece", &with, &without);
}

/// A trace gets its tables back in the MIDDLE of a commit, at the first text that repeats (D678). What the commit did to
/// the trace before that counts: a span that was replaced owns nothing any more, and an hour that is written again whole
/// shares nothing. (A pointer to a piece of a replaced span would have no owner: its text could not be read.)
#[test]
fn a_load_in_the_middle_of_a_commit_knows_what_the_commit_did() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    testing::CUT_ALL.set(true); // every long text is cut, and every load is paid for
    let mut r = Rng(11);
    let (x, y, z) = (own(&mut r, 9_000), own(&mut r, 9_000), own(&mut r, 5_000));
    // `pointed`: a live span points to the text that is replaced before the load.
    for pointed in [false, true] {
        let (a, b) = (Dir::new("middle"), Dir::new("middle-off"));
        let first = |st: &Store| {
            st.write(vec![span("t", "a", 10, &x, "ok"), span("t", "b", 20, &y, "ok")]).unwrap();
            if pointed {
                st.write(vec![span("t", "p", 30, &format!("{x}{z}"), "ok")]).unwrap();
            }
            st.commit().unwrap();
        };
        // The second store has no tables: it opens again.
        for (d, pieces) in [(&a, true), (&b, false)] {
            let st = open(&d.0, manual(pieces), 0);
            first(&st);
            st.close().unwrap();
        }
        let (with, without) = (open(&a.0, manual(true), 0), open(&b.0, manual(false), 0));
        for st in [&with, &without] {
            st.upsert(vec![span("t", "a", 10, "short now", "ok")]).unwrap(); // no text to cut: no load yet
        }
        assert_eq!(testing::read_back(&with).map(|_| testing::piece_counts(&with)[LOADED]).unwrap_or(0), 0, "pointed {pointed}: a short text needs no tables");
        for st in [&with, &without] {
            st.write(vec![span("t", "c", 40, &x, "ok"), span("t", "d", 50, &y, &x)]).unwrap();
            st.commit().unwrap();
        }
        let p = testing::piece_counts(&with);
        assert_eq!(p[LOADED], 1, "pointed {pointed}: the text that repeats loads the tables: {p:?}");
        match pointed {
            // `c` owns its text, `d` points to `b` and to `c`.
            false => assert!(p[POINTERS] >= 2 && p[12] == 0 && p[17] == 0, "{p:?}"),
            // The tables know that `p` points to the old `a`: the hour is written again whole.
            true => assert!(p[POINTERS] == 0 && p[16] == 1, "{p:?}"),
        }
        same(&format!("pointed {pointed}"), &with, &without);
        with.close().unwrap();
        same(&format!("pointed {pointed}, open again"), &open(&a.0, manual(true), 0), &without);
    }
    testing::CUT_ALL.set(false);
}

/// A trace that cannot load (no room) is asked once in a commit, not for each of its texts that repeat.
#[test]
fn a_refused_load_is_not_tried_again_in_its_commit() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    testing::CUT_ALL.set(true);
    let d = Dir::new("once");
    let mut r = Rng(5);
    let text = own(&mut r, 6_000);
    let st = open(&d.0, manual(true), 0);
    st.write(vec![span("t", "a", 10, &text, "ok")]).unwrap();
    st.close().unwrap();
    let st = open(&d.0, manual(true), 64 << 10);
    for commit in 1..3 {
        for i in 0..5 {
            st.write(vec![span("t", &format!("b{commit}-{i}"), 20, &text, "ok")]).unwrap();
        }
        st.commit().unwrap();
        let p = testing::piece_counts(&st);
        assert_eq!((p[LOADED], p[25]), (0, commit), "a refused load in each commit: {p:?}");
    }
    testing::CUT_ALL.set(false);
}
