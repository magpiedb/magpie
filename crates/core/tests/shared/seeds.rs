//! A test over many seeds that have nothing in common (each makes its own stores): they run on four threads, not one
//! after the other. The test switches of `magpiedb::testing` that are cells of a thread stay with their seed: `run` sets
//! them.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

/// `run` for each seed from 0 to `seeds`, and what each gave, in the order of the seeds. A panic of one fails the test.
pub fn each_seed<T: Send>(seeds: u64, run: impl Fn(u64) -> T + Sync) -> Vec<T> {
    let (next, out) = (AtomicU64::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, Relaxed);
                if seed >= seeds {
                    return;
                }
                let got = run(seed);
                out.lock().unwrap().push((seed, got));
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_by_key(|(seed, _)| *seed);
    out.into_iter().map(|(_, got)| got).collect()
}
