//! Finding L1 of the review of gate 3 (ANU-157; `review/pack-gate3.md` on `claude/review-pack-gate3`): a delete with
//! `not` around a text deleted packed traces that it must keep. This is the reviewer's test
//! (`review/tests/review_pack_limits.rs`, `a_delete_with_not_around_a_text`), with the same stores and the same two
//! filters. The reviewer's test printed both answers; this one compares them.
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_store_search_l1`
//!
//! It FAILED on the code before gate 6b (docs/agent-pack-store-search.md, "The test of L1 was seen to fail").
#![cfg(feature = "test-next-format")]
use magpiedb::*;

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

fn dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("magpie-pack-l1-{}-{tag}", std::process::id()))
}

/// Four traces of one span. t0, t1 and t2 say `keep`, t3 does not. In the first store t0 and t1 are packed.
fn two(tag: &str) -> [Store; 2] {
    ["p", "c"].map(|n| {
        let d = dir(&format!("{tag}-{n}"));
        let _ = std::fs::remove_dir_all(&d);
        let st = Store::open(d, opts()).unwrap();
        for t in 0..4i64 {
            let mut s = Span::new(format!("t{t}"), "a", "agent", t * 10);
            s.input = if t < 3 { "please keep this run".into() } else { "nothing of note".into() };
            st.write(vec![s]).unwrap();
        }
        st.commit().unwrap();
        if n == "p" {
            testing::publish_packs(&st, &["t0".into(), "t1".into()], None).unwrap();
        }
        st
    })
}

/// "Delete every run that does NOT say `keep`": t3 alone, with packs and without.
#[test]
fn a_delete_with_not_around_a_text() {
    let word = || Filter { text: Some(Text::Words("keep".into())), ..Default::default() };
    for (tag, f) in [
        ("trace-not", TraceFilter { not: Some(Box::new(TraceFilter { any_span: vec![word()], ..Default::default() })), ..Default::default() }),
        ("span-not", TraceFilter { any_span: vec![Filter { not: Some(Box::new(word())), ..Default::default() }], ..Default::default() }),
    ] {
        let st = two(tag);
        let r: Vec<_> = st
            .iter()
            .map(|s| {
                let n = s.delete_traces(&DeleteTraces::Filter(f.clone())).map(|r| r.traces_deleted).map_err(|e| e.to_string());
                let left: Vec<bool> = (0..4).map(|t| s.get_span(&format!("t{t}"), "a").unwrap().is_some()).collect();
                (n, left)
            })
            .collect();
        println!("delete, {tag}: with packs {:?}, control {:?}", r[0], r[1]);
        assert_eq!(r[1], (Ok(1), vec![true, true, true, false]), "{tag}: the control deletes t3 alone");
        assert_eq!(r[0], r[1], "{tag}: the store with packs deletes what the control deletes");
        drop(st);
        for n in ["p", "c"] {
            let _ = std::fs::remove_dir_all(dir(&format!("{tag}-{n}")));
        }
    }
}
