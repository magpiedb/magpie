//! The fourth integration of the packs (review/pack-int4.md; ANU-157): the joints of the purge of main (D763), the
//! packs (gates 3 to 8), the copies of a store (gate 9a) and the lists (gate 7). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_int4`
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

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
/// `PACK_INT4_PURGES=n`: rounds for each of 8 threads (default 25).
#[test]
fn a_purge_with_packs_leaves_no_old_file_and_no_purged_text_at_once() {
    let rounds: u64 = std::env::var("PACK_INT4_PURGES").map_or(25, |n| n.parse().unwrap());
    let first = std::sync::Mutex::new(None);
    let (bad, all, again, looked_at) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            let (bad, all, again, looked_at, first) = (&bad, &all, &again, &looked_at, &first);
            scope.spawn(move || {
                for r in 0..rounds {
                    let dir = Dir::new(&format!("int4-leaves-{t}-{r}"));
                    let root = dir.join("store");
                    let st = Store::open(&root, options(r % 4 < 2)).unwrap();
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
                    write("l", PLANTED[1]);
                    if r % 2 == 0 {
                        st.commit().unwrap();
                    }
                    for k in 0..4 {
                        st.delete_trace(&format!("p{k}")).unwrap();
                        st.delete_trace(&format!("l{k}")).unwrap();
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
                    assert_eq!(st.count(&Filter::default()).unwrap(), 40);
                    testing::pack_rule(&st).unwrap();
                }
            });
        }
    });
    println!("PURGES WITH PACKS: {bad:?} of {all:?} left something; {again:?} packs made again, {looked_at:?} files read: {:?}", first.lock().unwrap());
    assert_eq!(bad.into_inner(), 0, "{:?}", first.into_inner().unwrap());
}
