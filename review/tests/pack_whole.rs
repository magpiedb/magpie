//! The review of the whole pack branch (review/pack-whole.md), question 3: one store goes the whole way of a user
//! (write, pack, search, replace, delete, purge, backup, open the copy, close and open, drop), next to a control with
//! no pack. Not a test of the crate: copy it to `crates/core/tests/pack_whole.rs` and run
//!
//! `cargo test --release -p magpiedb --features test-next-format --test pack_whole`
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

/// Counts and pages of text filters: the store with packs against the control.
fn texts(when: &str, p: &Pair, words: &[&str]) -> Vec<u64> {
    let mut counts = Vec::new();
    for st in [p.packed(), p.control()] {
        for w in words {
            for text in [Text::Words(w.to_string()), Text::Contains(w[2..w.len() - 2].to_string())] {
                let f = Filter { text: Some(text.clone()), ..Default::default() };
                let n = st.count(&f).unwrap_or_else(|e| panic!("{when}: count of {w}: {e}"));
                let page = st.search_query(&SearchQuery { filter: f.clone(), limit: 1000, ..Default::default() }).unwrap();
                assert_eq!(page.spans.len() as u64, n, "{when}: the page and the count of {w}");
                let traces = st.find_traces(&TraceQuery { any_span: vec![f.clone()], limit: 1000, ..Default::default() }).unwrap();
                let not = st.count(&Filter { not: Some(Box::new(f)), ..Default::default() }).unwrap();
                counts.extend([n, traces.traces.len() as u64, not]);
            }
        }
    }
    let (a, b) = counts.split_at(counts.len() / 2);
    assert_eq!(a, b, "{when}: text filters of {words:?}: packs and control");
    a.to_vec()
}

fn planted(trace: &str, word: &str, at: i64) -> Vec<Span> {
    (0..4)
        .map(|i| {
            let mut s = Span::new(trace, format!("{trace}-s{i:02}"), "model_generation", at + i);
            s.input = format!("the question number {i} holds {word} in the middle of its text");
            s.output = format!("an answer {i} with {word}");
            s
        })
        .collect()
}

#[test]
fn the_whole_way_of_a_user() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let when = |w: &str| format!("pieces {pieces}: {w}");
        let opts = Options { durability: Durability::Os, ..options(pieces) };
        let mut p = Pair::with("whole", opts, None, false);
        let mut rng = Rng(41);
        for (i, t) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            p.write(run(&mut rng, t, 6, i as i64 * HOUR), false);
        }
        let words = ["zebrafinchone", "zebrafinchtwo", "zebrafinchnew"];
        p.write(planted("secret1", words[0], 2 * HOUR), false);
        p.write(planted("secret2", words[1], 3 * HOUR), false);
        p.commit();
        // A reader that follows the writer, opened before any pack.
        let reader = Store::open(&p.dirs[0], Options { read_only: true, ..Default::default() }).unwrap();
        p.publish(&["a".to_string(), "secret1".into()]);
        p.publish(&["b".to_string(), "secret2".into(), "c".into()]);
        assert_eq!(testing::packs(p.packed()).len(), 2);
        p.same(&when("two packs"));
        assert_eq!(texts(&when("two packs"), &p, &words)[0], 4);

        // A packed span is replaced: the old text is found no more, the new one is.
        let mut again = p.model.spans[&("secret1".to_string(), "secret1-s01".to_string())][0].clone();
        again.input = format!("now it says {}", words[2]);
        again.output = String::new();
        p.write(vec![again], true);
        p.commit();
        p.same(&when("a packed span replaced"));
        let c = texts(&when("a packed span replaced"), &p, &words);
        assert_eq!((c[0], c[12]), (3, 1), "{c:?}");

        // A backup with the packs. Its copy opens and answers as the store.
        let to = p._dir.join("backup");
        p.packed().backup(&to).unwrap();
        let before: Vec<(String, String)> = reads(p.packed(), &p.model);
        {
            let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap();
            same_reads(&when("the backup"), &reads(&copy, &p.model), &before);
        }

        // Delete and purge: no file of the store has the words, the reader that follows still answers.
        p.delete("secret1");
        p.delete("secret2");
        p.commit();
        let report = p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
        let (places, looked) = found(&live, &words);
        assert!(places.is_empty(), "{}: after a purge that said Ok ({report:?}): {places:?}", when("purge"));
        assert!(looked.packs >= 1 && looked.pack_rows > 0, "{looked:?}");
        p.same(&when("after the purge"));
        assert!(texts(&when("after the purge"), &p, &words).iter().step_by(3).all(|n| *n == 0));
        reader.refresh().unwrap();
        same_reads(&when("the reader after the purge"), &reads(&reader, &p.model), &reads(p.control(), &p.model));
        // The copy of before still opens as a WRITER, and goes on alone: its packs are its own files.
        {
            let copy = Store::open(&to, p.opts[0].clone()).unwrap();
            copy.delete_trace("secret1").unwrap();
            copy.delete_trace("secret2").unwrap();
            copy.commit().unwrap();
            copy.purge_deleted().unwrap();
            copy.close().unwrap();
            let (places, _) = found(&to, &words);
            assert!(places.is_empty(), "{}: {places:?}", when("the purge of the copy"));
            let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap();
            same_reads(&when("the copy after its own purge"), &reads(&copy, &p.model), &reads(p.control(), &p.model));
        }
        p.same(&when("after the purge of the copy"));

        // Close and open; more writes; a pack of the rest; a drop of the oldest hour.
        p.reopen();
        p.same(&when("after the open"));
        p.write(run(&mut rng, "f", 5, 6 * HOUR), false);
        p.publish(&["d".to_string(), "e".into(), "f".into()]);
        p.same(&when("a third pack"));
        for st in p.stores.as_ref().unwrap() {
            st.drop_before(HOUR).unwrap();
        }
        p.model.spans.retain(|_, c| c.iter().any(|s| s.started_at >= HOUR));
        // (A run that goes over hours keeps its later spans: the model above is by span, as the drop is.)
        p.commit();
        let count = |st: &Store| st.count(&Filter::default()).unwrap();
        assert_eq!(count(p.packed()), count(p.control()), "{}", when("the drop"));
        reader.refresh().unwrap();
        assert_eq!(count(&reader), count(p.control()), "{}", when("the reader after the drop"));
        texts(&when("the end"), &p, &words);
        p.reopen();
        assert_eq!(count(p.packed()), count(p.control()), "{}", when("the last open"));
        let named: BTreeSet<String> = testing::packs(p.packed()).into_iter().map(|n| n.2.rsplit('/').next().unwrap().to_string()).collect();
        let files: BTreeSet<String> = std::fs::read_dir(magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(named, files, "{}", when("the files of packs/ and the packs of the commit"));
    }
}

/// A late span of a packed trace, then a delete by a text that only packed spans hold, a close with the log, a purge.
#[test]
fn a_delete_by_a_text_of_packed_spans() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let when = |w: &str| format!("pieces {pieces}: {w}");
        let opts = Options { durability: Durability::Os, ..options(pieces) };
        let mut p = Pair::with("whole-delete", opts, None, false);
        let mut rng = Rng(43);
        for (i, t) in ["a", "b", "c"].iter().enumerate() {
            p.write(run(&mut rng, t, 6, i as i64 * HOUR), false);
        }
        let words = ["zebrafinchone", "zebrafinchtwo", "zebrafinchlate"];
        p.write(planted("secret1", words[0], 2 * HOUR), false);
        p.write(planted("secret2", words[1], 3 * HOUR), false);
        p.publish(&["a".to_string(), "secret1".into(), "secret2".into(), "b".into()]);
        // A late span of a packed trace: live, next to its packed spans.
        let mut late = Span::new("secret2", "secret2-late", "tool_call", 3 * HOUR + 50);
        late.input = format!("a late span with {}", words[2]);
        p.write(vec![late], false);
        p.commit();
        p.same(&when("a late span"));
        let c = texts(&when("a late span"), &p, &words);
        assert_eq!((c[0], c[6], c[12]), (4, 4, 1), "{c:?}");

        // Delete every trace with a span that has the first word (packed) or the late word (live).
        let what = |w: &str| DeleteTraces::Filter(TraceFilter { any_span: vec![Filter { text: Some(Text::Words(w.to_string())), ..Default::default() }], ..Default::default() });
        let reports: Vec<_> = p.stores.as_ref().unwrap().iter().map(|st| st.delete_traces(&what(words[0])).unwrap()).collect();
        assert_eq!((reports[0].traces_deleted, reports[0].spans_deleted), (reports[1].traces_deleted, reports[1].spans_deleted), "{}", when("the delete by a packed text"));
        assert_eq!((reports[0].traces_deleted, reports[0].spans_deleted), (1, 4));
        let reports: Vec<_> = p.stores.as_ref().unwrap().iter().map(|st| st.delete_traces(&what(words[2])).unwrap()).collect();
        assert_eq!((reports[0].traces_deleted, reports[0].spans_deleted), (reports[1].traces_deleted, reports[1].spans_deleted), "{}", when("the delete by a late text"));
        assert_eq!((reports[0].traces_deleted, reports[0].spans_deleted), (1, 5));
        p.model.spans.retain(|k, _| !k.0.starts_with("secret"));
        // The stores close with what the log has, and open again.
        p.reopen();
        p.same(&when("after the deletes and the open"));
        assert!(texts(&when("after the deletes"), &p, &words).iter().step_by(3).all(|n| *n == 0));
        p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
        let (places, looked) = found(&live, &words);
        assert!(places.is_empty(), "{}: {places:?}", when("after the purge"));
        assert!(looked.packs >= 1, "{looked:?}");
        p.same(&when("after the purge"));
        // The log too: a purge promises the index files; what does the folder of the store hold as a whole?
        let (places, _) = found(&p.dirs[0], &words);
        println!("{}: the whole store folder after the purge: {places:?}", when("note"));
    }
}
