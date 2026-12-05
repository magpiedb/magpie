//! The byte accounts of gate 6 as the load needs them (the gate 6 design, 2.1: W, and the reload sublimit inside W).
//!
//! A STAND-IN. Gate 6 step 1 (another builder) writes the real accounts in `crates/core/src/piece_memory.rs`. Until the
//! two are joined, the load is written against this small interface, and only against it:
//!
//! - `Account::new(name, limit)`: an account of bytes; `Account::sub(&self, name, limit)`: a sublimit INSIDE it (a
//!   byte reserved in the sub is reserved in the parent too).
//! - `Account::reserve(&self, bytes) -> Option<Lease>`: all or nothing, on the account and every parent; `None` when
//!   one has no room (and nothing stays reserved).
//! - `Lease::grow_to(&mut self, bytes) -> bool`: the lease holds `bytes` (never shrinks here); false: no room, and the
//!   lease holds what it held. `Lease::shrink_to(&mut self, bytes)`: gives back what is over `bytes`.
//! - `Lease::leave_sub(self) -> Lease`: the same bytes, now held by the parent only: the sublimit gets them back and
//!   the parent never sees them free (no gap between a release and a reserve: the publication handoff).
//! - `Drop` of a lease gives its bytes back. A lease moves with the thing it pays for.
//! - Counters: `used`, `peak`, `limit`, `refused`.
//!
//! At the join, `piece_memory`'s types take this file's place; `load.rs` and `store.rs` use only the names above.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

/// An account of bytes (cheap to clone: all clones are one account).
#[derive(Clone)]
pub(crate) struct Account(Arc<Inner>);

struct Inner {
    #[allow(dead_code)]
    name: &'static str,
    limit: usize,
    parent: Option<Account>,
    used: AtomicUsize,
    peak: AtomicUsize,
    refused: AtomicU64,
}

impl Account {
    pub(crate) fn new(name: &'static str, limit: usize) -> Account {
        Account(Arc::new(Inner { name, limit, parent: None, used: AtomicUsize::new(0), peak: AtomicUsize::new(0), refused: AtomicU64::new(0) }))
    }

    /// A sublimit of `limit` bytes inside this account.
    pub(crate) fn sub(&self, name: &'static str, limit: usize) -> Account {
        Account(Arc::new(Inner { name, limit, parent: Some(self.clone()), used: AtomicUsize::new(0), peak: AtomicUsize::new(0), refused: AtomicU64::new(0) }))
    }

    /// A lease of `bytes`, or none (nothing reserved) when this account or a parent has no room.
    pub(crate) fn reserve(&self, bytes: usize) -> Option<Lease> {
        self.take(bytes).then(|| Lease { account: self.clone(), bytes })
    }

    pub(crate) fn used(&self) -> usize {
        self.0.used.load(Relaxed)
    }

    pub(crate) fn peak(&self) -> usize {
        self.0.peak.load(Relaxed)
    }

    #[allow(dead_code)] // the interface of step 1: read by its tests and by step 2
    pub(crate) fn limit(&self) -> usize {
        self.0.limit
    }

    #[allow(dead_code)] // the interface of step 1: read by its tests and by step 2
    pub(crate) fn refused(&self) -> u64 {
        self.0.refused.load(Relaxed)
    }

    /// Reserves `n` bytes here and in every parent, all or nothing.
    fn take(&self, n: usize) -> bool {
        if n == 0 {
            return true;
        }
        let i = &self.0;
        let mut now = i.used.load(Relaxed);
        loop {
            let Some(next) = now.checked_add(n).filter(|v| *v <= i.limit) else {
                i.refused.fetch_add(1, Relaxed);
                return false;
            };
            match i.used.compare_exchange_weak(now, next, Relaxed, Relaxed) {
                Ok(_) => break,
                Err(v) => now = v,
            }
        }
        if let Some(p) = &i.parent {
            if !p.take(n) {
                i.used.fetch_sub(n, Relaxed);
                i.refused.fetch_add(1, Relaxed);
                return false;
            }
        }
        i.peak.fetch_max(now + n, Relaxed);
        true
    }

    /// Gives `n` bytes back here and in every parent.
    fn give(&self, n: usize) {
        if n == 0 {
            return;
        }
        let old = self.0.used.fetch_sub(n, Relaxed);
        debug_assert!(old >= n, "an account gave back more than it held");
        if let Some(p) = &self.0.parent {
            p.give(n);
        }
    }
}

/// Bytes reserved in an account, given back when dropped.
pub(crate) struct Lease {
    account: Account,
    bytes: usize,
}

impl Lease {
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The lease holds at least `bytes` (all or nothing). False: no room; it holds what it held.
    pub(crate) fn grow_to(&mut self, bytes: usize) -> bool {
        if bytes <= self.bytes {
            return true;
        }
        if !self.account.take(bytes - self.bytes) {
            return false;
        }
        self.bytes = bytes;
        true
    }

    /// Gives back what is over `bytes`.
    pub(crate) fn shrink_to(&mut self, bytes: usize) {
        if bytes < self.bytes {
            self.account.give(self.bytes - bytes);
            self.bytes = bytes;
        }
    }

    /// The same bytes, held by the parent of the account only (the publication handoff: the sublimit gets them back,
    /// the parent keeps them, with no moment where they are free). A lease of an account with no parent: itself.
    pub(crate) fn leave_sub(mut self) -> Lease {
        let Some(parent) = self.account.0.parent.clone() else { return self };
        let n = std::mem::take(&mut self.bytes);
        let i = &self.account.0;
        let old = i.used.fetch_sub(n, Relaxed);
        debug_assert!(old >= n, "an account gave back more than it held");
        Lease { account: parent, bytes: n }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.account.give(self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sub_is_inside_its_parent_and_all_or_nothing() {
        let w = Account::new("W", 100);
        let r = w.sub("W.reload", 60);
        let mut a = r.reserve(50).expect("room");
        assert_eq!((r.used(), w.used()), (50, 50));
        assert!(!a.grow_to(61), "over the sublimit");
        assert_eq!((a.bytes(), r.used(), w.used()), (50, 50, 50), "a refused growth leaves nothing");
        let b = w.reserve(45).expect("room in the parent");
        assert!(!a.grow_to(56), "over the parent: 50 + 45 + 6 > 100");
        assert_eq!((a.bytes(), r.used(), w.used()), (50, 50, 95), "the sub took nothing back from a refusal of its parent");
        assert!(a.grow_to(55));
        a.shrink_to(20);
        assert_eq!((r.used(), w.used()), (20, 65));
        // The handoff: the sub gets its bytes back, the parent keeps them.
        let held = a.leave_sub();
        assert_eq!((held.bytes(), r.used(), w.used()), (20, 0, 65));
        drop(held);
        drop(b);
        assert_eq!((r.used(), w.used(), r.peak(), w.peak()), (0, 0, 55, 100));
        assert!(r.refused() >= 2 && w.refused() >= 1);
        assert!(w.reserve(101).is_none() && w.used() == 0, "a refused reserve leaves nothing");
    }
}
