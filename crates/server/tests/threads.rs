//! The threads of open stores (ANU-88, ANU-51): `threads::store_threads()` (8 for a tenant store: its writer, and
//! for each of its two indexes an indexing worker, a segment updater and its merge threads, 2 and 1) is what the
//! tenants' router counts for a store before it opens one, and the search pool of the process (one thread for each
//! CPU up to 8) starts once, with the first store. The numbers are measured here, on the code of this build. ONE test
//! in this file: it counts the threads of its process, and another test in the process would change the count.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::time::{Duration, Instant};

use magpie_server::threads::{self, store_threads, tenant_options, Limit, TENANT_MERGE_THREADS};
use magpiedb::internals::{search_pool_running, search_threads};
use magpiedb::{Durability, Options, Span, Store};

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

/// Opens `n` stores with `opts`, writes and commits one span in each, and checks the threads of the process: `held`
/// more than `before` while they are open, also after the commits, and `after` more once they are closed.
fn open_write_close(dir: &std::path::Path, name: &str, n: u64, opts: &Options, before: u64, held: u64, after: u64) {
    let stores: Vec<Store> = (0..n).map(|i| Store::open(dir.join(format!("{name}-{i}")), opts.clone()).unwrap()).collect();
    let open = settled();
    assert_eq!(open - before, held, "{name}: {n} open stores and the pool hold {} threads; change magpiedb::internals::store_threads and the guide (limits.md, operations.md)", open - before);
    // After a write and its commit, and when its merges have ended: the same. (A commit ends one thread and starts
    // one; a segment that is written has one more thread while it is written.)
    for (i, s) in stores.iter().enumerate() {
        s.write(vec![Span::new(format!("t{i}"), "s", "model_generation", 4_000_000)]).unwrap();
        s.commit().unwrap();
    }
    assert_eq!(settled() - before, held, "{name}: after a commit");
    for s in stores {
        s.close().unwrap();
    }
    assert_eq!(settled() - before, after, "{name}: a closed store holds no thread");
}

#[test]
fn an_open_store_holds_its_threads() {
    let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    // A tenant store: 1 + (1 + 1 + 2) + (1 + 1 + 1).
    let per = store_threads();
    assert_eq!((per, TENANT_MERGE_THREADS), (8, 2));
    let pool = search_threads() as u64;
    assert_eq!(pool, cpus.min(8) as u64);
    assert!(!search_pool_running(), "no store was open in this process");
    assert_eq!(threads::pool_to_start(), pool);
    let dir = std::env::temp_dir().join(format!("magpie-server-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    // 32 tenant stores with the options of the binary (`main.rs`, through `Tenants::new`): 8 threads each, and the
    // search pool once. The pool stays when they close: the process keeps it for the next store.
    let tenant = tenant_options(Options { durability: Durability::Os, writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..Options::default() });
    assert_eq!(magpiedb::internals::store_threads(&tenant) as u64, per);
    let before = settled();
    open_write_close(&dir, "tenant", 32, &tenant, before, pool + 32 * per, pool);
    assert!(search_pool_running());
    assert_eq!(threads::pool_to_start(), 0);

    // A store with the defaults (one store in a process): the merge threads of the span index are a quarter of the
    // CPUs, at least 4 and at most 16, those of its traces index half of that.
    let default = Options { durability: Durability::Os, ..Options::default() };
    let merges = (cpus / 4).clamp(4, 16) as u64;
    let per_default = magpiedb::internals::store_threads(&default) as u64;
    assert_eq!(per_default, 1 + (1 + 1 + merges) + (1 + 1 + merges / 2));
    let before = settled();
    open_write_close(&dir, "default", 8, &default, before, 8 * per_default, 0);

    // Merge threads set by the caller: 6 and 3, and out of range counts as 1 or 64.
    for (asked, spans) in [(6, 6), (0, 1), (1000, 64)] {
        let opts = Options { merge_threads: Some(asked), ..default.clone() };
        let per = magpiedb::internals::store_threads(&opts) as u64;
        assert_eq!(per, 1 + (1 + 1 + spans) + (1 + 1 + (spans / 2).max(1)), "{asked}");
        let before = settled();
        open_write_close(&dir, &format!("merges-{asked}"), 2, &opts, before, 2 * per, 0);
    }

    // The router's count of stores that fit under a limit is the count that is measured: with 64 tenant stores
    // open, the threads in use (the limit's `used`) leave room for exactly `stores` more.
    let limit = Limit { used: settled(), max: 6144, what: "test" };
    let fit = limit.stores(limit.used);
    assert_eq!(fit, (6144 - limit.reserve() - limit.used) / per, "the pool runs: it is not counted again");
    let stores: Vec<Store> = (0..64).map(|i| Store::open(dir.join(format!("many-{i}")), tenant.clone()).unwrap()).collect();
    let now = Limit { used: settled(), ..limit };
    assert_eq!(now.used - limit.used, 64 * per);
    assert_eq!(now.stores(now.used), fit - 64);
    for s in stores {
        s.close().unwrap();
    }
    assert_eq!(settled(), limit.used);
    std::fs::remove_dir_all(&dir).unwrap();
}
