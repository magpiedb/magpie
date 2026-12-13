//! Which texts of a store with pieces are cut (ANU-72, D-W-8 to D-W-11; the rule: `src/seen.rs`), on whole stores: only a
//! text that repeats, in the write of the other one or in a later one, however the spans are put into writes.
//!
//! THE RULE OF THESE TESTS: a control store with no pieces gets the same calls, and every answer is the same; the invariants
//! of pieces hold on what the index says (`shared/invariants.rs`).

use std::path::{Path, PathBuf};

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("magpie-repeated-{tag}-{}", std::process::id()));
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

/// Every commit is a call of the test, and one segment each, so the sizes of two stores compare.
fn open(dir: &Path, pieces: bool) -> Store {
    Store::open(dir, Options { commit_interval: None, durability: Durability::Os, load_memory_bytes: Some(0), indexing_threads: 1, pieces, ..Default::default() }).unwrap()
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

fn span(trace: usize, id: &str, at: usize, input: &str, output: &str) -> Span {
    Span { input: input.into(), output: output.into(), ended_at: Some(at as i64 + 3), ..Span::new(format!("t{trace}"), id, "llm_call", at as i64) }
}

/// Agent runs: each step has the chat until then as its input and the next message as its output.
fn runs(r: &mut Rng, traces: usize, steps: usize) -> Vec<Span> {
    let mut chats = vec![String::new(); traces];
    let mut out = Vec::new();
    for k in 0..steps {
        for (t, chat) in chats.iter_mut().enumerate() {
            let (a, b) = (700 + r.below(2500), 300 + r.below(1500));
            chat.push_str(&own(r, a));
            let answer = own(r, b);
            out.push(span(t, &format!("s{t}-{k}"), t * 1000 + k, chat, &answer));
            chat.push_str(&answer);
        }
    }
    out
}

fn bytes(dir: &Path) -> u64 {
    let of = |d: &Path| std::fs::read_dir(d).unwrap().flatten().filter(|e| e.path().extension().is_some()).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum::<u64>();
    of(&testing::live(dir))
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
    for text in [Text::words("word7"), Text::words("word17 word4000"), Text::contains("ord99"), Text::contains("7 word1"), Text::prefix("word12"), Text::prefix("word3 word4")] {
        let f = Filter { text: Some(text.clone()), ..Default::default() };
        assert_eq!(with.count(&f).unwrap(), without.count(&f).unwrap(), "{when}: {text:?}");
    }
    invariants::check(with).unwrap_or_else(|e| panic!("{when}: {e}"));
}

/// (`testing::PIECE_NAMES`): texts cut and planned, pointer pieces, texts written whole in a PLAIN hour, hard cases of an
/// upsert, texts kept by one.
fn counts(st: &Store) -> [u64; 5] {
    let c = testing::piece_counts(st);
    [c[0], c[3], c[12], c[16] + c[17], c[20]]
}

/// With no repeats the store with pieces is the store without them: no text is cut, and the files are as large.
#[test]
fn texts_that_do_not_repeat_are_whole() {
    let mut r = Rng(1);
    let spans: Vec<Span> = (0..600).map(|i| { let (a, b) = (own(&mut r, 3000), own(&mut r, 1000)); span(i % 7, &format!("s{i}"), i, &a, &b) }).collect();
    for batch in [1, 50, 600] {
        let dirs = [Dir::new(&format!("own-on-{batch}")), Dir::new(&format!("own-off-{batch}"))];
        let [with, without] = [0, 1].map(|i| open(&dirs[i].0, i == 0));
        for st in [&with, &without] {
            for b in spans.chunks(batch) {
                st.write(b.to_vec()).unwrap();
            }
            st.commit().unwrap();
        }
        assert_eq!(counts(&with), [0; 5], "writes of {batch}");
        same(&format!("writes of {batch}"), &with, &without);
        with.close().unwrap();
        without.close().unwrap();
        let [on, off] = [0, 1].map(|i| bytes(&dirs[i].0));
        assert!(on * 1000 <= off * 1002, "writes of {batch}: {on} bytes with pieces, {off} without");
    }
}

/// Agent runs share their texts with writes of every size, in the order of their times or in any order.
#[test]
fn the_size_and_the_order_of_the_writes_do_not_decide() {
    let mut r = Rng(2);
    let spans = runs(&mut r, 12, 14);
    let mut mixed = spans.clone();
    for i in (1..mixed.len()).rev() {
        mixed.swap(i, r.below(i + 1));
    }
    let mut sizes = Vec::new();
    for (order, spans) in [("in order", &spans), ("in any order", &mixed)] {
        for batch in [1, 20, 100, 1000] {
            let when = format!("{order}, writes of {batch}");
            let dirs = [Dir::new(&format!("{}-on-{batch}", order.len())), Dir::new(&format!("{}-off-{batch}", order.len()))];
            let [with, without] = [0, 1].map(|i| open(&dirs[i].0, i == 0));
            for st in [&with, &without] {
                for b in spans.chunks(batch) {
                    st.write(b.to_vec()).unwrap();
                }
                st.commit().unwrap();
            }
            same(&when, &with, &without);
            let c = counts(&with);
            with.close().unwrap();
            without.close().unwrap();
            let [on, off] = [0, 1].map(|i| bytes(&dirs[i].0));
            eprintln!("{when}: {on} bytes with pieces, {off} without, {:.3}; {c:?}", on as f64 / off as f64);
            assert_eq!(c[2..4], [0, 0], "{when}");
            sizes.push((when, on as f64 / off as f64));
        }
    }
    for (when, part) in &sizes {
        let most = if when.starts_with("in order") { 0.60 } else { 0.75 };
        assert!(*part < most, "{when}: {part:.3} of the store without pieces");
    }
}

/// A server sends each span two times, when it starts and when it ends, and a client that got no answer sends a write
/// again. The same text keeps its pieces, so no trace hour becomes PLAIN, and what comes later still points to them.
#[test]
fn a_span_that_comes_again_keeps_its_pieces() {
    let mut r = Rng(3);
    let spans = runs(&mut r, 5, 12);
    for batch in [1, 8, 60] {
        let when = format!("writes of {batch}");
        let dirs = [Dir::new(&format!("again-on-{batch}")), Dir::new(&format!("again-off-{batch}"))];
        let [with, without] = [0, 1].map(|i| open(&dirs[i].0, i == 0));
        for st in [&with, &without] {
            for (i, b) in spans.chunks(batch).enumerate() {
                st.upsert(b.iter().map(|s| Span { output: String::new(), ended_at: None, ..s.clone() })).unwrap();
                if i % 3 == 0 {
                    st.commit().unwrap();
                }
                st.upsert(b.to_vec()).unwrap();
                if i % 4 == 0 {
                    st.upsert(b.to_vec()).unwrap();
                }
            }
            st.commit().unwrap();
            // And all of it once more (an import that ran two times).
            for b in spans.chunks(batch) {
                st.upsert(b.to_vec()).unwrap();
            }
            st.commit().unwrap();
        }
        same(&when, &with, &without);
        let c = counts(&with);
        eprintln!("{when}: {c:?}");
        assert!(c[1] > 100 && c[4] > 60, "{when}: {c:?}");
        assert_eq!(c[2], 0, "{when}: a PLAIN hour, {c:?}");
        with.close().unwrap();
        without.close().unwrap();
    }
}

/// What was seen is not kept in the store: after a reopen a text that was cut can come whole. That costs bytes, and no
/// answer changes.
#[test]
fn a_reopen_forgets_what_was_seen_and_changes_no_answer() {
    let mut r = Rng(4);
    let spans = runs(&mut r, 5, 12);
    let dirs = [Dir::new("forgets-on"), Dir::new("forgets-off")];
    for (round, b) in spans.chunks(9).enumerate() {
        let [with, without] = [0, 1].map(|i| open(&dirs[i].0, i == 0));
        for st in [&with, &without] {
            st.upsert(b.iter().map(|s| Span { output: String::new(), ..s.clone() })).unwrap();
            if round % 2 == 0 {
                st.commit().unwrap();
            }
            // The spans of the write before this one, from before the reopen.
            st.upsert(spans[(round * 9).saturating_sub(9)..round * 9].to_vec()).unwrap();
            st.upsert(b.to_vec()).unwrap();
            st.commit().unwrap();
        }
        same(&format!("round {round}"), &with, &without);
        with.close().unwrap();
        without.close().unwrap();
    }
}

/// The writer holds a fixed number of pieces for one hour of a trace (65,536; here 60). A text that does not repeat takes
/// none of them, so a long trace with many texts of its own still shares what repeats.
#[test]
fn a_text_of_its_own_takes_no_place_in_the_table() {
    let mut r = Rng(5);
    let dirs = [Dir::new("table-on"), Dir::new("table-off")];
    testing::TABLE_LIMIT.set(60);
    let with = open(&dirs[0].0, true);
    testing::TABLE_LIMIT.set(0);
    let without = open(&dirs[1].0, false);
    let chat = runs(&mut r, 1, 8);
    for (k, step) in chat.into_iter().enumerate() {
        let mut b: Vec<Span> = (0..40).map(|i| { let t = own(&mut r, 4000); span(0, &format!("own{k}-{i}"), k * 50 + i, &t, "") }).collect();
        b.push(step);
        with.write(b.clone()).unwrap();
        without.write(b).unwrap();
    }
    with.commit().unwrap();
    without.commit().unwrap();
    same("320 texts of their own", &with, &without);
    let (c, all) = (counts(&with), testing::piece_counts(&with));
    assert!(c[0] < 20 && c[1] > 20 && all[9] == 0, "{c:?} {all:?}");
}
