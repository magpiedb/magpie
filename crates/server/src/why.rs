//! "Why?" (ANU-135, `magpiedb::Store::why_traces`): POST /v1/traces/why and the MCP tool `why_traces`.
//!
//! One question can read two thousand runs of each group, with half of the CPUs and up to some hundred MB, and the
//! engine answers one at a time per process. So the server has its own places for them, apart from the other queries:
//! one runs, `WAITING` wait, and the rest get a 429 at once (`BUSY`, with `Retry-After`). When the client goes away (the
//! user leaves the page, or asks another question), the work ends and the place is free. It takes no place of a write,
//! and none of the MCP tool calls.
//!
//! The memory of a question: `--why-memory-mb`, or a quarter of what the container or the machine has, at most
//! `MOST_MEMORY`. A question that needs more answers on a sample of the runs, and says so.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use axum::http::StatusCode;
use magpiedb::internals::{with_why_limits, WhyLimits};
use magpiedb::{Error, WhyAnswer, WhyQuery};
use tokio::sync::Semaphore;

use crate::{Failure, Server};

/// Questions that wait while one runs.
const WAITING: usize = 3;

static PLACES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1 + WAITING)));

/// The most memory of one question when `--why-memory-mb` is left out: the bound of the engine and the part of it that
/// counting the words takes on top (a quarter).
const MOST_MEMORY: u64 = WhyLimits::DEFAULT.memory_bytes as u64 / 4 * 5;

/// The memory of one question on a machine or in a container with `total` bytes.
pub(crate) fn memory_of(total: Option<u64>) -> u64 {
    total.map_or(MOST_MEMORY, |t| (t / 4).clamp(32 << 20, MOST_MEMORY))
}

/// True when it is dropped: the client went away, or it has its answer.
struct Gone(Arc<AtomicBool>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Asks the request's store, in a place of its own.
pub(crate) async fn ask(srv: &Server, tenant: Option<String>, q: WhyQuery) -> Result<Result<WhyAnswer, Error>, Failure> {
    let place = PLACES.clone().try_acquire_owned().map_err(|_| (StatusCode::TOO_MANY_REQUESTS, busy()))?;
    let gone = Gone(Arc::default());
    let (off, limits) = (gone.0.clone(), WhyLimits { memory_bytes: (srv.why_memory / 5 * 4) as usize, ..WhyLimits::DEFAULT });
    srv.query(tenant, move |s| {
        let _place = &place;
        with_why_limits(limits, || s.why_traces_unless(&q, &off))
    })
    .await
}

fn busy() -> String {
    format!("BUSY: one question of this kind runs and {WAITING} wait; ask again in a few seconds")
}

/// No question runs or waits (tests).
#[doc(hidden)]
pub fn every_place_is_free() -> bool {
    PLACES.available_permits() == 1 + WAITING
}

/// Takes every place (tests): the next question is refused.
#[doc(hidden)]
pub fn hold_every_place() -> tokio::sync::OwnedSemaphorePermit {
    PLACES.clone().try_acquire_many_owned(1 + WAITING as u32).expect("no question runs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_takes_a_quarter_of_a_small_machine() {
        assert_eq!(MOST_MEMORY, 960 << 20);
        assert_eq!([memory_of(Some(1 << 30)), memory_of(Some(64 << 30)), memory_of(None)], [256 << 20, MOST_MEMORY, MOST_MEMORY]);
        assert_eq!(memory_of(Some(1 << 20)), 32 << 20);
    }
}
