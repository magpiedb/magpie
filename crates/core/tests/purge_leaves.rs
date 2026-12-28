//! The review of gate 8 (review/pack-gate8.md, finding 1). It needs no pack and no test feature: spans are written and
//! one trace is deleted, `purge_deleted` returns with `segments_with_deleted` 0, and then every segment file in the
//! folder must be a file of a segment that `meta.json` names. Several stores at once: the race needs a busy machine.
//!
//! `PURGE_LEAVES=n`: rounds for each of 8 threads (default 100).

use magpiedb::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

fn segment_files(folder: &std::path::Path) -> Vec<String> {
    let meta = std::fs::read_to_string(folder.join("meta.json")).unwrap().replace('-', "");
    let mut left = Vec::new();
    for e in std::fs::read_dir(folder).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let stem = name.split('.').next().unwrap().to_string();
        if stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && !meta.contains(&stem) {
            left.push(name);
        }
    }
    left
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
                    let left = segment_files(&magpiedb::internals::live_folder(&dir).unwrap());
                    all.fetch_add(1, Relaxed);
                    if !left.is_empty() {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        let later = segment_files(&magpiedb::internals::live_folder(&dir).unwrap());
                        if !later.is_empty() {
                            bad.fetch_add(1, Relaxed);
                            early.fetch_add(r % 2, Relaxed);
                            first.lock().unwrap().get_or_insert(later);
                        }
                    }
                    drop(st);
                    let _ = std::fs::remove_dir_all(&dir);
                }
            });
        }
    });
    let (bad, all) = (bad.into_inner(), all.into_inner());
    println!("PURGE LEAVES: {bad} of {all} purges left a file of an old segment, still there 500 ms later ({} of them with no commit before): {:?}", early.into_inner(), first.into_inner().unwrap());
    assert_eq!(bad, 0, "{bad} of {all} purges returned with a file of a segment that no commit names");
}
