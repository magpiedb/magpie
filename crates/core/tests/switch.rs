//! A store folder whose files another program replaces as a whole while a read-only store is open on it
//! (`magpie_s3::sync`, ANU-145; switch.rs). The two states of these tests are the hard case: the same write-log number,
//! the same `meta.json` of the spans, and a delete file with the same name and other bytes. (Two writers that start
//! from one commit and each delete one trace make them: D62.)

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use magpiedb::{internals, testing, Durability, Filter, Options, Sort, Span, Store, TraceQuery};

mod folder;
use folder::copy_dir;

const TRACES: usize = 40;

/// Held by a test that sets one of the waits of `testing`: they are of the whole process.
fn waits() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-switch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Options::default() }
}

/// The files of the state in `from`: (its name in the store folder, its bytes), with no log, record or lock.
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

/// Two stores that start from one commit: the first deletes trace `t1`, the second trace `t2`.
fn two_states(name: &str) -> (PathBuf, [Vec<(String, Vec<u8>)>; 2]) {
    let base = dir(&format!("{name}-base"));
    let st = Store::open(&base, opts()).unwrap();
    st.write((0..TRACES as i64).map(|i| Span::new(&format!("t{i}"), "r", "agent_run", 1_000 + i))).unwrap();
    st.close().unwrap();
    let states = ["t1", "t2"].map(|gone| {
        let d = dir(&format!("{name}-without-{gone}"));
        copy_dir(&base, &d);
        let st = Store::open(&d, opts()).unwrap();
        st.delete_trace(gone).unwrap();
        st.close().unwrap();
        let s = state(&d);
        std::fs::remove_dir_all(&d).unwrap();
        s
    });
    let of = |s: &[(String, Vec<u8>)], name: &str| s.iter().find(|f| f.0 == name).map(|f| f.1.clone());
    let del = states[0].iter().find(|f| f.0.ends_with(".del") && !f.0.contains('/')).expect("a delete file of the spans").0.clone();
    assert_eq!(of(&states[0], "meta.json"), of(&states[1], "meta.json"), "the test needs two states with one meta.json of the spans");
    assert_ne!(of(&states[0], &del), of(&states[1], &del), "the test needs two delete files with one name and other bytes");
    (base, states)
}

/// Puts `state` into the store folder `d`, as `magpie_s3::sync` does, with a pause before each file.
fn switch(d: &Path, state: &[(String, Vec<u8>)], pause: Duration) {
    switch_with(d, state, |_| pause);
}

/// The same, with the pause that `before` says before each file.
fn switch_with(d: &Path, state: &[(String, Vec<u8>)], mut before: impl FnMut(&str) -> Duration) {
    let _lock = internals::writer_lock(d).unwrap();
    let live = testing::live(d);
    internals::begin_switch(d).unwrap();
    for (name, bytes) in state {
        std::thread::sleep(before(name));
        let tmp = live.join(format!("{name}.new"));
        std::fs::write(&tmp, bytes).unwrap();
        std::fs::rename(&tmp, live.join(name)).unwrap();
    }
    internals::end_switch(d).unwrap();
}

/// The traces of the span index, and of the traces index. (The store takes a new state by itself too, at any moment: the
/// two questions are asked again when it did so between them.)
fn shown(st: &Store) -> [BTreeSet<String>; 2] {
    let of_spans = || st.search(&Filter::default(), Sort::Newest, 100).unwrap().into_iter().map(|s| s.trace_id).collect::<BTreeSet<_>>();
    loop {
        let spans = of_spans();
        let traces = st.find_traces(&TraceQuery { limit: 100, ..Default::default() }).unwrap().traces.into_iter().map(|t| t.trace_id).collect();
        if of_spans() == spans {
            return [spans, traces];
        }
    }
}

fn without(gone: &str) -> BTreeSet<String> {
    (0..TRACES).map(|i| format!("t{i}")).filter(|t| t != gone).collect()
}

/// An open reader takes the new state whole, also when only a delete file changed its bytes under its name. (With the
/// file maps that Tantivy keeps by name, the reader joined the old delete file with the new traces index.)
#[test]
fn a_reader_takes_the_new_state_whole() {
    let _waits = waits();
    let (d, states) = two_states("whole");
    switch(&d, &states[0], Default::default());
    let st = Store::open(&d, Options { read_only: true, ..opts() }).unwrap();
    assert_eq!(shown(&st), [without("t1"), without("t1")]);
    for (state, gone) in [(1, "t2"), (0, "t1"), (1, "t2")] {
        switch(&d, &states[state], Default::default());
        st.refresh().unwrap();
        assert_eq!(shown(&st), [without(gone), without(gone)], "after a switch to the state without {gone}");
    }
    // A wrong file that comes again under its name, with nothing else changed: both `meta.json` are the same.
    let del = |of: usize| states[of].iter().find(|f| f.0.ends_with(".del") && !f.0.contains('/')).unwrap().clone();
    let damaged: Vec<_> = states[1].iter().map(|f| if f.0 == del(1).0 { del(0) } else { f.clone() }).collect();
    switch(&d, &damaged, Default::default());
    st.refresh().unwrap();
    assert_eq!(shown(&st), [without("t1"), without("t2")], "the test needs a reader that shows the wrong file");
    switch(&d, &states[1], Default::default());
    st.refresh().unwrap();
    assert_eq!(shown(&st), [without("t2"), without("t2")], "after the file came again");
    // A switch that stopped in the middle: the reader keeps what it shows, and a new open is refused.
    testing::READ_WAIT_MS.store(200, Relaxed);
    internals::begin_switch(&d).unwrap();
    let live = testing::live(&d);
    let (name, bytes) = states[0].iter().find(|f| f.0 == "traces/meta.json").unwrap();
    std::fs::write(live.join(name), bytes).unwrap();
    let e = st.refresh().unwrap_err().to_string();
    assert!(e.contains("being replaced"), "{e}");
    assert_eq!(shown(&st), [without("t2"), without("t2")]);
    let e = Store::open(&d, Options { read_only: true, ..opts() }).err().unwrap().to_string();
    assert!(e.contains("did not finish"), "{e}");
    switch(&d, &states[0], Default::default());
    st.refresh().unwrap();
    assert_eq!(shown(&st), [without("t1"), without("t1")]);
    testing::READ_WAIT_MS.store(10_000, Relaxed);
    drop(st);
    std::fs::remove_dir_all(&d).unwrap();
}

/// 60 switches between the two states, with pauses in the middle, under a reader that refreshes all the time and under
/// new opens: each shows one of the two states, in both indexes. The readers wait a moment between the two `meta.json`
/// and the files, so many of them meet a whole switch there.
#[test]
fn no_reader_mixes_two_states() {
    let _waits = waits();
    let (d, states) = two_states("mix");
    switch(&d, &states[0], Default::default());
    let st = Store::open(&d, Options { read_only: true, ..opts() }).unwrap();
    let done = AtomicBool::new(false);
    testing::FOLLOW_PAUSE_MS.store(15, Relaxed);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for i in 1..=60 {
                switch(&d, &states[i % 2], Duration::from_micros(200 * (i as u64 % 7)));
                // A state that stays for a moment: a reader can open it.
                std::thread::sleep(Duration::from_millis(20 + 5 * (i as u64 % 11)));
            }
            done.store(true, Relaxed);
        });
        let whole = |st: &Store, what: &str| {
            let [spans, traces] = shown(st);
            assert!(spans == traces && (spans == without("t1") || spans == without("t2")), "{what}: the spans lack {:?}, the traces {:?}", diff(&spans), diff(&traces));
            usize::from(spans == without("t1"))
        };
        let (mut seen, mut opens) = ([0u32; 2], 0);
        while !done.load(Relaxed) {
            let _ = st.refresh();
            seen[whole(&st, "the open reader")] += 1;
            if let Ok(new) = Store::open(&d, Options { read_only: true, ..opts() }) {
                whole(&new, "a new reader");
                opens += 1;
            }
        }
        assert!(seen[0] > 5 && seen[1] > 5 && opens > 10, "the test looked at too little: {seen:?}, {opens} opens");
    });
    testing::FOLLOW_PAUSE_MS.store(0, Relaxed);
    drop(st);
    std::fs::remove_dir_all(&d).unwrap();
}

fn diff(shown: &BTreeSet<String>) -> Vec<String> {
    (0..TRACES).map(|i| format!("t{i}")).filter(|t| !shown.contains(t)).collect()
}

/// A switch starts after a reader looked at both `meta.json`, and it stands between the two indexes when the reader opens
/// the files: the reader must look again. For a new open, and for the refresh of an open store. (The test above meets
/// that moment by chance, and not every time.)
#[test]
fn a_switch_in_the_middle_of_an_open_is_seen() {
    let _waits = waits();
    let (d, states) = two_states("middle");
    let mut now = 1;
    let mut other = |in_the_middle: u64| {
        now = 1 - now;
        let mut pause = Duration::from_millis(in_the_middle);
        // The files of the traces index come first.
        switch_with(&d, &states[now], |name| if name.starts_with("traces/") { Duration::ZERO } else { std::mem::take(&mut pause) });
        without(["t1", "t2"][now])
    };
    other(0);
    let st = Store::open(&d, Options { read_only: true, ..opts() }).unwrap();
    testing::FOLLOW_PAUSE_MS.store(400, Relaxed);
    let mut met = 0;
    for round in 0..6 {
        std::thread::scope(|scope| {
            let reader = if round < 3 {
                scope.spawn(|| Store::open(&d, Options { read_only: true, ..opts() }).map(|st| shown(&st)))
            } else {
                other(0); // a refresh with no news opens nothing
                scope.spawn(|| st.refresh().map(|()| shown(&st)))
            };
            std::thread::sleep(Duration::from_millis(100));
            let last = other(700);
            let [spans, traces] = reader.join().unwrap().unwrap();
            assert!(spans == traces && (spans == without("t1") || spans == without("t2")), "round {round}: the spans lack {:?}, the traces {:?}", diff(&spans), diff(&traces));
            met += usize::from(spans == last);
        });
    }
    assert!(met >= 2, "only {met} readers of 6 ended after the switch: the test looked at too little");
    testing::FOLLOW_PAUSE_MS.store(0, Relaxed);
    drop(st);
    std::fs::remove_dir_all(&d).unwrap();
}

/// The parts that say if a store may be replaced: a write after a number, in a commit or only in the log.
#[test]
fn writes_after_a_number_are_found() {
    let d = dir("after");
    let st = Store::open(&d, opts()).unwrap();
    st.write(vec![Span::new("t1", "r", "agent_run", 1)]).unwrap();
    st.write(vec![Span::new("t2", "r", "agent_run", 2)]).unwrap();
    st.close().unwrap();
    assert!(internals::writes_after(&d, 1).unwrap() && !internals::writes_after(&d, 2).unwrap());
    // A write that only the log has: the files of a store whose process stopped.
    let st = Store::open(&d, opts()).unwrap();
    st.write(vec![Span::new("t3", "r", "agent_run", 3)]).unwrap();
    let copy = dir("after-copy");
    copy_dir(&d, &copy);
    st.close().unwrap();
    assert!(internals::writes_after(&copy, 2).unwrap() && !internals::writes_after(&copy, 3).unwrap());
    std::fs::write(testing::live(&copy).join("wal").join("DAMAGED"), "a test").unwrap();
    assert!(internals::writes_after(&copy, 3).is_err(), "a damaged log: nobody can say");
    for d in [d, copy] {
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// What the check of one file finds: a file that was cut, one whose end was never written, wrong bytes in the middle.
#[test]
fn a_file_is_checked_by_its_end_or_whole() {
    let d = dir("files");
    let st = Store::open(&d, opts()).unwrap();
    st.write((0..500).map(|i| Span { input: format!("word{i} and {} more", i * 7), ..Span::new(&format!("t{i}"), "r", "agent_run", i) })).unwrap();
    st.close().unwrap();
    let live = testing::live(&d);
    let mut kinds = BTreeSet::new();
    for e in std::fs::read_dir(&live).unwrap().flatten() {
        let name = e.file_name().into_string().unwrap();
        let stem = name.split('.').next().unwrap();
        if stem.len() != 32 {
            continue;
        }
        let (p, good) = (e.path(), std::fs::read(e.path()).unwrap());
        assert!(internals::file_ok(&p, false) && internals::file_ok(&p, true), "{name}");
        let mut zeros = good.clone();
        let half = good.len() / 2;
        zeros[half..].fill(0);
        let mut wrong = good.clone();
        wrong[half] ^= 1;
        for (what, bytes, by_end) in [("cut", &good[..good.len() - 1], false), ("zeros at its end", &zeros, false), ("one wrong bit in the middle", &wrong, good.len() > 2_000)] {
            std::fs::write(&p, bytes).unwrap();
            assert!(!internals::file_ok(&p, true), "{name}: {what}: the whole check did not see it");
            if !by_end {
                // (A small file can be all end: the bit can be in its footer or its last block.)
                assert!(what.starts_with("one") || !internals::file_ok(&p, false), "{name}: {what}: the check of the end did not see it");
            }
        }
        std::fs::write(&p, good).unwrap();
        kinds.insert(name.rsplit('.').next().unwrap().to_string());
    }
    assert!(kinds.len() >= 5, "only these kinds of files: {kinds:?}");
    assert!(!internals::file_ok(&live.join("no-such-file.term"), false));
    std::fs::remove_dir_all(&d).unwrap();
}
