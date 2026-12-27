//! The tight pack (ANU-157): the reader of ONE pack file. No store uses it yet.
//!
//! The design: `crates/core/docs/pack-design.md` (section 3 is the file format, version 1). Facts for the next
//! builder: `crates/core/docs/agent-pack.md`.
pub mod format;
pub mod read;
pub mod util;
