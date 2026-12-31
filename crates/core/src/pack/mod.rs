//! The tight pack for old runs (ANU-157): the reader of one pack file, its writer, and the check before a publish.
//! A store uses them through `packs.rs` and `store/pack_job.rs` when `Options::pack_after` is set.
//!
//! The design: `crates/core/docs/pack-design.md` (section 3 is the file format, version 1). Facts for the next
//! builder: `crates/core/docs/agent-pack.md` (the reader), `agent-pack-write.md` (the writer and the check),
//! `pack-join.md` (what the two had in two ways).
//!
//! `format.rs` and `util.rs` are shared. `read.rs` uses no line of `write.rs` or `check.rs`, and they none of it.
pub mod check;
pub mod format;
pub mod read;
pub mod search;
pub mod util;
pub mod write;
