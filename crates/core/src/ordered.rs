//! Work side by side with the results in order, in a fixed amount of memory (ANU-131, D604): the import of
//! `magpie-server`, and the rebuild of an upgrade in place (`store/upgrade.rs`).
//!
//! One thread reads the items, some threads work on them, and the caller takes the results: item after item, and of
//! one item in the order it gave them. So the report of an import, the winner of two copies of a span, and the order
//! of the writes are those of one thread.
//!
//! **The memory.** Everything that waits is counted in bytes (`State::held`): an item from the time it is read until
//! its last result is taken, and what its work says it needs more (`Out::room`) until the result after it is taken.
//! A thread that would go over the limit waits. The item whose results the caller takes now does not wait for the
//! others (they wait for it), only until its own results before are taken. So the work always goes on, and the most
//! at once is the limit and one `room` more.

use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};

#[derive(Default)]
struct State {
    held: u64,
    /// The number of the item whose results the caller takes now.
    turn: u64,
    stop: bool,
}

#[derive(Default)]
struct Gate {
    state: Mutex<State>,
    moved: Condvar,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes `bytes` as soon as `free` says so.
    fn take(&self, bytes: u64, free: impl Fn(&State) -> bool) {
        let mut s = self.lock();
        while !s.stop && !free(&s) {
            s = self.moved.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.held += bytes;
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.lock());
        self.moved.notify_all();
    }
}

/// Stops the other threads when this one ends by a panic: nobody else would give its bytes back.
struct Stop<'a>(&'a Gate);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.change(|s| s.stop = true);
        }
    }
}

/// Where the work on one item puts its results.
pub struct Out<'a, O> {
    gate: &'a Gate,
    limit: u64,
    item: u64,
    results: mpsc::Sender<(O, u64)>,
    /// The results of this item that the caller has not taken.
    waiting: Arc<AtomicU64>,
    /// The bytes of `room` since the last result.
    more: Cell<u64>,
}

impl<O> Out<'_, O> {
    /// Waits until the work may hold this many bytes more. Give the results that are ready before it.
    pub fn room(&self, bytes: u64) {
        self.gate.take(bytes, |s| s.held + bytes <= self.limit || (s.turn == self.item && self.waiting.load(Relaxed) == 0));
        self.more.set(self.more.get() + bytes);
    }

    pub fn put(&self, result: O) {
        self.waiting.fetch_add(1, Relaxed);
        // It fails only when the caller has stopped.
        let _ = self.results.send((result, self.more.take()));
    }
}

/// What the reader hands over, in the order of the items.
enum Next<O, E> {
    Item { bytes: u64, waiting: Arc<AtomicU64>, results: mpsc::Receiver<(O, u64)> },
    /// The reader failed here.
    End(E),
}

/// Takes the items of `next` with their bytes until it gives None, does `work` on each on at most `workers` threads,
/// and gives the results to `take` in the order of the items. The first error of `next` or of `take` ends it.
pub fn ordered<I: Send, O: Send, E: Send + From<io::Error>>(
    workers: usize,
    limit: u64,
    mut next: impl FnMut() -> Result<Option<(I, u64)>, E> + Send,
    work: impl Fn(I, &Out<'_, O>) + Sync,
    mut take: impl FnMut(O) -> Result<(), E>,
) -> Result<(), E> {
    let gate = Gate::default();
    let (order, items) = mpsc::channel::<Next<O, E>>();
    let (jobs, todo) = mpsc::channel::<(I, Out<'_, O>)>();
    let todo = Mutex::new(todo);
    std::thread::scope(|s| {
        let (gate, todo, work) = (&gate, &todo, &work);
        let mut started = Ok(());
        for i in 0..workers.max(1) {
            let run = move || {
                let _stop = Stop(gate);
                loop {
                    let job = todo.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok((item, out)) = job else { return };
                    if !gate.lock().stop {
                        work(item, &out);
                    }
                }
            };
            if let Err(e) = std::thread::Builder::new().name(format!("magpie-work-{i}")).spawn_scoped(s, run) {
                // The system has no more threads: the ones that run do the work.
                started = if i == 0 { Err(e) } else { Ok(()) };
                break;
            }
        }
        started?;
        let read = move || {
            let _stop = Stop(gate);
            for item in 0.. {
                let (what, bytes) = match next() {
                    Ok(Some(n)) => n,
                    Ok(None) => return,
                    Err(e) => return drop(order.send(Next::End(e))),
                };
                gate.take(bytes, |s| s.held + bytes <= limit || s.held == 0);
                if gate.lock().stop {
                    return;
                }
                let (results, rx) = mpsc::channel();
                let waiting = Arc::<AtomicU64>::default();
                let _ = order.send(Next::Item { bytes, waiting: waiting.clone(), results: rx });
                let _ = jobs.send((what, Out { gate, limit, item, results, waiting, more: Cell::new(0) }));
            }
        };
        std::thread::Builder::new().name("magpie-work-read".into()).spawn_scoped(s, read)?;
        let _stop = Stop(gate);
        let done = (|| {
            for next in items {
                let (bytes, waiting, results) = match next {
                    Next::Item { bytes, waiting, results } => (bytes, waiting, results),
                    Next::End(e) => return Err(e),
                };
                for (result, more) in results {
                    take(result)?;
                    waiting.fetch_sub(1, Relaxed);
                    gate.change(|s| s.held -= more);
                }
                gate.change(|s| (s.held, s.turn) = (s.held - bytes, s.turn + 1));
            }
            Ok(())
        })();
        gate.change(|s| s.stop = true); // after an error the others still wait
        done
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The results come in the order of the items whatever the time of each, all of them, and the bytes that wait
    /// never pass the limit and one `room`: also with items that are larger than the limit, and with results that
    /// ask for more than it.
    #[test]
    fn the_results_come_in_order_and_the_memory_holds() {
        for (limit, most_of_one) in [(1000u64, 100u64), (1000, 5000), (1, 300)] {
            let (now, peak) = (AtomicU64::new(0), AtomicU64::new(0));
            let up = |n: u64| peak.fetch_max(now.fetch_add(n, Relaxed) + n, Relaxed);
            let mut n = 0u64;
            let next = || -> Result<Option<(u64, u64)>, io::Error> {
                n += 1;
                Ok((n <= 400).then_some((n, 10)))
            };
            let work = |i: u64, out: &Out<'_, (u64, u64, u64)>| {
                if i % 7 == 0 {
                    std::thread::sleep(std::time::Duration::from_micros(300));
                }
                for part in 0..i % 4 {
                    let more = (i * 37 + part) % most_of_one;
                    out.room(more);
                    up(more);
                    out.put((i, part, more));
                }
            };
            let mut got = Vec::new();
            ordered(6, limit, next, work, |(i, part, more)| {
                now.fetch_sub(more, Relaxed);
                got.push((i, part));
                Ok(())
            })
            .unwrap();
            let want: Vec<(u64, u64)> = (1..=400).flat_map(|i| (0..i % 4).map(move |p| (i, p))).collect();
            assert_eq!(got, want, "limit {limit}");
            assert!(peak.load(Relaxed) <= limit + most_of_one, "{} of {limit} and {most_of_one}", peak.load(Relaxed));
        }
    }

    /// The items themselves count too: a caller that is slow (the writer of a rebuild) does not fill the memory with
    /// the results of threads that are fast. An item that is larger than the limit still passes, alone.
    #[test]
    fn items_that_wait_for_a_slow_caller_stay_under_the_limit() {
        for (bytes, limit, most) in [(10u64, 30u64, 30u64), (50, 30, 50)] {
            let (now, peak) = (AtomicU64::new(0), AtomicU64::new(0));
            let mut n = 0u64;
            let next = || -> Result<Option<(u64, u64)>, io::Error> {
                n += 1;
                Ok((n <= 60).then_some((n, bytes)))
            };
            let work = |i: u64, out: &Out<'_, u64>| {
                peak.fetch_max(now.fetch_add(bytes, Relaxed) + bytes, Relaxed);
                out.put(i);
            };
            let mut got = Vec::new();
            ordered(6, limit, next, work, |i| {
                std::thread::sleep(std::time::Duration::from_millis(1));
                now.fetch_sub(bytes, Relaxed);
                got.push(i);
                Ok(())
            })
            .unwrap();
            assert_eq!(got, (1..=60).collect::<Vec<u64>>());
            assert!(peak.load(Relaxed) <= most, "{} bytes at once, limit {limit}, {bytes} per item", peak.load(Relaxed));
        }
    }

    /// An error of the reader comes after the results of every item before it; an error of the caller ends all, also
    /// when the others wait for room.
    #[test]
    fn an_error_ends_it() {
        let mut n = 0;
        let mut got = Vec::new();
        let next = || {
            n += 1;
            if n > 20 { Err(io::Error::other("no more")) } else { Ok(Some((n, 10))) }
        };
        let e = ordered(4, 100, next, |i, out| out.put(i), |i| { got.push(i); Ok(()) }).unwrap_err();
        assert_eq!((e.to_string(), got), ("no more".into(), (1..=20).collect()));

        let mut n = 0;
        let next = || { n += 1; Ok(Some((n, 10))) }; // it never ends by itself
        let work = |i: u64, out: &Out<'_, u64>| { out.room(90); out.put(i) };
        let e = ordered(4, 100, next, work, |i| if i < 30 { Ok(()) } else { Err(io::Error::other("enough")) }).unwrap_err();
        assert_eq!(e.to_string(), "enough");
    }

    /// A panic of the work is the panic of the call, not a wait for ever and not a result that is missing.
    #[test]
    fn a_panic_ends_it() {
        let run = std::panic::catch_unwind(|| {
            let mut n = 0;
            let next = || -> Result<Option<(u64, u64)>, io::Error> { n += 1; Ok(Some((n, 60))) };
            ordered(3, 100, next, |i: u64, out: &Out<'_, u64>| { assert!(i != 17, "planted"); out.put(i) }, |_| Ok(()))
        });
        assert!(run.is_err());
    }
}
