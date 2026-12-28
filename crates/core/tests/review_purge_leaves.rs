//! The tests of the review of the purge repair (ANU-159, `review/purge-leaves-review.md`). Made-up texts only.
//! `REVIEW_SECS`: how long each test with traffic runs (default 10). `REVIEW_KILLS`: kills of a child (default 40).

use magpiedb::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(60);

fn env(name: &str, or: u64) -> u64 {
    std::env::var(name).map_or(or, |n| n.parse().unwrap())
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-review-purge-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn options() -> Options {
    Options { commit_interval: Some(Duration::from_millis(3)), durability: Durability::None, ..Default::default() }
}

fn trace(name: &str, i: u64, words: usize) -> Vec<Span> {
    (0..3)
        .map(|k| {
            let mut s = Span::new(name, format!("s{k}"), "tool_call", (i * 1000 + k) as i64);
            s.user_id = Some(format!("u{}", i % 7));
            s.input = format!("a made-up input only{name} {}", "word ".repeat(words));
            s.output = format!("a made-up output {i} {k}");
            s
        })
        .collect()
}

fn all(st: &Store) -> Vec<String> {
    let mut v: Vec<String> = st.export(&ExportQuery::default()).unwrap().flat_map(|c| c.unwrap().lines().map(String::from).collect::<Vec<_>>()).collect();
    v.sort();
    v
}

/// Every read of the two stores, at rest.
fn same(st: &Store, control: &Store, at: &str) {
    st.commit().unwrap();
    control.commit().unwrap();
    assert_eq!((st.span_count(), st.trace_count()), (control.span_count(), control.trace_count()), "{at}: spans, traces");
    for u in 0..7 {
        let f = Filter { user_id: Some(format!("u{u}")), ..Default::default() };
        assert_eq!(st.count(&f).unwrap(), control.count(&f).unwrap(), "{at}: user {u}");
    }
    let f = Filter { text: Some(Text::words("made-up input")), ..Default::default() };
    assert_eq!(st.count(&f).unwrap(), control.count(&f).unwrap(), "{at}: text");
    let (a, b) = (all(st), all(control));
    if a != b {
        let (x, y): (BTreeSet<_>, BTreeSet<_>) = (a.iter().collect(), b.iter().collect());
        let lost: Vec<_> = y.difference(&x).take(2).collect();
        let back: Vec<_> = x.difference(&y).take(2).collect();
        panic!("{at}: the export differs: {} against {} lines; lost {lost:?}; came back {back:?}", a.len(), b.len());
    }
}

/// (index, id) of the segments that hold a deleted document now.
fn dead(st: &Store) -> Vec<(&'static str, String)> {
    st.segments().unwrap().into_iter().filter(|s| s.deleted_docs > 0).map(|s| (s.index, s.id.replace('-', ""))).collect()
}

/// The files of these segments that are still in the folder though `meta.json` names their segment no more.
fn still_there(root: &Path, of: &[(&'static str, String)]) -> Vec<String> {
    let live = magpiedb::internals::live_folder(root).unwrap();
    let mut out = Vec::new();
    for (folder, index) in [(live.clone(), "spans"), (live.join("traces"), "traces")] {
        let names: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        let meta = std::fs::read_to_string(folder.join("meta.json")).unwrap().replace('-', "");
        for n in names {
            if of.iter().any(|(i, id)| *i == index && n.starts_with(id.as_str()) && !meta.contains(id.as_str())) {
                out.push(format!("{index}/{n}"));
            }
        }
    }
    out
}

/// Runs a purge. The process ends when it does not return in time.
fn purge(st: &Store, longest: &AtomicU64) -> PurgeReport {
    let ended = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let watch = sc.spawn(|| {
            let start = Instant::now();
            while !ended.load(SeqCst) {
                if start.elapsed() > LIMIT {
                    eprintln!("FINDING: a purge did not return in {LIMIT:?}");
                    std::process::exit(99);
                }
                std::thread::park_timeout(Duration::from_millis(500));
            }
        });
        let start = Instant::now();
        let r = st.purge_deleted();
        longest.fetch_max(start.elapsed().as_millis() as u64, SeqCst);
        ended.store(true, SeqCst);
        watch.thread().unpark();
        r.expect("a purge")
    })
}

/// 8 stores. In each: a writer that never stops (a commit every 3 ms), deletes and purges next to it, a reader of the
/// traces that no delete names. After each purge the store is compared with a store that is never purged.
#[test]
fn purges_next_to_writers_that_never_stop() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, purges, left, commits) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let first = Mutex::new(None);
    std::thread::scope(|sc| {
        for n in 0..8 {
            let (longest, purges, left, first, commits) = (&longest, &purges, &left, &first, &commits);
            sc.spawn(move || {
                let (d, dc) = (dir(&format!("busy-{n}")), dir(&format!("busy-control-{n}")));
                let (st, control) = (Store::open(&d, options()).unwrap(), Store::open(&dc, options()).unwrap());
                let (written, visible, stop, gate) = (AtomicU64::new(0), AtomicU64::new(0), AtomicBool::new(false), RwLock::new(()));
                std::thread::scope(|sc| {
                    let writer = sc.spawn(|| {
                        let mut i = 0;
                        while !stop.load(SeqCst) {
                            let _g = gate.read().unwrap();
                            let t = trace(&format!("w{i}"), i, 20);
                            st.write(t.clone()).unwrap();
                            control.write(t).unwrap();
                            // An old trace gets one of its spans again: old versions in both indexes.
                            if i > 20 && (i - 20) % 3 == 1 {
                                let mut s = trace(&format!("w{}", i - 20), i - 20, 20).remove(1);
                                s.output = format!("a second output {i}");
                                st.upsert([s.clone()]).unwrap();
                                control.upsert([s]).unwrap();
                            }
                            i += 1;
                            written.store(i, SeqCst);
                            if i % 2 == 0 {
                                st.commit().unwrap();
                                commits.fetch_add(1, SeqCst);
                                visible.store(i, SeqCst);
                            }
                            drop(_g);
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    });
                    let reader = sc.spawn(|| {
                        let mut k = 1u64;
                        while !stop.load(SeqCst) {
                            let v = visible.load(SeqCst);
                            if v > 3 {
                                k = k.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                                let i = (k >> 33) % (v / 3) * 3 + 1; // never deleted
                                let f = Filter { trace_id: Some(format!("w{i}")), ..Default::default() };
                                assert_eq!(st.count(&f).unwrap(), 3, "a read next to a purge lost a span of w{i}");
                                let f = Filter { text: Some(Text::words(format!("onlyw{i}"))), ..Default::default() };
                                assert_eq!(st.count(&f).unwrap(), 3, "a search next to a purge lost a span of w{i}");
                            }
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    });
                    let start = Instant::now();
                    let mut next = 0;
                    while start.elapsed() < secs {
                        std::thread::sleep(Duration::from_millis(40));
                        let upto = written.load(SeqCst);
                        // Two of three traces go: a segment is then mostly deleted documents, and the merge rule wants
                        // it next to the purge.
                        let ids: Vec<String> = (next..upto).filter(|i| i % 3 != 1).map(|i| format!("w{i}")).collect();
                        next = upto;
                        if !ids.is_empty() {
                            st.delete_traces(&DeleteTraces::TraceIds(ids.clone())).unwrap();
                            control.delete_traces(&DeleteTraces::TraceIds(ids)).unwrap();
                        }
                        let before = dead(&st);
                        purge(&st, longest);
                        let l = still_there(&d, &before);
                        purges.fetch_add(1, SeqCst);
                        if !l.is_empty() {
                            left.fetch_add(1, SeqCst);
                            first.lock().unwrap().get_or_insert(l);
                        }
                        let _g = gate.write().unwrap();
                        same(&st, &control, "after a purge");
                    }
                    stop.store(true, SeqCst);
                    writer.join().unwrap();
                    reader.join().unwrap();
                });
                same(&st, &control, "at the end");
                assert!(!matches!(st.health(), Health::Failed(_)), "{:?}", st.health());
                st.close().unwrap();
                let st = Store::open(&d, options()).unwrap();
                same(&st, &control, "after an open");
                drop((st, control));
                let _ = (std::fs::remove_dir_all(&d), std::fs::remove_dir_all(&dc));
            });
        }
    });
    println!("BUSY: {purges:?} purges next to {commits:?} commits of the caller, longest {longest:?} ms, {left:?} left a file: {:?}", first.lock().unwrap());
    assert_eq!(left.into_inner(), 0);
}

/// The worst case of the wait: every segment of a commit is emptied some commits later, so a running merge of the merge
/// rule loses at a COMMIT, with no purge in it, again and again. A purge must still return.
#[test]
fn a_purge_next_to_merges_that_lose_at_commits() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, purges) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|sc| {
        for (n, ring) in [9u64, 11, 14, 24].into_iter().enumerate() {
            let (longest, purges) = (&longest, &purges);
            sc.spawn(move || {
                let d = dir(&format!("ring-{n}"));
                let st = Store::open(&d, Options { commit_interval: None, ..options() }).unwrap();
                let stop = AtomicBool::new(false);
                std::thread::scope(|sc| {
                    sc.spawn(|| {
                        let mut i = 0u64;
                        while !stop.load(SeqCst) {
                            let batch: Vec<Span> = (0..8).flat_map(|k| trace(&format!("r{}-{k}", i % ring), i % ring, 1500)).collect();
                            st.upsert(batch).unwrap();
                            st.commit().unwrap();
                            i += 1;
                        }
                    });
                    let start = Instant::now();
                    while start.elapsed() < secs {
                        std::thread::sleep(Duration::from_millis(20));
                        purge(&st, longest);
                        purges.fetch_add(1, SeqCst);
                    }
                    stop.store(true, SeqCst);
                });
                assert_eq!(st.span_count(), ring * 24);
                drop(st);
                let _ = std::fs::remove_dir_all(&d);
            });
        }
    });
    println!("RING: {purges:?} purges, longest {longest:?} ms");
}

/// One writer that never waits: the queue of the writer thread is always long, and each step of a purge (also each
/// "ask again" of its end) waits behind it.
#[test]
fn a_purge_next_to_a_writer_at_full_speed() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, purges, i) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let d = dir("full-speed");
    let st = Store::open(&d, options()).unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            while !stop.load(SeqCst) {
                let n = i.load(SeqCst);
                st.write(trace(&format!("k{n}"), n, 100)).unwrap();
                i.store(n + 1, SeqCst);
            }
        });
        let start = Instant::now();
        let mut gone = 0;
        while start.elapsed() < secs {
            let upto = i.load(SeqCst);
            // Half of what came since the last purge.
            let ids: Vec<String> = (gone..upto).step_by(2).map(|n| format!("k{n}")).collect();
            gone = upto + upto % 2;
            if !ids.is_empty() {
                st.delete_traces(&DeleteTraces::TraceIds(ids)).unwrap();
            }
            let t = Instant::now();
            purge(&st, &longest);
            eprintln!("PURGE {} ms", t.elapsed().as_millis());
            purges.fetch_add(1, SeqCst);
        }
        stop.store(true, SeqCst);
    });
    println!("FULL SPEED: {purges:?} purges next to {i:?} writes, longest {longest:?} ms");
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

/// Two purges and the deletes of both at once, next to writes.
#[test]
fn two_purges_at_once() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, purges, left) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let first = Mutex::new(None);
    std::thread::scope(|sc| {
        for n in 0..4 {
            let (longest, purges, left, first) = (&longest, &purges, &left, &first);
            sc.spawn(move || {
                let d = dir(&format!("two-{n}"));
                let st = Store::open(&d, options()).unwrap();
                let start = Instant::now();
                std::thread::scope(|sc| {
                    for p in 0..2 {
                        let (st, d) = (&st, &d);
                        sc.spawn(move || {
                            let mut i = 0;
                            while start.elapsed() < secs {
                                for k in 0..12 {
                                    st.write(trace(&format!("p{p}-{}", i + k), i + k, 100)).unwrap();
                                }
                                st.commit().unwrap();
                                for k in (0..12).step_by(2) {
                                    st.delete_trace(&format!("p{p}-{}", i + k)).unwrap();
                                }
                                i += 12;
                                let before = dead(st);
                                purge(st, longest);
                                let l = still_there(d, &before);
                                purges.fetch_add(1, SeqCst);
                                if !l.is_empty() {
                                    left.fetch_add(1, SeqCst);
                                    first.lock().unwrap().get_or_insert(l);
                                }
                                let f = Filter { trace_id: Some(format!("p{p}-{}", i - 1)), ..Default::default() };
                                assert_eq!(st.count(&f).unwrap(), 3);
                            }
                        });
                    }
                });
                st.commit().unwrap();
                let (s, t) = (st.span_count(), st.trace_count());
                assert_eq!(s, t * 3);
                assert_eq!(t % 6, 0);
                drop(st);
                let _ = std::fs::remove_dir_all(&d);
            });
        }
    });
    println!("TWO: {purges:?} purges, longest {longest:?} ms, {left:?} left a file: {:?}", first.lock().unwrap());
    assert_eq!(left.into_inner(), 0);
}

/// Many callers that purge one store again and again (`POST /v1/purge` from several clients), each after a delete that
/// touches a large segment: every purge makes merges that make the merges of the others lose. No purge may starve.
#[test]
fn many_purges_at_once_on_a_larger_store() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, purges, next) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let callers = env("REVIEW_CALLERS", 8);
    let d = dir("many");
    let st = Store::open(&d, Options { commit_interval: None, ..options() }).unwrap();
    const TRACES: u64 = 6_000;
    for part in 0..3 {
        st.write((0..TRACES / 3).flat_map(|k| trace(&format!("m{}", part * TRACES / 3 + k), part * TRACES / 3 + k, 400))).unwrap();
        st.commit().unwrap();
    }
    let start = Instant::now();
    std::thread::scope(|sc| {
        for _ in 0..callers {
            sc.spawn(|| {
                while start.elapsed() < secs {
                    let i = next.fetch_add(1, SeqCst);
                    // One trace of each third of the store.
                    let ids = (0..3).map(|p| format!("m{}", p * TRACES / 3 + i)).collect();
                    st.delete_traces(&DeleteTraces::TraceIds(ids)).unwrap();
                    purge(&st, &longest);
                    purges.fetch_add(1, SeqCst);
                }
            });
        }
    });
    let want = (TRACES - 3 * next.into_inner()) * 3;
    assert_eq!(st.span_count(), want);
    println!("MANY: {purges:?} purges of {callers} callers, longest {longest:?} ms, {} bytes", st.disk_bytes().unwrap());
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

/// Backups and exports next to purges: the copy opens and has every text that lives, and an export ends whole.
#[test]
fn a_backup_and_an_export_next_to_purges() {
    let secs = Duration::from_secs(env("REVIEW_SECS", 10));
    let (longest, copies, exports) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let d = dir("copy");
    let st = Store::open(&d, options()).unwrap();
    st.write((0..60).flat_map(|i| trace(&format!("keep{i}"), i, 200))).unwrap();
    st.commit().unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let mut i = 0;
            while !stop.load(SeqCst) {
                st.write((0..6).flat_map(|k| trace(&format!("go{}", i + k), i + k, 100))).unwrap();
                st.commit().unwrap();
                (0..6).for_each(|k| st.delete_trace(&format!("go{}", i + k)).unwrap());
                i += 6;
                st.upsert(trace(&format!("keep{}", i % 60), i % 60, 200)).unwrap();
                purge(&st, &longest);
            }
        });
        sc.spawn(|| {
            while !stop.load(SeqCst) {
                let e = st.export(&ExportQuery::default()).unwrap();
                std::thread::sleep(Duration::from_millis(15));
                let kept = e.map(|c| c.unwrap().lines().filter(|l| l.contains("onlykeep")).count()).sum::<usize>();
                assert_eq!(kept, 180, "an export next to purges");
                exports.fetch_add(1, SeqCst);
            }
        });
        let start = Instant::now();
        while start.elapsed() < secs {
            let to = dir(&format!("copy-to-{copies:?}"));
            st.backup(&to).unwrap();
            let copy = Store::open(&to, options()).unwrap();
            for i in 0..60 {
                let f = Filter { text: Some(Text::words(format!("onlykeep{i}"))), ..Default::default() };
                assert_eq!(copy.count(&f).unwrap(), 3, "keep{i} in the copy");
            }
            drop(copy);
            let _ = std::fs::remove_dir_all(&to);
            copies.fetch_add(1, SeqCst);
        }
        stop.store(true, SeqCst);
    });
    println!("COPY: {copies:?} backups, {exports:?} exports, longest purge {longest:?} ms");
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

/// The child of the test below: writes, deletes, purges for ever; says each step on its output when it is accepted.
#[test]
fn kill_child() {
    let Ok(d) = std::env::var("REVIEW_KILL_DIR") else { return };
    use std::io::Write;
    let st = Store::open(d, Options { durability: Durability::Os, ..options() }).unwrap();
    let say = |s: String| {
        let mut o = std::io::stdout().lock();
        writeln!(o, "{s}").unwrap();
        o.flush().unwrap();
    };
    let next = AtomicU64::new(0);
    std::thread::scope(|sc| {
        sc.spawn(|| loop {
            std::thread::sleep(Duration::from_millis(1));
            let i = next.load(SeqCst);
            st.write(trace(&format!("k{i}"), i, 100)).unwrap();
            say(format!("+W {i}"));
            next.store(i + 1, SeqCst);
        });
        let mut i = 0;
        loop {
            while i + 6 > next.load(SeqCst) {
                std::thread::yield_now();
            }
            say(format!("+T {i}")); // the delete is tried: from here the trace may be gone
            st.delete_trace(&format!("k{i}")).unwrap();
            say(format!("+D {i}"));
            i += 5;
            say("+P".into());
            st.purge_deleted().unwrap();
            say("+Q".into());
        }
    });
}

/// A process that is killed in the middle of a purge: the store opens with every accepted write, no deleted trace came
/// back, and the folder has no file of a segment that no commit names.
#[test]
fn a_kill_in_the_middle_of_a_purge() {
    use std::io::BufRead;
    let kills = env("REVIEW_KILLS", 40);
    let (at, inside) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|sc| {
        for _ in 0..4 {
            sc.spawn(|| loop {
                let n = at.fetch_add(1, SeqCst);
                if n >= kills {
                    return;
                }
                let d = dir(&format!("kill-{n}"));
                let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["kill_child", "--exact", "--nocapture", "--test-threads=1"])
                    .env("REVIEW_KILL_DIR", &d)
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                let out = std::io::BufReader::new(child.stdout.take().unwrap());
                let (mut wrote, mut tried, mut gone) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
                let (mut seen, mut in_purge, mut killed) = (0, false, false);
                for line in out.split(b'\n') {
                    let line = String::from_utf8(line.unwrap()).unwrap();
                    let Some(p) = line.find('+') else { continue };
                    let (what, num) = line[p + 1..].split_at(1);
                    let num = num.trim().parse::<u64>().unwrap_or(0);
                    match what {
                        "W" => drop(wrote.insert(num)),
                        "T" => drop(tried.insert(num)),
                        "D" => drop(gone.insert(num)),
                        "P" => {
                            (seen, in_purge) = (seen + 1, true);
                            if !killed && seen > n % 13 {
                                std::thread::sleep(Duration::from_micros(n * 7919 % 12_000));
                                child.kill().unwrap();
                                killed = true;
                            }
                        }
                        "Q" => in_purge = false,
                        _ => {}
                    }
                }
                child.wait().unwrap();
                assert!(killed);
                inside.fetch_add(u64::from(in_purge), SeqCst);
                let st = Store::open(&d, options()).unwrap();
                st.commit().unwrap();
                for i in &wrote {
                    let f = Filter { trace_id: Some(format!("k{i}")), ..Default::default() };
                    let c = st.count(&f).unwrap();
                    match (tried.contains(i), gone.contains(i)) {
                        (_, true) => assert_eq!(c, 0, "kill {n}: the deleted trace k{i} came back"),
                        (true, false) => assert!(c == 0 || c == 3, "kill {n}: a part of k{i}: {c}"),
                        _ => assert_eq!(c, 3, "kill {n}: the accepted trace k{i} is lost"),
                    }
                }
                st.close().unwrap();
                let _ = std::fs::remove_dir_all(&d);
            });
        }
    });
    println!("KILL: {kills} kills, {inside:?} of them inside a purge");
}

/// A file that the system does not let go (here: the immutable flag of ext4, `chattr +i`, needs root). The garbage
/// collection only logs it; what does the purge say? `REVIEW_IMMUTABLE=1`.
#[test]
fn a_file_that_cannot_be_removed() {
    if env("REVIEW_IMMUTABLE", 0) == 0 {
        return;
    }
    let d = dir("immutable");
    let st = Store::open(&d, Options { commit_interval: None, ..options() }).unwrap();
    st.write((0..20).flat_map(|i| trace(&format!("x{i}"), i, 50))).unwrap();
    st.commit().unwrap();
    let live = magpiedb::internals::live_folder(&d).unwrap();
    let store_file = std::fs::read_dir(&live).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "store")).unwrap();
    let flag = |f: &str| assert!(std::process::Command::new("chattr").arg(f).arg(&store_file).status().unwrap().success());
    st.delete_trace("x3").unwrap();
    flag("+i");
    let r = st.purge_deleted();
    println!("IMMUTABLE: the purge says {r:?}; the old file is there: {}", store_file.exists());
    flag("-i");
    let bad = r.is_ok() && store_file.exists();
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!bad, "the purge returned Ok, and the file with the deleted text is in the folder");
}

/// A writer thread that dies while purges run: each purge ends, with an error. In a process of its own.
#[test]
fn a_purge_of_a_store_whose_writer_dies() {
    if std::env::var("REVIEW_PANIC").is_err() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["a_purge_of_a_store_whose_writer_dies", "--exact", "--nocapture"])
            .env("REVIEW_PANIC", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let d = dir("panic");
    let st = Store::open(&d, options()).unwrap();
    st.write((0..60).flat_map(|i| trace(&format!("x{i}"), i, 50))).unwrap();
    st.commit().unwrap();
    std::thread::spawn(|| {
        std::thread::sleep(LIMIT);
        eprintln!("FINDING: a purge of a store with a dead writer hangs");
        std::process::exit(99);
    });
    std::thread::scope(|sc| {
        let purges: Vec<_> = (0..3).map(|_| sc.spawn(|| while st.purge_deleted().is_ok() {})).collect();
        std::thread::sleep(Duration::from_millis(100));
        testing::PANIC_WRITER_NOW.store(true, SeqCst);
        let _ = st.write(trace("y", 1, 10));
        purges.into_iter().for_each(|p| p.join().unwrap());
    });
    assert!(st.purge_deleted().is_err());
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

/// Purges on a volume with no room for their merges (`REVIEW_SMALL`: a folder on a small volume, made by hand): each
/// ends, with an error or not. With room again a purge takes everything, and nothing is lost.
#[test]
fn a_purge_on_a_full_volume() {
    let Ok(small) = std::env::var("REVIEW_SMALL") else { return };
    let (d, fill) = (Path::new(&small).join("store"), Path::new(&small).join("fill"));
    let _ = std::fs::remove_dir_all(&d);
    let longest = AtomicU64::new(0);
    let st = Store::open(&d, Options { commit_interval: None, min_free_bytes: Some(0), ..options() }).unwrap();
    let mut k = 1u64;
    let mut word = || {
        k = k.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        format!("{:x} ", k >> 20)
    };
    for part in 0..5 {
        let mut spans: Vec<Span> = (0..100).flat_map(|i| trace(&format!("f{}", part * 100 + i), i, 1)).collect();
        spans.iter_mut().for_each(|s| s.output = (0..200).map(|_| word()).collect());
        st.write(spans).unwrap();
        st.commit().unwrap();
    }
    let before = all(&st).len();
    st.delete_traces(&DeleteTraces::TraceIds((0..500).step_by(10).map(|i| format!("f{i}")).collect())).unwrap();
    let dead_ones = dead(&st);
    let (mut failed, mut fine) = (0, 0);
    for room in [200_000u64, 500_000, 1_000_000, 1_500_000, 2_000_000, 3_000_000] {
        let _ = std::fs::remove_file(&fill);
        let (free, _) = testing::volume(Path::new(&small)).unwrap();
        let _ = std::fs::write(&fill, vec![7u8; free.saturating_sub(room) as usize]);
        let start = Instant::now();
        match st.purge_deleted() {
            Ok(r) => {
                fine += 1;
                assert!(still_there(&d, &dead_ones).is_empty(), "room {room}: {r:?}");
            }
            Err(e) => {
                failed += 1;
                println!("room {room}: {}", e.to_string().chars().take(200).collect::<String>());
            }
        }
        longest.fetch_max(start.elapsed().as_millis() as u64, SeqCst);
        println!("room {room}: health {:?}", st.health());
        assert_eq!(all(&st).len(), before - 150, "room {room}: reads next to a purge that failed");
        if matches!(st.health(), Health::Failed(_)) {
            break;
        }
    }
    let _ = std::fs::remove_file(&fill);
    drop(st);
    let st = Store::open(&d, options()).unwrap();
    assert_eq!(purge(&st, &longest).segments_with_deleted, 0);
    assert_eq!(all(&st).len(), before - 150);
    println!("FULL: {failed} purges failed, {fine} did not, longest {longest:?} ms");
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}
