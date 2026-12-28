//! `purge_deleted` returns with `segments_with_deleted` 0: then every segment file in the two index folders of the
//! store is a file of a segment that `meta.json` names, at once, and this process holds no removed file of the store
//! open or mapped (Linux). Found by the review of pack gate 8 (finding 1); it needs no pack and no test feature.
//! Several stores at once: the race needs a busy machine.
//!
//! The cause was a merge of the merge rule that held a segment of a merge of the purge, and lost: it kept the files of
//! the old segment in the folder and left its own new segment there (`Writer::purge_end`, `end_merge` of our Tantivy).
//!
//! `PURGE_LEAVES=n`: rounds for each of 8 threads (default 100). `PURGE_LEAVES_SECS=n`: how long the test with two
//! purges at once runs (default 10).

use magpiedb::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The segment files of both index folders of the store that `meta.json` of their folder does not name.
fn segment_files(live: &std::path::Path) -> Vec<String> {
    let mut left = Vec::new();
    for (folder, index) in [(live.to_path_buf(), "spans"), (live.join("traces"), "traces")] {
        let meta = std::fs::read_to_string(folder.join("meta.json")).unwrap().replace('-', "");
        for e in std::fs::read_dir(&folder).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.split('.').next().unwrap().to_string();
            if stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && !meta.contains(&stem) {
                left.push(format!("{index}/{name}"));
            }
        }
    }
    left
}

/// The removed files under `dir` that this process still holds: mapped, or as an open file (Linux; else none).
fn held_after_removal(dir: &std::path::Path) -> Vec<String> {
    let dir = dir.to_string_lossy().to_string();
    let gone = |line: &str| line.contains(&dir) && line.ends_with("(deleted)");
    let mut held: Vec<String> = std::fs::read_to_string("/proc/self/maps").unwrap_or_default().lines().filter(|l| gone(l)).map(|l| l[l.find('/').unwrap()..].to_string()).collect();
    for fd in std::fs::read_dir("/proc/self/fd").into_iter().flatten().flatten() {
        held.extend(std::fs::read_link(fd.path()).ok().map(|to| to.to_string_lossy().to_string()).filter(|to| gone(to)));
    }
    held.sort();
    held.dedup();
    held
}

#[test]
fn a_purge_leaves_no_file_of_an_old_segment() {
    let rounds: u64 = std::env::var("PURGE_LEAVES").map_or(100, |n| n.parse().unwrap());
    let (bad, all, early) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let first = std::sync::Mutex::new(None);
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            let (bad, all, early, first) = (&bad, &all, &early, &first);
            scope.spawn(move || {
                for r in 0..rounds {
                    let dir = std::env::temp_dir().join(format!("magpie-purge-leaves-{}-{t}-{r}", std::process::id()));
                    let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
                    let spans: Vec<Span> = (0..40)
                        .map(|i| {
                            let mut s = Span::new(format!("t{}", i % 8), format!("s{i}"), "tool_call", i * 1000);
                            (s.input, s.output) = (format!("a made-up input {i} {}", "word ".repeat(200)), format!("a made-up output {i}"));
                            s
                        })
                        .collect();
                    st.write(spans).unwrap();
                    // Half of the stores: the delete and the purge come before any commit of the spans.
                    if r % 2 == 0 {
                        st.commit().unwrap();
                    }
                    // Half of the spans: the merge rule wants this segment too, next to the merge of the purge.
                    for t in 0..4 {
                        st.delete_trace(&format!("t{t}")).unwrap();
                    }
                    let report = st.purge_deleted().unwrap();
                    assert_eq!(report.segments_with_deleted, 0);
                    // At once: the purge has returned. (The first form of this test looked again 500 ms later and
                    // counted only what was still there.)
                    let live = magpiedb::internals::live_folder(&dir).unwrap();
                    let mut left = segment_files(&live);
                    left.extend(held_after_removal(&dir).into_iter().map(|f| format!("held open: {f}")));
                    all.fetch_add(1, Relaxed);
                    if !left.is_empty() {
                        bad.fetch_add(1, Relaxed);
                        early.fetch_add(r % 2, Relaxed);
                        first.lock().unwrap().get_or_insert(left);
                    }
                    // The store still answers, from the new segments: half of the spans are left.
                    assert_eq!(st.count(&Filter::default()).unwrap(), 20);
                    drop(st);
                    let _ = std::fs::remove_dir_all(&dir);
                }
            });
        }
    });
    let (bad, all) = (bad.into_inner(), all.into_inner());
    println!("PURGE LEAVES: {bad} of {all} purges left a file of a segment that no commit names, or held a removed file ({} of them with no commit before): {:?}", early.into_inner(), first.into_inner().unwrap());
    assert_eq!(bad, 0, "{bad} of {all} purges returned with a file of a segment that no commit names");
}

/// A reader that a USER holds is another case: an export that began before the delete. The purge does not wait for
/// it and does not break it. The export gives every span of its commit, also the deleted ones, and until it is
/// dropped this process holds the removed files of the old segments. The folder names none of them.
#[test]
fn an_export_in_use_keeps_its_files_until_it_is_dropped() {
    let dir = std::env::temp_dir().join(format!("magpie-purge-leaves-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let spans: Vec<Span> = (0..40)
        .map(|i| {
            let mut s = Span::new(format!("t{}", i % 8), format!("s{i}"), "tool_call", i * 1000);
            s.input = format!("a made-up input {i} {}", "word ".repeat(200));
            s
        })
        .collect();
    st.write(spans).unwrap();
    st.commit().unwrap();
    let export = st.export(&ExportQuery::default()).unwrap();
    st.delete_trace("t0").unwrap();
    let report = st.purge_deleted().unwrap();
    assert_eq!(report.segments_with_deleted, 0);
    let live = magpiedb::internals::live_folder(&dir).unwrap();
    assert_eq!(segment_files(&live), Vec::<String>::new(), "the folder names a file of an old segment");
    if cfg!(target_os = "linux") {
        assert!(!held_after_removal(&dir).is_empty(), "the export holds the files of its segments");
    }
    assert_eq!(st.count(&Filter::default()).unwrap(), 35);
    // The running read is not broken: it gives the store as it was at its start.
    let lines: usize = export.map(|chunk| chunk.unwrap().lines().count()).sum();
    assert_eq!(lines, 40);
    assert_eq!(held_after_removal(&dir), Vec::<String>::new(), "the export is dropped: nothing holds a removed file");
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (index, id) of the segments that hold a deleted document now.
fn dead(st: &Store) -> Vec<(&'static str, String)> {
    st.segments().unwrap().into_iter().filter(|s| s.deleted_docs > 0).map(|s| (s.index, s.id.replace('-', ""))).collect()
}

/// The files of these segments that are still in the folder though `meta.json` names their segment no more.
fn still_there(root: &std::path::Path, of: &[(&'static str, String)]) -> Vec<String> {
    let live = magpiedb::internals::live_folder(root).unwrap();
    let mut out = Vec::new();
    for (folder, index) in [(live.clone(), "spans"), (live.join("traces"), "traces")] {
        let meta = std::fs::read_to_string(folder.join("meta.json")).unwrap().replace('-', "");
        for e in std::fs::read_dir(&folder).unwrap().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if of.iter().any(|(i, id)| *i == index && n.starts_with(id.as_str()) && !meta.contains(id.as_str())) {
                out.push(format!("{index}/{n}"));
            }
        }
    }
    out
}

/// Two callers purge one store at the same time, in 4 stores, with a commit every 3 ms: each purge makes merges that
/// make the merges of the other lose, in both indexes. After a purge, no file is left of a segment that held a deleted
/// document before it. From the review of the repair: it found a look at the committed segments only, a look that
/// wants every segment of a merge gone, and a look at the span index only (each by chance, in some hundred purges).
#[test]
fn two_purges_at_once() {
    use std::time::{Duration, Instant};
    let secs = Duration::from_secs(std::env::var("PURGE_LEAVES_SECS").map_or(10, |n| n.parse().unwrap()));
    let (purges, left) = (AtomicU64::new(0), AtomicU64::new(0));
    let first = std::sync::Mutex::new(None);
    std::thread::scope(|sc| {
        for n in 0..4 {
            let (purges, left, first) = (&purges, &left, &first);
            sc.spawn(move || {
                let d = std::env::temp_dir().join(format!("magpie-purge-leaves-two-{}-{n}", std::process::id()));
                let _ = std::fs::remove_dir_all(&d);
                let options = Options { commit_interval: Some(Duration::from_millis(3)), durability: Durability::None, ..Default::default() };
                let st = Store::open(&d, options).unwrap();
                let start = Instant::now();
                std::thread::scope(|sc| {
                    for p in 0..2 {
                        let (st, d) = (&st, &d);
                        sc.spawn(move || {
                            let mut i = 0u64;
                            while start.elapsed() < secs {
                                for k in i..i + 12 {
                                    let spans = (0..3u64).map(|s| {
                                        let mut span = Span::new(format!("p{p}-{k}"), format!("s{s}"), "tool_call", (k * 1000 + s) as i64);
                                        (span.input, span.output) = (format!("a made-up input {}", "word ".repeat(100)), format!("a made-up output {k} {s}"));
                                        span
                                    });
                                    st.write(spans.collect::<Vec<Span>>()).unwrap();
                                }
                                st.commit().unwrap();
                                for k in (i..i + 12).step_by(2) {
                                    st.delete_trace(&format!("p{p}-{k}")).unwrap();
                                }
                                i += 12;
                                let before = dead(st);
                                st.purge_deleted().unwrap();
                                let l = still_there(d, &before);
                                purges.fetch_add(1, Relaxed);
                                if !l.is_empty() {
                                    left.fetch_add(1, Relaxed);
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
    println!("TWO PURGES AT ONCE: {purges:?} purges, {left:?} left a file: {:?}", first.lock().unwrap());
    assert_eq!(left.into_inner(), 0);
}
