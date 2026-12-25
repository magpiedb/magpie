//! Gives freed memory back to the system once the server rests after big answers or big bodies (F193).
//!
//! glibc keeps what a thread freed for the next use. After 16 answers of 100 MB at once the server held 1.8 GB and
//! used 0.14 GB. `magpiedb::internals::give_back` (`malloc_trim`) hands the free pages over. Only the binary starts
//! this (`run`): a program that embeds the server owns its allocator. Another allocator: no task at all.
//!
//! The rule: the connections count their bytes (`moved`). After `BIG` of them the task wakes, waits for a second with
//! no byte at all, and trims once. A trim holds the lock of each arena of the allocator while it empties it, and a
//! request that needs that arena waits (F193: tens of milliseconds with 225 MB in one arena). So there is no
//! trim under steady traffic: that server keeps the memory and uses it again. With no big traffic the task never wakes.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// So many bytes, in and out, before a trim is worth its work.
const BIG: u64 = 64 << 20;
/// Between two looks once `BIG` went over: with no byte between them, the server rests.
const LOOK: Duration = Duration::from_secs(1);
/// Never two trims closer than this: the next big answer has to fetch its pages again.
const GAP: Duration = Duration::from_secs(10);

/// The bytes since the last trim.
static BYTES: AtomicU64 = AtomicU64::new(0);
static WAKE: Notify = Notify::const_new();

/// `n` bytes came in or went out.
pub(crate) fn moved(n: usize) {
    if count(&BYTES, n as u64) {
        WAKE.notify_one();
    }
}

/// Adds to the count. True for the one call that reaches `BIG`.
fn count(bytes: &AtomicU64, n: u64) -> bool {
    let before = bytes.fetch_add(n, Relaxed);
    before < BIG && before + n >= BIG
}

/// When to trim. The counts and the clock come from the caller.
#[derive(Default)]
struct Policy {
    /// The count at the last look.
    bytes: u64,
    last_trim: Option<Instant>,
}

impl Policy {
    /// A look, one `LOOK` after the one before. True: trim now.
    fn look(&mut self, bytes: u64, now: Instant) -> bool {
        let rests = std::mem::replace(&mut self.bytes, bytes) == bytes;
        let trim = rests && self.last_trim.is_none_or(|t| now - t >= GAP);
        if trim {
            *self = Policy { bytes: 0, last_trim: Some(now) };
        }
        trim
    }
}

/// The task of the binary: runs until the process ends.
pub async fn run() {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) {
        return; // `give_back` does nothing here
    }
    let mut policy = Policy::default();
    loop {
        WAKE.notified().await;
        while !policy.look(BYTES.load(Relaxed), Instant::now()) {
            tokio::time::sleep(LOOK).await;
        }
        BYTES.store(0, Relaxed); // before the trim: what goes over while it runs counts for the next one
        // On a thread that may block, and one at a time.
        let _ = tokio::task::spawn_blocking(magpiedb::internals::give_back).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn only_the_call_that_reaches_the_size_wakes_the_task() {
        let bytes = AtomicU64::new(0);
        assert!(!count(&bytes, 0) && !count(&bytes, BIG - 1), "under the size: the server stays asleep");
        assert!(count(&bytes, 1), "the size is reached");
        assert!(!count(&bytes, 1) && !count(&bytes, 3 * BIG), "it is awake already");
        bytes.store(0, Relaxed);
        assert!(count(&bytes, 5 * BIG), "again after a trim, also in one step");
    }

    #[test]
    fn it_trims_after_a_second_with_no_byte_and_never_under_traffic() {
        let (t, mut p) = (Instant::now(), Policy::default());
        assert!(!p.look(BIG, t), "the first look has nothing to compare with");
        let mut n = BIG;
        for i in 1..=3600 {
            n += 1; // one byte a second, for an hour
            assert!(!p.look(n, t + S * i), "traffic in second {i}");
        }
        assert!(p.look(n, t + S * 3601), "a second with no byte");
    }

    #[test]
    fn two_trims_are_never_closer_than_the_gap() {
        let (t, mut p) = (Instant::now(), Policy::default());
        assert!(!p.look(BIG, t));
        assert!(p.look(BIG, t + S));
        // The next burst comes at once. It has the same count: still a first look.
        assert!(!p.look(BIG, t + 2 * S));
        for i in 3..11 {
            assert!(!p.look(BIG, t + S * i), "second {i} is within the gap");
        }
        assert!(p.look(BIG, t + S * 11), "the gap is over");
        // Long after the gap a burst needs its quiet second again, also with the count of the burst before.
        assert!(!p.look(BIG, t + S * 100));
        assert!(p.look(BIG, t + S * 101));
    }
}
