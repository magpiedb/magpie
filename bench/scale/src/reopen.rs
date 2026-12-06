//! `magpie-scale reopen`: the time to open a kept store again (`--name` of a run kept with `--keep`, or `--store
//! DIR`). First as its writer, with the default options (what a restarted server does: the write log is read and
//! applied, the indexes are opened, the lock is taken), then read-only (what a reader does). Each open is timed
//! up to the first answer: the span and trace counts, which the caller compares with the truth of the run.
//! The close of the writer is timed apart (it waits for merges that the store starts). Nothing is written but what
//! the writer's open and close write themselves. For a cold open, empty the OS cache first (Linux: `sync; echo 3 >
//! /proc/sys/vm/drop_caches`, as root): the tool cannot do that itself.

use std::path::Path;
use std::time::Instant;

use magpiedb::{Options, Store};
use serde_json::{json, Value};

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

pub fn run(dir: &Path) -> Result<Value, String> {
    if !dir.join("meta.json").exists() {
        return Err(format!("no store at {}", dir.display()));
    }
    let t = Instant::now();
    let w = Store::open(dir, Options { pieces: crate::pieces(), ..Options::default() }).map_err(|e| format!("open as writer: {e}"))?;
    let (w_spans, w_traces) = (w.span_count(), w.trace_count());
    let w_open = ms(t);
    let t = Instant::now();
    w.close().map_err(|e| format!("close of the writer: {e}"))?;
    let w_close = ms(t);

    let t = Instant::now();
    let r = Store::open(dir, Options { read_only: true, ..Options::default() }).map_err(|e| format!("open read-only: {e}"))?;
    let (r_spans, r_traces) = (r.span_count(), r.trace_count());
    let r_open = ms(t);
    drop(r);

    Ok(json!({
        "writer": {"open_ms": w_open, "close_ms": w_close, "spans": w_spans, "traces": w_traces},
        "read_only": {"open_ms": r_open, "spans": r_spans, "traces": r_traces},
        "same_counts": w_spans == r_spans && w_traces == r_traces,
        // the most memory the process held, the pages of mapped store files included (`getrusage`)
        "peak_rss_mb": crate::peak_rss() >> 20,
        "pass": w_spans == r_spans && w_traces == r_traces,
    }))
}
