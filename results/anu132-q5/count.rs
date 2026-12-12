//! Put into a scratch copy of the crate by `count.py`, as a test module next to `list_reference.rs`: what a list costs
//! on a real store, the code of before (`old_find_traces`) and the code of now, in the same build and on the same
//! store. Counts and hashes only, never a string of the data.
use super::*;
use crate::Options;
use std::sync::atomic::Ordering::Relaxed;
use tantivy::meter::{self, N};

const NAMES: [&str; 8] = ["sstable blocks", "of them compressed", "entries walked to an ordinal", "strings by ordinal from a column", "column look-ups", "term look-ups", "strings by ordinal from the terms", "pool tasks"];

/// The counts of one call, and the number of 4 KiB pages of the dictionaries (columns and terms) that it touched.
fn one<T>(mut call: impl FnMut() -> T) -> (T, Vec<u64>, usize) {
    drop(call()); // the packed blocks of the postings are unpacked once and kept; the rest costs the same every time
    counted(call)
}

fn counted<T>(call: impl FnOnce() -> T) -> (T, Vec<u64>, usize) {
    N.iter().for_each(|n| n.store(0, Relaxed));
    meter::PAGES.lock().unwrap().clear();
    meter::ON.store(true, Relaxed);
    testing::LIST_WORK.set([0; 5]);
    let got = call();
    meter::ON.store(false, Relaxed);
    (got, N.iter().map(|n| n.load(Relaxed)).collect(), meter::PAGES.lock().unwrap().len())
}

/// CPU time of the whole process for one call, in microseconds: the median of 9 groups of 40 calls. A hint: other
/// programs ran on the machine.
fn cpu(mut call: impl FnMut()) -> f64 {
    let now = || {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) }, 0);
        t.tv_sec as f64 * 1e6 + t.tv_nsec as f64 / 1e3
    };
    let mut t: Vec<f64> = (0..9)
        .map(|_| {
            let from = now();
            (0..40).for_each(|_| call());
            (now() - from) / 40.0
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[4]
}

#[test]
fn count_on_a_store() {
    let dir = std::env::var("STORE").unwrap();
    let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("TRUTH").unwrap()).unwrap()).unwrap();
    let st = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
    let s = st.both().1;
    println!("store {} pieces {}: {} traces segments, {} documents of the traces index", std::env::var("NAME").unwrap(), std::env::var("PIECES").unwrap(), s.segment_readers().len(), s.num_docs());
    println!("counts: {NAMES:?}, then the 4 KiB pages of dictionaries touched; list work {:?}", testing::LIST_WORK_NAMES);

    // Every string of every field that has a column and terms, in both indexes: one ordinal, one string.
    let (mut strings, mut by_column) = (0u64, 0u64);
    let spans = st.both().0;
    for (s, names) in [(&spans, [f::SPAN_ID, f::TRACE_ID, f::USER_ID].as_slice()), (&s, &[f::TRACE_ID, f::TR_NAME, f::TR_USER, f::TR_SESSION, f::SS_ID])] {
        for seg in s.segment_readers() {
            for name in names {
                let Some(col) = seg.fast_fields().str(name).unwrap() else { continue };
                let terms = Strings::new(seg, name, col.clone(), true).unwrap().terms;
                let Some(terms) = terms else { by_column += 1; continue };
                let (mut a, mut b, mut buf) = (col.dictionary().stream().unwrap(), terms.terms().stream().unwrap(), vec![]);
                while a.advance() {
                    assert!(b.advance() && a.term_ord() == b.term_ord() && a.key() == b.key());
                    assert!(terms.terms().ord_to_term(a.term_ord(), &mut buf).unwrap() && buf == a.key());
                    strings += 1;
                }
                assert!(!b.advance());
            }
        }
    }
    println!("{strings} strings have the same ordinal in the column and in the terms; {by_column} columns with another number of strings");

    // The user of Q5, and users with fewer and more traces: by the number of their traces.
    let q5 = truth["params"]["Q5_USER"].as_str().unwrap().to_string();
    let mut by_user: std::collections::BTreeMap<Vec<u8>, u64> = Default::default();
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(st.fields.tr_user).unwrap();
        let mut t = inv.terms().stream().unwrap();
        while t.advance() {
            *by_user.entry(t.key().to_vec()).or_default() += u64::from(t.value().doc_freq);
        }
    }
    let mut users: Vec<(u64, String)> = by_user.into_iter().map(|(u, n)| (n, String::from_utf8(u).unwrap())).collect();
    users.sort();
    let mut ask: Vec<(String, String)> = vec![("the user of Q5".into(), q5)];
    for (what, at) in [("the user with the fewest traces", 0), ("the middle user", users.len() / 2), ("the user with the most traces", users.len() - 1)] {
        ask.push((what.into(), users[at].1.clone()));
    }
    for (what, user) in ask {
        let q = TraceQuery { filter: TraceFilter { user_id: Some(user), ..Default::default() }, limit: 50, ..Default::default() };
        let (old, n0, p0) = one(|| st.old_find_traces(&q).unwrap());
        println!("{what}: {} traces, of {} users; old full list {n0:?} pages {p0}", old.count, users.len());
        let (full, n1, p1) = one(|| st.find_traces(&q).unwrap());
        println!("  new full list {n1:?} pages {p1} list work {:?}", testing::LIST_WORK.get());
        let (ids, n2, p2) = one(|| st.find_trace_ids(&q).unwrap());
        println!("  new ids       {n2:?} pages {p2} list work {:?}", testing::LIST_WORK.get());
        assert!(full == old && ids.count == old.count && ids.next_cursor == old.next_cursor && ids.trace_ids.iter().eq(old.traces.iter().map(|t| &t.trace_id)));
        if what.ends_with("Q5") {
            let want: Vec<&str> = truth["q5_newest50"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
            assert_eq!(ids.trace_ids, want);
        }
        let c = [cpu(|| drop(st.old_find_traces(&q))), cpu(|| drop(st.find_traces(&q))), cpu(|| drop(st.find_trace_ids(&q)))];
        println!("  CPU hint, microseconds a call: old full {:.0}, new full {:.0}, new ids {:.0}", c[0], c[1], c[2]);
    }
    // With previews. The viewer asks for 300 characters; a summary keeps 200, so longer texts are read from the span
    // index. 200 and fewer come from the summary.
    for n in [300, 200] {
        let q = TraceQuery { filter: TraceFilter { user_id: Some(truth["params"]["Q5_USER"].as_str().unwrap().into()), ..Default::default() }, limit: 50, preview_chars: Some(n), ..Default::default() };
        assert!(st.find_traces(&q).unwrap() == st.old_find_traces(&q).unwrap());
        println!("the user of Q5 with previews of {n} characters, CPU hint, microseconds a call: old full {:.0}, new full {:.0}", cpu(|| drop(st.old_find_traces(&q))), cpu(|| drop(st.find_traces(&q))));
    }
    // The first call after the store was opened: also the blocks of the postings files that are read and checked for
    // the first time (they stay in memory after it, also after a commit).
    drop(s);
    let q = TraceQuery { filter: TraceFilter { user_id: Some(truth["params"]["Q5_USER"].as_str().unwrap().into()), ..Default::default() }, limit: 50, ..Default::default() };
    let first = |what: &str, call: &dyn Fn(&Store)| {
        let st = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
        let before = testing::packed_counts(&st);
        let ((), n, pages) = counted(|| call(&st));
        let after = testing::packed_counts(&st);
        println!("first call, {what}: {n:?} pages {pages}, packed blocks unpacked {}, read raw {}", after.unpacked - before.unpacked, after.raw_checked - before.raw_checked);
    };
    first("old full", &|st| drop(st.old_find_traces(&q).unwrap()));
    first("new full", &|st| drop(st.find_traces(&q).unwrap()));
    first("new ids", &|st| drop(st.find_trace_ids(&q).unwrap()));
    // The newest 50 traces of everybody: not a short list.
    let q = TraceQuery { limit: 50, ..Default::default() };
    let (_, n0, p0) = one(|| st.old_find_traces(&q).unwrap());
    let (_, n1, p1) = one(|| st.find_traces(&q).unwrap());
    println!("no filter: old full list {n0:?} pages {p0}\n  new full list {n1:?} pages {p1}");
    // Spans: the list of the newest 50 spans, where both ids of a row are in large dictionaries.
    let q = SearchQuery { limit: 50, ..Default::default() };
    let (a, n0, p0) = one(|| st.old_search_query(&q).unwrap());
    let (b, n1, p1) = one(|| st.search_query(&q).unwrap());
    assert!(a == b);
    println!("newest 50 spans ({} segments): old {n0:?} pages {p0}\n  new {n1:?} pages {p1}", spans.segment_readers().len());
    let c = [cpu(|| drop(st.old_search_query(&q))), cpu(|| drop(st.search_query(&q)))];
    println!("  CPU hint, microseconds a call: old {:.0}, new {:.0}", c[0], c[1]);
}

/// Where one thread stops being less work than the search threads: one term with `n` documents over 6 segments, in an
/// index of 400,000 documents. CPU time of the process, a hint. The documents of a user are spread over each segment.
#[test]
fn bound_of_a_short_list() {
    let dir = std::env::temp_dir().join(format!("magpie-bound-{}", std::process::id()));
    let st = Store::open(&dir, Options { commit_interval: None, durability: crate::Durability::None, ..Default::default() }).unwrap();
    let sizes = [64usize, 256, 1_024, 4_096, 16_384, 65_536];
    for seg in 0..6usize {
        let mut spans = vec![];
        for i in 0..66_000usize {
            let mut s = Span::new(format!("{:016x}", (seg * 66_000 + i).wrapping_mul(0x9E37_79B9_7F4A_7C15)), "s", "agent_run", (seg * 66_000 + i) as i64);
            let mut at = i * 40_507 % 66_000; // each user's traces lie all over the segment
            s.user_id = Some("rest".into());
            for n in sizes {
                if at < n / 6 + 1 && n < 65_536 || n == 65_536 && at < n / 6 {
                    s.user_id = Some(format!("u{n}"));
                    break;
                }
                at = at.saturating_sub(n / 6 + 1);
            }
            spans.push(s);
        }
        st.write(spans).unwrap();
        st.commit().unwrap();
    }
    let s = st.both().1;
    println!("bound: {} segments, {} documents", s.segment_readers().len(), s.num_docs());
    for n in sizes {
        let q = TraceQuery { filter: TraceFilter { user_id: Some(format!("u{n}")), ..Default::default() }, limit: 50, ..Default::default() };
        testing::SHORT_LIST.set(ShortList { docs: u32::MAX, ..ShortList::DEFAULT });
        let alone = cpu(|| drop(st.find_trace_ids(&q)));
        testing::SHORT_LIST.set(ShortList { docs: 0, ..ShortList::DEFAULT });
        let pool = cpu(|| drop(st.find_trace_ids(&q)));
        println!("  {} traces: one thread {alone:.0} us, search threads {pool:.0} us of CPU a call", st.find_trace_ids(&q).unwrap().count);
    }
    st.close().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
