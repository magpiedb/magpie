//! A read-only store that stays open over a SWITCH of its folder (switch.rs, ANU-145), with packs: what the searches
//! keep of the segments of a store (`Set::kept`, by segment id and delete number) must not go on over the switch.
//! From the review of the whole pack branch, M1 (D-pack-fixw-1).
//!
//! The two states are the hard case of tests/switch.rs (D62): two writers start from one commit, the first deletes
//! trace `t0`, the second trace `t9`. The segment has the same id and the same delete number in both.
//!
//! What is kept of a segment is the FIRST and the LAST live document of each pack (`ask::SegPack`), so the two deleted
//! traces are the first and the last of the pack: a table of the other state then leaves live documents out.
//!
//! `cargo test --release -p magpiedb --features test-next-format --test pack_switch`

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use magpiedb::{internals, testing, Durability, Filter, Options, SearchQuery, Span, Store, Text};

mod folder;
use folder::copy_dir;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-pack-switch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Options::default() }
}

/// The files of the two indexes of a state (the packs are the same files in both states).
fn state(from: &Path) -> Vec<(String, Vec<u8>)> {
    let live = testing::live(from);
    let mut out = Vec::new();
    for sub in ["traces/", ""] {
        for e in std::fs::read_dir(live.join(sub)).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            if e.file_type().unwrap().is_file() && !name.starts_with('.') && name != "store.json" && name != "meta.json" {
                out.push((format!("{sub}{name}"), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    for meta in ["traces/meta.json", "meta.json"] {
        out.push((meta.into(), std::fs::read(live.join(meta)).unwrap()));
    }
    out
}

fn switch(d: &Path, state: &[(String, Vec<u8>)]) {
    let _lock = internals::writer_lock(d).unwrap();
    let live = testing::live(d);
    internals::begin_switch(d).unwrap();
    for (name, bytes) in state {
        let tmp = live.join(format!("{name}.new"));
        std::fs::write(&tmp, bytes).unwrap();
        std::fs::rename(&tmp, live.join(name)).unwrap();
    }
    internals::end_switch(d).unwrap();
}

fn answer(st: &Store, word: &Filter) -> (u64, BTreeSet<String>) {
    let q = SearchQuery { filter: word.clone(), limit: 100, ..Default::default() };
    (st.count(word).unwrap(), st.search_query(&q).unwrap().spans.into_iter().map(|s| s.trace_id).collect())
}

#[test]
fn a_reader_over_a_switch_answers_from_the_packs_of_the_new_state() {
    if !testing::NEXT_FORMAT {
        println!("NOT RUN: this build makes no packs");
        return;
    }
    let word = Filter { text: Some(Text::words("made-up common")), ..Default::default() };
    let base = dir("base");
    let st = Store::open(&base, opts()).unwrap();
    let all: Vec<String> = (0..10).map(|i| format!("t{i}")).collect();
    for t in &all {
        let spans: Vec<Span> = (0..3)
            .map(|i| {
                let mut s = Span::new(t, format!("{t}{i}"), "tool_call", 1_000 + i);
                s.input = format!("a made-up common text {t} {i} {}", "word ".repeat(100));
                s
            })
            .collect();
        st.write(spans).unwrap();
    }
    st.commit().unwrap();
    let packs = st.pack_for_a_test(&all).unwrap();
    assert_eq!(packs.len(), 1, "the test needs one pack with both traces: {packs:?}");
    assert_eq!(answer(&st, &word).0, 30);
    st.close().unwrap();
    // Two writers from that commit: one deletes t0, the other t9.
    let dirs = ["t0", "t9"].map(|gone| {
        let d = dir(&format!("without-{gone}"));
        copy_dir(&base, &d);
        let st = Store::open(&d, opts()).unwrap();
        st.delete_trace(gone).unwrap();
        st.close().unwrap();
        d
    });
    let states = [state(&dirs[0]), state(&dirs[1])];
    let of = |s: &[(String, Vec<u8>)], name: &str| s.iter().find(|f| f.0 == name).map(|f| f.1.clone());
    let dels: Vec<&String> = states[0].iter().map(|f| &f.0).filter(|n| n.ends_with(".del") && !n.contains('/')).collect();
    println!("delete files of the spans in the state without t0: {dels:?}");
    for st in &states {
        let m = String::from_utf8(of(st, "meta.json").unwrap()).unwrap();
        println!("segments of the spans: {}", m.split("\"schema\"").next().unwrap().replace('\n', " ").split_whitespace().collect::<Vec<_>>().join(" "));
    }
    assert_eq!(of(&states[0], "meta.json"), of(&states[1], "meta.json"), "the test needs two states with one meta.json of the spans (one segment id, one delete number)");
    assert!(!dels.is_empty() && dels.iter().all(|d| of(&states[0], d) != of(&states[1], d)), "the test needs delete files with one name and other bytes");
    let only = |gone: &str| (27u64, all.iter().filter(|t| *t != gone).cloned().collect::<BTreeSet<String>>());
    // The folder of the reader starts as the state without t0.
    let d = dir("reader");
    copy_dir(&dirs[0], &d);
    let reader = Store::open(&d, Options { read_only: true, ..opts() }).unwrap();
    assert_eq!(answer(&reader, &word), only("t0"), "the state without t0");
    println!("before the first switch: kept segments, segments = {:?}", testing::pack_kept_segments(&reader));
    for (i, left) in [(1, "t9"), (0, "t0"), (1, "t9")] {
        switch(&d, &states[i]);
        reader.refresh().unwrap();
        // A fact search reads the columns of the segment: it has the new state (tests/switch.rs).
        let shown: BTreeSet<String> = reader.search(&Filter::default(), magpiedb::Sort::Newest, 100).unwrap().into_iter().map(|s| s.trace_id).collect();
        assert_eq!(shown, only(left).1, "the reader shows the new state");
        println!("after the switch, before the text search: kept segments, segments = {:?}", testing::pack_kept_segments(&reader));
        let fresh = Store::open(&d, Options { read_only: true, ..opts() }).unwrap();
        assert_eq!(answer(&fresh, &word), only(left), "a new open of the switched folder");
        assert_eq!(answer(&reader, &word), only(left), "the reader that was open over the switch: a text search in the packs");
    }
}
