//! magpie-core: an embedded store for AI-agent traces.
//!
//! One engine does three jobs (PRODUCT.md section 2): full-text search over span input and output,
//! whole-trace queries, and sums. Data lives in immutable segment files (Tantivy) under one directory.
//!
//! The store keeps one summary per trace up to date (trace.rs), so most trace queries read one document per
//! trace. Spans can be replaced (`Store::upsert`), and scores can be added at any time (`Store::write_scores`).
//!
//! ```no_run
//! use magpie_core::{Store, Options, Span, Filter, Text};
//! let store = Store::open("traces", Options::default())?;
//! store.write(vec![Span::new("trace-1", "span-1", "agent_run", 1_700_000_000_000)])?;
//! store.commit()?;
//! let n = store.count(&Filter { text: Some(Text::words("refund")), ..Default::default() })?;
//! # Ok::<(), magpie_core::Error>(())
//! ```

mod dir;
mod merge;
mod query;
mod rollup;
mod score;
mod span;
mod store;
mod tokenizer;
mod trace;
mod wal;

pub use query::{
    Filter, GroupBy, GroupKey, GroupRow, Metric, ScoreFilter, Sort, SpanRef, StrField, Text, TraceFilter, TraceList, TraceQuery, TraceRef,
};
pub use score::Score;
pub use span::{Span, Status};
pub use store::{Compression, Durability, Options, Store};
#[doc(hidden)]
pub use store::testing;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("index: {0}")]
    Index(#[from] tantivy::TantivyError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid span: {0}")]
    InvalidSpan(String),
    #[error("invalid query: {0}")]
    InvalidQuery(String),
    #[error("store is read-only")]
    ReadOnly,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
