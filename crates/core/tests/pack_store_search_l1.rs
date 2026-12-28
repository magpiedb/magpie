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

/// Every record of the log of a store, as a log sink gets it.
#[derive(Default)]
struct Tape(std::sync::Mutex<Vec<(u64, Vec<u8>)>>);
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

/// The same delete at a REPLAY: an open applies the record of the delete again, on the writer thread
/// (`Writer::delete_traces`). Two logs: one with the outcome of the first run ("ran": the replay searches again),
/// and one that stops before the outcome (the open decides). The store with packs keeps what the control keeps.
#[test]
fn a_replayed_delete_with_not_around_a_text() {
    let word = Filter { text: Some(Text::Words("keep".into())), ..Default::default() };
    let what = DeleteTraces::Filter(TraceFilter { not: Some(Box::new(TraceFilter { any_span: vec![word], ..Default::default() })), ..Default::default() });
    let mut left: Vec<Vec<Vec<bool>>> = Vec::new();
    for packs in [true, false] {
        let tag = format!("replay-{packs}");
        let (first, tape) = (dir(&tag), std::sync::Arc::new(Tape::default()));
        let _ = std::fs::remove_dir_all(&first);
        let opts = Options { commit_interval: None, durability: Durability::Disk, ..Default::default() };
        let with_tape = Options { log_sink: Some(tape.clone()), ..opts.clone() };
        let st = Store::open(&first, with_tape.clone()).unwrap();
        for t in 0..4i64 {
            let mut s = Span::new(format!("t{t}"), "a", "agent", t * 10);
            s.input = if t < 3 { "please keep this run".into() } else { "nothing of note".into() };
            st.write(vec![s]).unwrap();
        }
        st.commit().unwrap();
        if packs {
            let done = testing::publish_packs(&st, &["t0".into(), "t1".into()], None).unwrap();
            assert_eq!(done.rows, 2);
        }
        st.close().unwrap();
        // The store as it is before the delete: two copies of its folder.
        let copies = [dir(&format!("{tag}-with-outcome")), dir(&format!("{tag}-no-outcome"))];
        for c in &copies {
            let _ = std::fs::remove_dir_all(c);
            copy_dir(&first, c);
        }
        let before = tape.0.lock().unwrap().len();
        let st = Store::open(&first, with_tape).unwrap();
        assert_eq!(st.delete_traces(&what).unwrap().traces_deleted, 1, "packs: {packs}: the delete of the first run");
        st.close().unwrap();
        // The records of the delete: the delete, then its outcome.
        let records: Vec<(u64, Vec<u8>)> = tape.0.lock().unwrap()[before..].to_vec();
        assert_eq!(records.len(), 2, "packs: {packs}: a delete and its outcome");
        let mut kept = Vec::new();
        for (c, n) in copies.iter().zip([2, 1]) {
            let wal = testing::live(c).join("wal");
            std::fs::create_dir_all(&wal).unwrap();
            for (seq, bytes) in &records[..n] {
                std::fs::write(wal.join(format!("{seq:020}.log")), bytes).unwrap();
            }
            let st = Store::open(c, opts.clone()).unwrap();
            if packs {
                assert_eq!(testing::pack_rule(&st).unwrap().packed, 2, "the copy has its packed spans");
            }
            kept.push((0..4).map(|t| st.get_span(&format!("t{t}"), "a").unwrap().is_some()).collect::<Vec<bool>>());
            st.close().unwrap();
            let _ = std::fs::remove_dir_all(c);
        }
        let _ = std::fs::remove_dir_all(&first);
        println!("a replayed delete, packs: {packs}: left with the outcome in the log {:?}, with no outcome {:?}", kept[0], kept[1]);
        left.push(kept);
    }
    assert_eq!(left[1], vec![vec![true, true, true, false]; 2], "the control deletes t3 alone, in both replays");
    assert_eq!(left[0], left[1], "the store with packs keeps what the control keeps");
}
