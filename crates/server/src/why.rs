//! "Why?" (ANU-135, `magpiedb::Store::why_traces`): POST /v1/traces/why and the MCP tool `why_traces`.
//!
//! One question can read two thousand runs of each group, with half of the CPUs and up to some hundred MB, and the
//! engine answers one at a time per process. So the server has its own places for them, apart from the other queries:
//! one runs, `WAITING` wait, and the rest get a 429 at once (`BUSY`, with `Retry-After`). A question holds its place to
//! the end of its work, also when the client goes away. It takes no place of a write, and none of the MCP tool calls.

use std::sync::{Arc, LazyLock};

use axum::http::StatusCode;
use magpiedb::{Error, WhyAnswer, WhyQuery};
use tokio::sync::Semaphore;

use crate::{Failure, Server};

/// Questions that wait while one runs.
const WAITING: usize = 3;

static PLACES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1 + WAITING)));

/// Asks the request's store, in a place of its own.
pub(crate) async fn ask(srv: &Server, tenant: Option<String>, q: WhyQuery) -> Result<Result<WhyAnswer, Error>, Failure> {
    let place = PLACES.clone().try_acquire_owned().map_err(|_| (StatusCode::TOO_MANY_REQUESTS, busy()))?;
    srv.query(tenant, move |s| {
        let _place = &place;
        s.why_traces(&q)
    })
    .await
}

fn busy() -> String {
    format!("BUSY: one question of this kind runs and {WAITING} wait; ask again in a few seconds")
}

/// Takes every place (tests): the next question is refused.
#[doc(hidden)]
pub fn hold_every_place() -> tokio::sync::OwnedSemaphorePermit {
    PLACES.clone().try_acquire_many_owned(1 + WAITING as u32).expect("no question runs")
}
