//! B2 of the review of gates 4 and 4b (2026-12-03, `~/magpie-reviews/magpie-g4-review-b.md`): the request counts of
//! a call (the direct count of 4 MiB, the search count of 16 MiB) are shared by its workers; an admission must read
//! and change a count in one step, or two workers that read it at the same moment both pass its limit.
//!
//! `testing::admission` holds the first two admissions to the direct count of a call between the read of the count
//! and its change, until both are there: a deterministic race. The count must never pass its limit.

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-admission-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// A chat: each call sends the whole history and a new message, and answers.
fn chat(trace: &str, at: i64, calls: std::ops::Range<usize>, size: usize) -> Vec<Span> {
    let mut history = String::new();
    let mut out = Vec::new();
    for i in 0..calls.end {
        let input = format!("{history}{}", words(&format!("{trace}q{i}"), size));
        let answer = words(&format!("{trace}a{i}"), size);
        history = format!("{input}{answer}");
        if calls.contains(&i) {
            let mut s = Span::new(trace, &format!("c{i:02}"), "model_generation", at + i as i64);
            (s.input, s.output, s.ended_at) = (input, answer, Some(at + i as i64 + 1));
            s.session_id = Some("session".into());
            out.push(s);
        }
    }
    out
}

#[test]
fn two_workers_never_pass_the_direct_count() -> Result<()> {
    let dirs = [dir("on"), dir("off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts })?];
    // Two commits of one chat: two span segments, the second with pointers to the first.
    for calls in [0..3, 3..6] {
        for st in &stores {
            st.write(chat("t1", 1_000, calls.clone(), 300))?;
            st.commit()?;
        }
    }
    let [on, off] = &stores;
    assert_eq!(on.segments()?.iter().filter(|s| s.index == "spans").count(), 2, "two span segments");
    let f = Filter { session_id: Some("session".into()), text: Some(Text::phrase("t1q1w5 t1q1w6 t1q1w7")), ..Default::default() };
    let want = off.count(&f)?;
    assert_eq!(testing::count_on_threads(on, &f, 2)?, want, "warm");
    // The first admission of each worker to the direct count is its list of keys (reserved before it is made, B1
    // of the re-review of 2026-12-03): room for 16 keys, 768 bytes. Each fits in 1,000 bytes alone; both together
    // do not. (The table of term infos of gate 4c, 384 bytes, comes after it: a worker then stops for room, and the
    // whole answer answers.)
    testing::direct_budget(on, 1_000);
    let probe = testing::admission(on, 0, 2);
    let got = testing::count_on_threads(on, &f, 2)?;
    testing::admission_off(on);
    testing::direct_budget(on, 0);
    assert!(probe.met(), "the two workers did not admit at the same moment: the test proves nothing");
    assert!(probe.peak() <= 1_000, "the direct count of the call reached {} bytes, over its limit of 1,000", probe.peak());
    assert_eq!(got, want, "the answer");
    let [a, b] = stores;
    a.close()?;
    b.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
