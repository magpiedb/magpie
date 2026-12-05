//! The threads of one open store (ANU-88): `threads::STORE_THREADS` is what the tenants' router counts for a store
//! before it opens one, so the number is measured here, on the code of this build. ONE test in this file: it counts
//! the threads of its process, and another test in the process would change the count.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::time::{Duration, Instant};

use magpie_server::threads::{self, STORE_THREADS};
use magpiedb::{Durability, Options, Span, Store};

const STORES: u64 = 8;

/// Threads of the process, when the count has been the same for 200 ms (a thread that ended is gone a moment later).
fn settled() -> u64 {
    let until = Instant::now() + Duration::from_secs(20);
    let (mut last, mut since) = (threads::now().expect("the threads of this process"), Instant::now());
    while since.elapsed() < Duration::from_millis(200) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
        let now = threads::now().unwrap();
        if now != last {
            (last, since) = (now, Instant::now());
        }
    }
    last
}

#[test]
fn an_open_store_holds_its_threads() {
    let dir = std::env::temp_dir().join(format!("magpie-server-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // The options of a tenant's store in the binary (`main.rs`), and the defaults: the count is the same.
    for (name, opts) in [
        ("tenant", Options { durability: Durability::Os, writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..Options::default() }),
        ("default", Options { durability: Durability::Os, ..Options::default() }),
    ] {
        let before = settled();
        let stores: Vec<Store> = (0..STORES).map(|i| Store::open(dir.join(format!("{name}-{i}")), opts.clone()).unwrap()).collect();
        let open = settled();
        assert_eq!(open - before, STORES * STORE_THREADS, "{name}: {STORES} open stores hold {} threads; change threads::STORE_THREADS and the guide (limits.md, operations.md)", open - before);
        // After a write and its commit, and when its merges have ended: the same. (A commit ends one thread and
        // starts one; a segment that is written has one more thread while it is written.)
        for (i, s) in stores.iter().enumerate() {
            s.write(vec![Span::new(format!("t{i}"), "s", "model_generation", 4_000_000)]).unwrap();
            s.commit().unwrap();
        }
        assert_eq!(settled() - before, STORES * STORE_THREADS, "{name}: after a commit");
        for s in stores {
            s.close().unwrap();
        }
        assert_eq!(settled(), before, "{name}: a closed store holds no thread");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
