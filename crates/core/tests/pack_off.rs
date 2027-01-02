//! The tight pack is OFF by default, and a store with the option off and no pack does the work it did before the
//! packs: no pack thread, no folder `packs/`, no word of a pack in its commits (docs/pack-design.md section 11,
//! D-pack-fs-7). With the option on, the thread is there, and the folder comes with the first pack.
//!
//! `cargo test --release -p magpiedb --test pack_off`

use std::path::{Path, PathBuf};
use std::time::Duration;

use magpiedb::{internals, Durability, Options, PackStatus, Span, Store};

fn dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-pack-off-{tag}-{}-{nanos:x}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn quiet() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

/// The threads of this process with the name of the pack thread (Linux: the names are in `/proc`).
#[cfg(target_os = "linux")]
fn pack_threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().filter(|t| std::fs::read_to_string(t.as_ref().unwrap().path().join("comm")).is_ok_and(|n| n.trim() == "magpie-pack")).count()
}

/// Waits until the process has `n` pack threads, and says how many it has. A new thread gets its name a moment after it
/// starts, and a thread that was joined can be in `/proc` for a moment after the join.
#[cfg(target_os = "linux")]
fn pack_threads_become(n: usize) -> usize {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while pack_threads() != n && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    pack_threads()
}

fn spans(n: usize, at: i64) -> Vec<Span> {
    (0..n)
        .map(|i| {
            let mut s = Span::new(format!("t{}", i / 3), format!("s{i}"), "model_generation", at + i as i64);
            s.input = format!("a made-up question number {i}");
            s.output = format!("a made-up answer number {i}");
            s
        })
        .collect()
}

fn payload(live: &Path) -> serde_json::Value {
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(live.join("meta.json")).unwrap()).unwrap();
    serde_json::from_str(meta["payload"].as_str().unwrap()).unwrap()
}

/// The first test counts the pack threads of the process: one test of this file at a time.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn off_by_default_and_then_nothing_of_the_packs_is_there() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(Options::default().pack_after, None, "the tight pack is off by default");
    assert_eq!(Options::default().pack_scan_bytes, magpiedb::PACK_SCAN_BYTES);
    assert_eq!(internals::store_threads(&Options { pack_after: Some(Duration::from_secs(1)), ..quiet() }), internals::store_threads(&quiet()) + 1);

    // Off: old spans, new spans, commits, a delete, a purge, a close and an open.
    let d = dir("off");
    let old = 1_600_000_000_000; // 2020: older than any setting
    let st = Store::open(&d, quiet()).unwrap();
    st.write(spans(30, old)).unwrap();
    st.commit().unwrap();
    st.write(spans(6, old + 86_400_000)).unwrap();
    st.commit().unwrap();
    st.delete_trace("t1").unwrap();
    st.commit().unwrap();
    let purge = st.purge_deleted().unwrap();
    assert_eq!((purge.packs_made_again, purge.packs_removed, purge.pack_rows_emptied, purge.pack_bytes_before, purge.pack_bytes_after), (0, 0, 0, 0, 0));
    #[cfg(target_os = "linux")]
    assert_eq!(pack_threads(), 0, "a store with the option off has a pack thread");
    assert_eq!(st.pack_status().unwrap(), PackStatus::default());
    st.close().unwrap();
    let live = internals::live_folder(&d).unwrap();
    assert!(!live.join("packs").exists(), "a store with the option off has a folder packs/");
    let p = payload(&live);
    assert!(p.get("packs").is_none() && p.get("next_pack").is_none(), "the commit of a store with no pack names packs: {p}");
    let st = Store::open(&d, quiet()).unwrap();
    assert!(!live.join("packs").exists());
    assert_eq!(st.span_count(), 30); // 36 written (6 are second copies), 6 of the deleted trace gone
    st.close().unwrap();

    // On, with spans that are not old enough: the thread is there, and still no folder and no pack.
    let st = Store::open(&d, Options { pack_after: Some(Duration::from_secs(100 * 365 * 86_400)), ..quiet() }).unwrap();
    #[cfg(target_os = "linux")]
    assert_eq!(pack_threads_become(1), 1, "a store with the option on has one pack thread");
    assert_eq!(st.pack_status().unwrap().packs, 0);
    st.close().unwrap();
    #[cfg(target_os = "linux")]
    assert_eq!(pack_threads_become(0), 0, "the pack thread ends with its store");
    assert!(!live.join("packs").exists());

    // A read-only store has no thread, whatever its options say.
    let st = Store::open(&d, Options { read_only: true, pack_after: Some(Duration::from_secs(1)), ..quiet() }).unwrap();
    #[cfg(target_os = "linux")]
    assert_eq!(pack_threads(), 0);
    assert_eq!(st.pack_status().unwrap(), PackStatus::default());
    drop(st);
    std::fs::remove_dir_all(&d).unwrap();
}

/// On, with the times of the product: the store packs its old runs by itself. The thread looks once a minute and
/// lets a trace rest for an hour after its last write, so this test sets the two times of the thread (the switches
/// of `testing`), and nothing else. Then: the texts read as written, the status counts the pack, and with the option
/// off again the pack stays readable and no new one is made.
#[test]
fn on_packs_the_old_runs_and_off_again_keeps_them_readable() {
    use magpiedb::testing;
    use std::sync::atomic::Ordering::Relaxed;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    testing::PACK_PERIOD_MS.store(20, Relaxed);
    for (at, n) in testing::PACK_THREAD.iter().zip([0, 1, 256 << 10, 1]) {
        at.store(n, Relaxed);
    }
    let d = dir("on");
    let old = 1_600_000_000_000;
    let st = Store::open(&d, Options { pack_after: Some(Duration::from_secs(7 * 86_400)), ..quiet() }).unwrap();
    st.write(spans(30, old)).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut fresh = spans(3, now);
    fresh.iter_mut().for_each(|s| s.trace_id = "fresh".into());
    st.write(fresh).unwrap();
    st.commit().unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(30);
    let status = loop {
        let status = st.pack_status().unwrap();
        // (The store shows a pack at its swap, and the job counts itself as done a moment after it.)
        if status.rows_live == 30 && status.jobs_done >= 1 {
            break status;
        }
        assert!(std::time::Instant::now() < end, "the store did not pack its old runs: {status:?}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.packs >= 1 && status.bytes > 0 && status.jobs_done >= 1 && status.rows_dead == 0 && status.last_pack_ms.is_some(), "{status:?}");
    testing::pack_rule(&st).unwrap();
    for (i, want) in spans(30, old).iter().enumerate() {
        let got = st.get_span(&want.trace_id, &want.span_id).unwrap().unwrap();
        assert_eq!((&got.input, &got.output), (&want.input, &want.output), "span {i}");
    }
    // The spans of now are not packed.
    assert_eq!(testing::pack_text_left(&st).unwrap()[2], 3);
    st.close().unwrap();
    let live = internals::live_folder(&d).unwrap();
    assert!(std::fs::read_dir(live.join("packs")).unwrap().count() >= 1);

    // Off again: the packs are read, and none is made.
    let packs = status.packs;
    let st = Store::open(&d, quiet()).unwrap();
    st.write(spans(6, old + 5 * 86_400_000).into_iter().map(|mut s| { s.trace_id = format!("later-{}", s.trace_id); s }).collect::<Vec<_>>()).unwrap();
    st.commit().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let after = st.pack_status().unwrap();
    assert_eq!((after.packs, after.rows_live, after.jobs_done), (packs, 30, 0), "{after:?}");
    assert_eq!(st.get_span("t0", "s0").unwrap().unwrap().input, "a made-up question number 0");
    assert_eq!(st.span_count(), 39);
    st.close().unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}
