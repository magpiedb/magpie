//! B1 of the review of gates 4 and 4b (2026-12-03, `~/magpie-reviews/magpie-g4-review-b.md`): every buffer of the
//! direct path and of gate 4's matcher is reserved before it is made, on an ordinary segment that has a text with a
//! pointer and a text with none. The reviewer's case: a store written with pieces off, opened again with pieces on;
//! one commit has a chat (a pointer) and a long text of an old trace, written whole (`alpha beta ` 10,000 times: two
//! lists of positions of 40,000 bytes each).
//!
//! The rule is seen through the budgets: a budget with room for the candidates and the cursors but not for the
//! positions must stop the direct path (no room) and make the whole answer fall back to the scan, with the answer of
//! pieces off; and the answer list of the direct path stays counted while its scorer lives.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use magpiedb::testing::Narrow;
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-budget-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// The counts of a store since `before`.
fn since(st: &Store, before: [u64; testing::FAST_COUNT]) -> [u64; testing::FAST_COUNT] {
    let now = testing::fast_counts(st);
    std::array::from_fn(|i| now[i] - before[i])
}

const DIRECT: usize = 15;
const NO_ROOM: usize = 18;

#[test]
fn every_buffer_of_the_direct_path_and_the_matcher_is_reserved() -> Result<()> {
    let dirs = [dir("on"), dir("off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    // The seed of trace `plain`, written with pieces off in both stores.
    for d in &dirs {
        let st = Store::open(d, Options { pieces: false, ..opts.clone() })?;
        st.write(vec![sp("plain", "seed", 1_000, "a short seed", "")])?;
        st.commit()?;
        st.close()?;
    }
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts })?];
    let history = words("chat", 600);
    // `alpha beta` 10,000 times, each time with a word of its own: no piece repeats, so the text stays whole (since
    // gate 3d an old trace learns its pieces again, and a text of one repeated phrase points to its own pieces).
    let long: String = (0..10_000).map(|i| format!("alpha beta x{i} ")).collect();
    let batch = vec![
        sp("chat", "c0", 2_000, &history, "an answer"),
        sp("chat", "c1", 2_001, &format!("{history}more words"), "another answer"),
        sp("plain", "long", 2_002, &long, ""),
    ];
    for st in &stores {
        st.write(batch.clone())?;
        st.commit()?;
    }
    let [on, off] = &stores;
    let mut bad: Vec<String> = Vec::new();
    let pieces = testing::pieces_of(on)?;
    assert!(pieces.iter().any(|r| r.span_id == "c1" && r.texts[0].has_recipe), "the chat has a pointer");
    assert!(pieces.iter().any(|r| r.span_id == "long" && !r.texts[0].has_recipe), "the long text is whole");
    let keyed = Filter { trace_id: Some("plain".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() };
    let want = off.count(&keyed)?;
    assert_eq!(want, 1);
    // Warm, with the budgets of the code: the direct path answers.
    let before = testing::fast_counts(on);
    assert_eq!(on.count(&keyed)?, want);
    let n = since(on, before);
    assert!(n[DIRECT] > 0 && n[NO_ROOM] == 0, "warm: the direct path answers: {n:?}");

    // 1. The direct budget has room for the candidates and two cursors (2 x 4,096 bytes), not for the positions of a
    // word (40,000 bytes): the direct path must stop for no room, and the whole answer gives the answer.
    testing::direct_budget(on, 16 * 1024);
    let before = testing::fast_counts(on);
    let got = on.count(&keyed)?;
    let n = since(on, before);
    testing::direct_budget(on, 0);
    assert_eq!(got, want, "a direct budget of 16 KiB: the answer");
    if n[NO_ROOM] == 0 {
        bad.push(format!("a direct budget of 16 KiB: the positions (2 x 40,000 bytes) were read with no room for them: {n:?}"));
    }

    // 2. Gate 4's whole answer, with a search budget of 16 KiB: the matcher reads the same positions, so it must fall
    // back to the scan.
    let unkeyed = Filter { text: Some(Text::phrase("alpha beta")), ..Default::default() };
    testing::narrow(on, Narrow::Whole);
    testing::search_budget(on, 16 * 1024);
    let before = testing::fast_counts(on);
    let got = on.count(&unkeyed)?;
    let n = since(on, before);
    testing::search_budget(on, 0);
    testing::narrow(on, Narrow::Adaptive);
    assert_eq!(got, off.count(&unkeyed)?, "a search budget of 16 KiB: the answer");
    let fell_back: u64 = n[3..6].iter().sum();
    if fell_back == 0 {
        bad.push(format!("a search budget of 16 KiB: the matcher read 2 x 40,000 bytes of positions with no room for them: {n:?}"));
    }

    // 4. One word next to the key: the direct path opens cursors (4,096 bytes each) and reads no positions. A direct
    // budget of 1 KiB has room for the candidates, not for a cursor: it must stop for no room.
    let word = Filter { trace_id: Some("plain".into()), text: Some(Text::Words("alpha".into())), ..Default::default() };
    testing::direct_budget(on, 1024);
    let before = testing::fast_counts(on);
    let got = on.count(&word)?;
    let n = since(on, before);
    testing::direct_budget(on, 0);
    assert_eq!(got, off.count(&word)?, "a direct budget of 1 KiB, one word: the answer");
    if n[NO_ROOM] == 0 {
        bad.push(format!("a direct budget of 1 KiB, one word: a cursor (4,096 bytes) was opened with no room for it: {n:?}"));
    }

    // 5. The smallest budget that lets each path answer with no stop (found by halving) must cover the buffers that
    // the call surely holds at once: for the direct path the two cursors (2 x 4,096 bytes) and the positions of both
    // words in the long text (2 x 40,000 bytes); for gate 4's matcher the positions of both words. A buffer that is
    // not reserved shows as a smallest budget under that sum.
    let smallest = |set: &dyn Fn(usize), f: &Filter, fell: &dyn Fn([u64; testing::FAST_COUNT]) -> bool| -> Result<usize> {
        let (mut lo, mut hi) = (0usize, 4 << 20);
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            set(mid);
            let before = testing::fast_counts(on);
            let got = on.count(f)?;
            assert_eq!(got, off.count(f)?, "a budget of {mid}: the answer");
            if fell(since(on, before)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        set(0);
        Ok(hi)
    };
    let direct = smallest(
        &|b| {
            testing::direct_budget(on, b);
        },
        &keyed,
        &|n| n[NO_ROOM] > 0,
    )?;
    if direct < 2 * 4_096 + 2 * 40_000 {
        bad.push(format!("the direct path answered with a budget of {direct} bytes: its cursors and positions (88,192 bytes) were not all reserved"));
    }
    testing::narrow(on, Narrow::Whole);
    let whole = smallest(
        &|b| {
            testing::search_budget(on, b);
        },
        &unkeyed,
        &|n| n[3..6].iter().sum::<u64>() > 0,
    )?;
    testing::narrow(on, Narrow::Adaptive);
    if whole < 2 * 40_000 {
        bad.push(format!("gate 4's matcher answered with a search budget of {whole} bytes: its positions (80,000 bytes) were not all reserved"));
    }

    // 3. The answer list of the direct path is counted while its scorer lives (the hold is taken when the scorer of
    // a segment is made, before its answers are read).
    let hold = Arc::new(testing::Hold::default());
    testing::fast_hold(on, hold.clone());
    let st = Arc::new(stores);
    let (st2, f2) = (st.clone(), keyed.clone());
    let t = std::thread::spawn(move || st2[0].count(&f2).unwrap());
    let start = std::time::Instant::now();
    while !hold.waiting.load(Relaxed) {
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "the scorer of the direct path was never held");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let held = testing::state_used(&st[0]);
    hold.release.store(true, Relaxed);
    assert_eq!(t.join().unwrap(), want);
    let after = testing::state_used(&st[0]);
    if held < after + 64 {
        bad.push(format!("the answer list of the direct path (at least 16 numbers, 64 bytes) is not counted while its scorer lives: {held} bytes held, {after} after"));
    }
    let stores = Arc::try_unwrap(st).unwrap_or_else(|_| panic!("one owner"));
    for s in stores {
        s.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
    Ok(())
}

/// The texts of trace ids (a key that is not a trace id: the direct path reads the id of each candidate with a
/// pointer from the dictionary of `trace_id`) are reserved too: 50 traces of one user, each id 3,000 bytes long and
/// each with a pointer, so the direct path holds 50 texts of 3,000 bytes. The smallest direct budget with which it
/// answers with no stop must cover them (150,000 bytes).
#[test]
fn the_texts_of_trace_ids_are_reserved() -> Result<()> {
    let dirs = [dir("ids-on"), dir("ids-off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts })?];
    let history = words("hist", 600);
    let mut spans = Vec::new();
    for t in 0..50 {
        let trace = format!("{}{t:03}", "x".repeat(3_000));
        for (i, input) in [history.clone(), format!("{history}more words")].into_iter().enumerate() {
            let mut s = sp(&trace, &format!("c{i}"), 1_000 * t + i as i64, &input, "an answer");
            s.user_id = Some("u".into());
            spans.push(s);
        }
    }
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    let [on, off] = &stores;
    // A fuel that pays every step: the 50 owner maps of a call pass the fuel of the code, and this test is of room.
    testing::narrow_fuel(on, 1 << 40);
    let f = Filter { user_id: Some("u".into()), text: Some(Text::phrase("histw10 histw11 histw12")), ..Default::default() };
    assert_eq!(on.count(&f)?, off.count(&f)?, "warm");
    let before = testing::fast_counts(on);
    on.count(&f)?;
    let n = since(on, before);
    assert!(n[DIRECT] > 0 && n[22] >= 50, "the direct path tested 50 spans with a pointer by holds: {n:?}");
    let (mut lo, mut hi) = (0usize, 4 << 20);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        testing::direct_budget(on, mid);
        let before = testing::fast_counts(on);
        assert_eq!(on.count(&f)?, off.count(&f)?, "a budget of {mid}: the answer");
        if since(on, before)[NO_ROOM] > 0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    testing::direct_budget(on, 0);
    testing::narrow_fuel(on, 0);
    assert!(hi >= 50 * 3_000, "the direct path answered with a budget of {hi} bytes: its 50 texts of trace ids (150,000 bytes) were not all reserved");
    let [a, b] = stores;
    a.close()?;
    b.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
