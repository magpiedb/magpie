//! The fourth integration of the packs (review/pack-int4.md; ANU-157): the joints of the purge of main (D763), the
//! packs (gates 3 to 8), the copies of a store (gate 9a) and the lists (gate 7). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_int4`
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan, PackWhich};
use magpiedb::upgrade::{rebuild_same, undo};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

/// One test at a time: the account, the switches of an upgrade and the shape of the packs are of the whole process.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    testing::PACK_THREAD[3].store(1, Relaxed);
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

/// The files of a store folder that no commit names: segment files of both indexes, and every name in `packs/`.
fn unnamed(live: &Path, named: &[String]) -> Vec<String> {
    let mut left = Vec::new();
    for folder in [live.to_path_buf(), live.join("traces")] {
        let meta = std::fs::read_to_string(folder.join("meta.json")).unwrap().replace('-', "");
        for e in std::fs::read_dir(&folder).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.split('.').next().unwrap().to_string();
            if stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && !meta.contains(&stem) {
                left.push(folder.join(name).to_string_lossy().to_string());
            }
        }
    }
    for e in std::fs::read_dir(live.join("packs")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !named.contains(&name) {
            left.push(format!("packs/{name}"));
        }
    }
    left
}

/// The removed files under `dir` that this process still has open or mapped (Linux; else none).
fn held_after_removal(dir: &Path) -> Vec<String> {
    let dir = dir.to_string_lossy().to_string();
    let gone = |line: &str| line.contains(&dir) && line.ends_with("(deleted)");
    let mut held: Vec<String> = std::fs::read_to_string("/proc/self/maps").unwrap_or_default().lines().filter(|l| gone(l)).map(|l| l[l.find('/').unwrap()..].to_string()).collect();
    for fd in std::fs::read_dir("/proc/self/fd").into_iter().flatten().flatten() {
        held.extend(std::fs::read_link(fd.path()).ok().map(|to| to.to_string_lossy().to_string()).filter(|to| gone(to)));
    }
    held
}

/// STAGE 1. The end of a purge of main (it waits for a merge that lost) and the purge of the packs in one call. The
/// race of `tests/purge_leaves.rs`, with packs: the moment `purge_deleted` returns, with the store open, the folder
/// has no file that no commit names, this process holds no removed file, and no file has a purged word, whether it
/// was in a row of a pack, in a live span, or in a span that a publish had just swapped.
/// The wait must happen: a store whose spans are all in the pack has it in one purge of ten on a busy machine, one with
/// live spans next to the pack never had it. So half of the stores are of each kind, and more rounds run until three
/// purges waited (100 rounds at the most).
/// `PACK_INT4_PURGES=n`: the least rounds for each of 8 threads (default 20).
#[test]
fn a_purge_with_packs_leaves_no_old_file_and_no_purged_text_at_once() {
    let _one = alone();
    let rounds: u64 = std::env::var("PACK_INT4_PURGES").map_or(20, |n| n.parse().unwrap());
    let waited_before = testing::PURGE_WAITED.load(Relaxed);
    let waited = || testing::PURGE_WAITED.load(Relaxed) - waited_before;
    let first = std::sync::Mutex::new(None);
    let (bad, all, again, looked_at) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            let (bad, all, again, looked_at, first) = (&bad, &all, &again, &looked_at, &first);
            scope.spawn(move || {
                for r in 0..100u64.max(rounds) {
                    if r >= rounds && waited() >= 3 {
                        break;
                    }
                    let live_too = r % 2 == 1;
                    let dir = Dir::new(&format!("int4-leaves-{t}-{r}"));
                    let root = dir.join("store");
                    let st = Store::open(&root, options(r % 8 < 4)).unwrap();
                    let write = |tag: &str, word: &str| {
                        let spans: Vec<Span> = (0..40i64)
                            .map(|i| {
                                let secret = if i % 8 < 4 { word } else { "nothing" };
                                let mut s = Span::new(format!("{tag}{}", i % 8), format!("s{i}"), "tool_call", i * 1000);
                                s.input = format!("a made-up input {i} with {secret} {}", "word ".repeat(200));
                                s.output = format!("a made-up output {i} {secret}");
                                s
                            })
                            .collect();
                        st.write(spans).unwrap();
                    };
                    write("p", PLANTED[0]);
                    st.commit().unwrap();
                    assert!(matches!(testing::pack_now(&st, &plan(), None).unwrap(), PackOutcome::Done(_)));
                    // Live spans next to the pack, in half of the stores not committed yet: the merge rule wants
                    // their segment at the commit of the purge.
                    if live_too {
                        write("l", PLANTED[1]);
                        if r % 4 == 1 {
                            st.commit().unwrap();
                        }
                    }
                    for k in 0..4 {
                        st.delete_trace(&format!("p{k}")).unwrap();
                        if live_too {
                            st.delete_trace(&format!("l{k}")).unwrap();
                        }
                    }
                    let report = st.purge_deleted().unwrap();
                    // At once.
                    let named: Vec<String> = testing::packs(&st).into_iter().map(|n| n.2).collect();
                    let live = magpiedb::internals::live_folder(&root).unwrap();
                    let mut left = unnamed(&live, &named);
                    left.extend(held_after_removal(&root).into_iter().map(|f| format!("held open: {f}")));
                    let (places, looked) = found(&root, &[PLANTED[0], PLANTED[1]]);
                    left.extend(places);
                    assert_eq!((report.segments_with_deleted, report.packs_made_again, report.pack_rows_emptied), (0, 1, 20), "{report:?}");
                    assert_eq!((named.len(), looked.packs), (1, 1));
                    again.fetch_add(report.packs_made_again, Relaxed);
                    looked_at.fetch_add(looked.files as u64, Relaxed);
                    all.fetch_add(1, Relaxed);
                    if !left.is_empty() {
                        bad.fetch_add(1, Relaxed);
                        first.lock().unwrap().get_or_insert(left);
                    }
                    assert_eq!(st.count(&Filter::default()).unwrap(), if live_too { 40 } else { 20 });
                    testing::pack_rule(&st).unwrap();
                }
            });
        }
    });
    let waited = waited();
    println!("PURGES WITH PACKS: {bad:?} of {all:?} left something; {waited} waited for a merge that lost; {again:?} packs made again, {looked_at:?} files read: {:?}", first.lock().unwrap());
    assert_eq!(bad.into_inner(), 0, "{:?}", first.into_inner().unwrap());
    assert!(waited > 0, "no purge had to wait for a merge that lost: the test says nothing about that wait");
}

// ---------- stage 3 (a): everything at once ----------

/// What a store answers, as text: its whole export, and questions that packs answer by their lists. Two stores with
/// the same answers here have the same spans with the same texts, and find them.
#[derive(PartialEq, Eq, Clone)]
struct Answers {
    export: String,
    found: Vec<String>,
}

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}

fn not(f: Filter) -> Filter {
    Filter { not: Some(Box::new(f)), ..Default::default() }
}

fn filters() -> Vec<Filter> {
    vec![
        word(PLANTED[0]),
        word("again"),
        not(word(PLANTED[1])),
        Filter { text: Some(Text::Phrase("made-up answer".into())), ..Default::default() },
        Filter { kind: Some("tool_call".into()), ..word("answer") },
        Filter { from: Some(HOUR), to: Some(3 * HOUR), ..word("rules") },
    ]
}

/// One question: its count, every page of its list with previews, and the traces that have it.
fn ask(st: &Store, f: &Filter) -> String {
    let mut out = format!("{}", st.count(f).unwrap());
    let mut cursor = None;
    loop {
        let page = st.search_query(&SearchQuery { filter: f.clone(), limit: 40, cursor: cursor.take(), preview_chars: Some(30), ..Default::default() }).unwrap();
        out.push_str(&format!("{:?}", page.spans));
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    out
}

fn answers(st: &Store) -> Answers {
    Answers { export: lines(st.export(&ExportQuery::default()).unwrap()), found: filters().iter().map(|f| ask(st, f)).collect() }
}

/// A run with a word in its first input, which every later step sends again.
fn told(trace: &str, at: i64, secret: &str, steps: i64) -> Vec<Span> {
    let mut history = format!("the rules of {trace} with {secret} in them. {}", "filler words of a chat ".repeat(8));
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("{trace}-s{i:02}"), if i % 3 == 2 { "tool_call" } else { "model_generation" }, at + i * 1000);
            s.ended_at = Some(s.started_at + 5);
            s.session_id = Some("s1".into());
            s.output = format!("made-up answer {i} of {trace}. ");
            s.input = history.clone();
            history.push_str(&s.output);
            s
        })
        .collect()
}

/// What the stores hold: the words of `PLANTED` in each live trace, and the answers of the control after each change.
#[derive(Default)]
struct World {
    live: BTreeMap<String, &'static str>,
    states: Vec<Answers>,
}

/// STAGE 3 (a). At the same time, with a memory account that has room for about one pack:
///
/// - a writer: new runs, replaced packed spans, late spans, deletes, each committed in both stores;
/// - publishes of packs, rounds of packs made again; and purges, each with a look into every file when it returns;
/// - backups by the store and on the folder. Each copy is ONE state of the control, not older than the backup, and
///   opens for writing; one in three is upgraded in place, undone, and read again;
/// - an upgrade in place and its undo of a second store with packs, one in two with the rows of its packs read;
/// - two readers: every page of a question of the store with packs is the one of the control. One reader more that
///   never waits for the writer asks for runs that nobody changes.
#[test]
fn everything_at_once_against_a_control_with_no_packs() {
    let _one = alone();
    let was = testing::set_pack_memory(700 << 10, 600 << 10);
    let steps: usize = std::env::var("PACK_INT4_STEPS").map_or(50, |n| n.parse().unwrap());
    // [publishes, packs made again or let go, purges, packs of purges, copies, copies with packs, copies upgraded,
    // questions, questions of the reader that does not wait, upgrades of the second store]
    let did: [AtomicU64; 10] = Default::default();
    let add = |i: usize, n: u64| did[i].fetch_add(n, Relaxed);
    for pieces in [true, false] {
        let dir = Dir::new(&format!("int4-all-{pieces}"));
        let opts = options(pieces);
        let root = dir.join("packed");
        let (st, control) = (Store::open(&root, opts.clone()).unwrap(), Store::open(dir.join("control"), opts.clone()).unwrap());
        let world = RwLock::new(World::default());
        // Every change goes into both stores and is committed under the lock; its state is kept.
        let change = |w: &mut World, f: &dyn Fn(&Store)| {
            for s in [&st, &control] {
                f(s);
                s.commit().unwrap();
            }
            w.states.push(answers(&control));
        };
        for k in 0..6i64 {
            let spans = told(&format!("fixed{k}"), k * HOUR / 2, "nothing", 6);
            change(&mut world.write().unwrap(), &|s| drop(s.write(spans.clone()).unwrap()));
        }
        assert!(matches!(testing::pack_now(&st, &plan(), None).unwrap(), PackOutcome::Done(_)));
        let done = AtomicBool::new(false);
        let (st, control, world, change, add, done) = (&st, &control, &world, &change, &add, &done);
        // A thread that fails ends the others too.
        struct Ends<'a>(&'a AtomicBool);
        impl Drop for Ends<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.store(true, Relaxed);
                }
            }
        }
        std::thread::scope(|scope| {
            // The writer.
            scope.spawn(move || {
                let _end = Ends(done);
                let mut rng = Rng(400 + u64::from(pieces));
                for i in 0..steps {
                    let mut w = world.write().unwrap();
                    let names: Vec<String> = w.live.keys().cloned().collect();
                    let pick = |rng: &mut Rng| names[rng.below(names.len())].clone();
                    match rng.below(8) {
                        k if k < 4 || names.len() < 5 => {
                            let (trace, secret) = (format!("run{i:03}"), PLANTED[rng.below(PLANTED.len())]);
                            let spans = told(&trace, rng.below(5) as i64 * HOUR + i as i64 * 10, secret, 2 + rng.below(6) as i64);
                            w.live.insert(trace, secret);
                            change(&mut w, &|s| drop(s.write(spans.clone()).unwrap()));
                        }
                        4 => {
                            // A span replaced: its text has no planted word.
                            let mut span = control.get_trace(&pick(&mut rng)).unwrap().swap_remove(0);
                            span.output = format!("written again in step {i}");
                            change(&mut w, &|s| drop(s.upsert(vec![span.clone()]).unwrap()));
                        }
                        5 => {
                            let mut span = control.get_trace(&pick(&mut rng)).unwrap().swap_remove(0);
                            (span.span_id, span.started_at) = (format!("late{i}"), span.started_at + 77);
                            span.ended_at = Some(span.started_at + 3);
                            (span.input, span.output) = ("a late input of the rules".into(), "a late answer".into());
                            change(&mut w, &|s| drop(s.write(vec![span.clone()]).unwrap()));
                        }
                        _ => {
                            let gone = pick(&mut rng);
                            w.live.remove(&gone);
                            change(&mut w, &|s| drop(s.delete_trace(&gone).unwrap()));
                        }
                    }
                    drop(w);
                    std::thread::sleep(Duration::from_millis(rng.below(60) as u64));
                }
                done.store(true, Relaxed);
            });
            // Publishes, and packs made again.
            scope.spawn(move || {
                let _end = Ends(done);
                for k in 0.. {
                    match testing::pack_now(st, &plan(), None).unwrap() {
                        PackOutcome::Done(_) => drop(add(0, 1)),
                        PackOutcome::Failed(why) => panic!("a pack job failed: {why}"),
                        _ => {}
                    }
                    // (Mostly by the rule of the background, so that the purges find dead rows too.)
                    if k % 2 == 1 {
                        let again = testing::pack_again(st, if k % 16 != 15 { PackWhich::Rule } else { PackWhich::EveryDead }, Some(small_shape())).unwrap();
                        add(1, (again.again.len() + again.let_go.len()) as u64);
                    }
                    if done.load(Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            });
            // Purges. No write runs next to the look, so every planted word that no live run has must be gone.
            let root = &root;
            scope.spawn(move || {
                let _end = Ends(done);
                while !done.load(Relaxed) {
                    let w = world.read().unwrap();
                    let report = st.purge_deleted().unwrap();
                    assert_eq!(report.segments_with_deleted, 0, "{report:?}");
                    add(2, 1);
                    add(3, report.packs_made_again + report.packs_removed);
                    let live: BTreeSet<&str> = w.live.values().copied().collect();
                    let gone: Vec<&str> = PLANTED.iter().copied().filter(|p| !live.contains(p)).collect();
                    let (places, looked) = look_into(root, &gone, false);
                    assert!(places.is_empty(), "pieces {pieces}: a purged text is in a file when the purge has returned: {places:#?}");
                    assert!(looked.packs > 0, "{looked:?}");
                    drop(w);
                    std::thread::sleep(Duration::from_millis(120));
                }
            });
            // Backups.
            let (dir, opts) = (&dir, &opts);
            scope.spawn(move || {
                let _end = Ends(done);
                for k in 0.. {
                    let last = done.load(Relaxed);
                    let to = dir.join(&format!("copy{k}"));
                    let from = world.read().unwrap().states.len() - 1;
                    if k % 2 == 0 { st.backup(&to) } else { magpiedb::backup(root, &to) }.unwrap_or_else(|e| panic!("backup {k}: {e}"));
                    let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap_or_else(|e| panic!("copy {k} does not open: {e}"));
                    let got = answers(&copy);
                    let same = |got: &Answers, what: &str| {
                        // (The writer may be between the commit of the packed store and its state: the lock waits for it.)
                        let w = world.read().unwrap();
                        let at = w.states[from..].iter().position(|s| s.export == got.export);
                        let at = at.unwrap_or_else(|| panic!("pieces {pieces}, copy {k}, {what}: no state of the control since the backup began ({} states)", w.states.len() - from));
                        assert!(w.states[from + at].found == got.found, "pieces {pieces}, copy {k}, {what}: it finds other spans than the control in that state");
                    };
                    same(&got, "read only");
                    let rule = testing::pack_rule(&copy).unwrap();
                    drop(copy);
                    add(4, 1);
                    add(5, u64::from(rule.packed > 0));
                    if k % 3 == 0 {
                        rebuild_same(&to, opts).unwrap_or_else(|e| panic!("copy {k}: its upgrade: {e}"));
                        let copy = Store::open(&to, opts.clone()).unwrap();
                        same(&answers(&copy), "upgraded");
                        testing::pack_rule(&copy).unwrap();
                        copy.close().unwrap();
                        undo(&to, false).unwrap();
                        let copy = Store::open(&to, opts.clone()).unwrap();
                        same(&answers(&copy), "after the undo");
                        copy.close().unwrap();
                        add(6, 1);
                    }
                    std::fs::remove_dir_all(&to).unwrap();
                    if last {
                        break;
                    }
                }
            });
            // The second store: an upgrade and its undo, again and again.
            scope.spawn(move || {
                let _end = Ends(done);
                let at = dir.join("second");
                let mut rng = Rng(77);
                for k in 0.. {
                    let st = Store::open(&at, opts.clone()).unwrap();
                    st.write(told(&format!("own{k}"), k * HOUR / 3, PLANTED[2], 5)).unwrap();
                    st.commit().unwrap();
                    assert!(matches!(testing::pack_now(&st, &plan(), None).unwrap(), PackOutcome::Done(_)));
                    if k > 1 {
                        st.delete_trace(&format!("own{}", rng.below(k as usize))).unwrap();
                    }
                    st.commit().unwrap();
                    let before = answers(&st);
                    st.close().unwrap();
                    testing::UPGRADE_UNPACK.store(if k % 2 == 0 { u64::MAX } else { 0 }, Relaxed);
                    rebuild_same(&at, opts).unwrap_or_else(|e| panic!("upgrade {k} of the second store: {e}"));
                    let st = Store::open(&at, opts.clone()).unwrap();
                    assert!(answers(&st) == before, "pieces {pieces}: upgrade {k} of the second store changed an answer");
                    testing::pack_rule(&st).unwrap();
                    st.close().unwrap();
                    undo(&at, false).unwrap();
                    let st = Store::open(&at, opts.clone()).unwrap();
                    assert!(answers(&st) == before, "pieces {pieces}: the undo of upgrade {k} changed an answer");
                    st.close().unwrap();
                    add(9, 1);
                    if done.load(Relaxed) {
                        break;
                    }
                }
                testing::UPGRADE_UNPACK.store(0, Relaxed);
            });
            // The readers.
            for r in 0..2u64 {
                scope.spawn(move || {
                    let _end = Ends(done);
                    let mut rng = Rng(900 + r);
                    while !done.load(Relaxed) {
                        let w = world.read().unwrap();
                        let f = match rng.below(3) {
                            0 => word(PLANTED[rng.below(PLANTED.len())]),
                            1 => not(word(PLANTED[rng.below(PLANTED.len())])),
                            _ => filters().swap_remove(rng.below(6)),
                        };
                        let (got, want) = (ask(st, &f), ask(control, &f));
                        assert!(got == want, "pieces {pieces}: {f:?} has another answer than the control");
                        let q = TraceQuery { filter: TraceFilter { any_span: vec![f.clone()], ..Default::default() }, limit: 50, preview_chars: Some(250), ..Default::default() };
                        let of = |s: &Store| format!("{:?}", s.find_traces(&q).unwrap().traces);
                        assert!(of(st) == of(control), "pieces {pieces}: the traces with {f:?} differ from the control");
                        if let Some(t) = w.live.keys().nth(rng.below(w.live.len())) {
                            assert_eq!(format!("{:?}", st.get_trace(t).unwrap()), format!("{:?}", control.get_trace(t).unwrap()));
                        }
                        drop(w);
                        add(7, 1);
                        std::thread::sleep(Duration::from_millis(3));
                    }
                });
            }
            scope.spawn(move || {
                let _end = Ends(done);
                let mine = |t: usize| Filter { trace_id: Some(format!("fixed{t}")), ..word("made-up") };
                let want: Vec<(String, String)> = (0..6).map(|t| (format!("{:?}", control.get_trace(&format!("fixed{t}")).unwrap()), ask(control, &mine(t)))).collect();
                for k in 0.. {
                    let t = k % 6;
                    let got = (format!("{:?}", st.get_trace(&format!("fixed{t}")).unwrap()), ask(st, &mine(t)));
                    assert!(got == want[t], "pieces {pieces}: the run fixed{t} that nobody changes has another answer");
                    add(8, 1);
                    if done.load(Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
        });
        // The end: the control, a purge, the look into every part of every file, a new open.
        let last = world.read().unwrap().states.last().unwrap().clone();
        assert!(answers(st) == last, "pieces {pieces}: the store at the end");
        st.purge_deleted().unwrap();
        let live: BTreeSet<&str> = world.read().unwrap().live.values().copied().collect();
        let gone: Vec<&str> = PLANTED.iter().copied().filter(|p| !live.contains(p)).collect();
        let (places, _) = found(&root, &gone);
        assert!(places.is_empty(), "pieces {pieces}: {places:#?}");
        assert!(answers(st) == last, "pieces {pieces}: the store after the last purge");
        testing::pack_rule(st).unwrap();
        let status = testing::pack_status(st).unwrap();
        assert_eq!((status.jobs_failed, status.again_failed), (0, 0), "{status:?}");
    }
    let memory = testing::pack_memory();
    let n = did.map(|n| n.into_inner());
    println!(
        "EVERYTHING AT ONCE: {} publishes; {} packs made again or let go by rounds; {} purges, {} packs by them; {} copies, {} with packs, {} upgraded and undone; {} questions next to the control, {} that did not wait; {} upgrades of the second store. The account: {memory:?} ({:?})",
        n[0], n[1], n[2], n[3], n[4], n[5], n[6], n[7], n[8], n[9], testing::PACK_MEMORY_NAMES
    );
    assert!(n[0] >= 10 && n[1] >= 3 && n[2] >= 6 && n[3] >= 3 && n[5] >= 6 && n[6] >= 3 && n[7] >= 40 && n[8] >= 100 && n[9] >= 4, "too little work: {n:?}");
    assert!(memory.counts[3] > 0, "the account was never too small: {memory:?}");
    testing::set_pack_memory(was.0, was.1);
    assert_eq!(testing::pack_memory().held, 0, "somebody holds bytes of the account at the end");
}

/// A COPY TAKES NOTHING OF THE ACCOUNT (D-pack-int4-2). An upgrade that must read every row of its packs, with an
/// account that has no room at all: it takes no byte, never the lane, and opens each pack a few times and not once
/// for each row. The same for a source that stopped between its two commits, and for a backup.
#[test]
fn an_upgrade_and_a_backup_take_nothing_of_the_account() {
    let _one = alone();
    let mut p = Pair::new("int4-account", true, true);
    traffic(&mut p, &mut Rng(5), "a", 8);
    for k in 0..3 {
        let traces: Vec<String> = p.model.traces().into_iter().skip(k).step_by(3).collect();
        p.publish(&traces);
    }
    let rule = p.same("before");
    assert!(rule.packs == 3 && rule.packed > 20, "{rule:?}");
    let was = testing::set_pack_memory(0, 0);
    p.packed().backup(p._dir.join("copy")).unwrap();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    testing::UPGRADE_UNPACK.store(u64::MAX, Relaxed);
    let upgraded = rebuild_same(&p.dirs[0], &p.opts[0]);
    testing::UPGRADE_UNPACK.store(0, Relaxed);
    let memory = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    upgraded.unwrap();
    assert_eq!(testing::UPGRADE_PACKS[2].load(Relaxed), 3, "every pack was read into live spans");
    let opened = testing::UPGRADE_PACKS[6].load(Relaxed);
    assert!((3..=9).contains(&opened), "{opened} readers of 3 packs for {} rows", rule.packed); // the walk to sum, and the walk to build
    assert_eq!((memory.high, memory.counts), (0, [0; 8]), "a copy asked the account of the searches: {memory:?}");
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    assert_eq!(p.same("after an upgrade that read every row").packed, 0);
}

/// D-pack-int4-3. An upgrade of a store that had packs and has no live span: every trace is deleted, with a purge or
/// not, with a score that is left or none. The new store names no pack, and goes on with the id of the next pack. The
/// upgrade was refused before (found by `model_packs`, and by the review of gate 9a, its F1).
#[test]
fn an_upgrade_of_a_store_with_no_live_span_that_had_packs() {
    let _one = alone();
    for (purged, scored) in [(false, false), (true, false), (false, true), (true, true)] {
        let ctx = format!("purged {purged}, a score {scored}");
        let mut p = Pair::new(&format!("int4-empty-{purged}-{scored}"), true, true);
        for t in ["a", "b"] {
            p.write(told(t, 0, "nothing", 3), false);
            p.publish(&[t.to_string()]);
        }
        for t in ["a", "b"] {
            p.delete(t);
        }
        if scored {
            for st in p.stores.as_ref().unwrap() {
                st.write_scores(vec![Score::new("a trace that never came", "quality", 0.5, 7)]).unwrap();
            }
        }
        p.commit();
        if purged {
            p.packed().purge_deleted().unwrap();
        }
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        rebuild_same(&p.dirs[0], &p.opts[0]).unwrap_or_else(|e| panic!("{ctx}: {e}"));
        p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
        assert!(testing::packs(p.packed()).is_empty(), "{ctx}");
        p.write(told("next", 0, "nothing", 3), false);
        p.publish(&["next".to_string()]);
        assert_eq!(testing::packs(p.packed()).iter().map(|n| n.0).collect::<Vec<_>>(), vec![2], "{ctx}: the id of the next pack");
        p.same(&ctx);
    }
}

// ---------- stage 3 (c): many packs, and a large one ----------

/// 200 packs of one run each, and one pack of over 10 MB (texts that zstd cannot make small), in one store: a backup,
/// an upgrade of the copy (links), its undo, a purge that makes some of the packs again. Each against the control.
#[test]
fn a_store_with_200_packs_and_a_large_one_and_its_copies() {
    let _one = alone();
    let dir = Dir::new("int4-many");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Default::default() };
    let (st, control) = (Store::open(dir.join("packed"), opts.clone()).unwrap(), Store::open(dir.join("control"), opts.clone()).unwrap());
    for k in 0..200i64 {
        let spans = told(&format!("run{k:03}"), k * HOUR / 20, PLANTED[(k % 7) as usize], 3);
        for s in [&st, &control] {
            s.write(spans.clone()).unwrap();
        }
        let made = testing::publish_packs(&st, &[format!("run{k:03}")], Some(small_shape())).unwrap();
        assert_eq!(made.traces.len(), 1);
    }
    // Words of 400 hex digits: too long for the word lists, and half of their size is all that a packer can save.
    let mut rng = Rng(99);
    let mut large = Vec::new();
    for t in 0..12i64 {
        let mut s = Span::new(format!("large{t:02}"), "s0", "tool_call", 100 * HOUR + t * 1000);
        s.input = format!("the rules of a large text {t}: ");
        while s.input.len() < 2_000_000 {
            (0..25).for_each(|_| s.input.push_str(&format!("{:016x}", rng.next())));
            s.input.push(' ');
        }
        s.output = "made-up answer".into();
        large.push(s);
    }
    for s in [&st, &control] {
        s.write(large.clone()).unwrap();
        s.commit().unwrap();
    }
    let names: Vec<String> = large.iter().map(|s| s.trace_id.clone()).collect();
    // (The frames of the product, at a quick level: the small frames of the tests are for small texts.)
    testing::publish_packs(&st, &names, Some(Shape { level: 3, ..SHAPE })).unwrap();
    let packs = testing::packs(&st);
    assert!(packs.len() == 201 && packs[200].3 > 10 << 20, "{} packs, the last of {} bytes", packs.len(), packs.last().unwrap().3);
    let want = answers(&control);
    assert!(answers(&st) == want, "the store");

    let to = dir.join("copy");
    let report = st.backup(&to).unwrap();
    let same = |what: &str, packs: usize| {
        let copy = Store::open(&to, opts.clone()).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(testing::packs(&copy).len(), packs, "{what}");
        assert!(answers(&copy) == want, "{what}: other answers than the control");
        testing::pack_rule(&copy).unwrap();
        copy.close().unwrap();
    };
    same("the copy", 201);
    rebuild_same(&to, &opts).unwrap();
    assert_eq!(testing::UPGRADE_PACKS.each_ref().map(|n| n.load(Relaxed))[..3], [201, 0, 0], "packs by a hard link");
    same("the copy after its upgrade", 201);
    undo(&to, false).unwrap();
    same("the copy after the undo", 201);

    // A word in one run of seven goes, and the purge makes those packs leave; one large text goes, and its pack is
    // made again.
    for s in [&st, &control] {
        for k in (0..200).filter(|k| k % 7 == 0) {
            s.delete_trace(&format!("run{k:03}")).unwrap();
        }
        s.delete_trace("large03").unwrap();
        s.commit().unwrap();
    }
    let report2 = st.purge_deleted().unwrap();
    assert_eq!((report2.packs_removed, report2.packs_made_again), (29, 1), "{report2:?}");
    assert!(answers(&st) == answers(&control), "after the purge");
    let named: Vec<String> = testing::packs(&st).into_iter().map(|n| n.2).collect();
    assert_eq!(unnamed(&dir.join("packed"), &named), Vec::<String>::new());
    let (places, looked) = look_into(&dir.join("packed"), &[PLANTED[0]], false);
    assert!(places.is_empty() && looked.packs == 172, "{places:?} {looked:?}");
    println!("MANY PACKS: 200 packs and one of {} bytes; the copy has {} files", packs[200].3, report.files);
}
