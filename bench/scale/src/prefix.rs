//! `magpie-scale prefix`: the checks of `run` on a load that was stopped before its end (killed, or stopped for
//! time). The store then holds the first K spans of the generator stream of the run's flags: the load writes whole
//! traces in order, and an open applies the write log of every write that returned. This tool makes the truth of
//! exactly those K spans (the same generator, the same flags and `--seed`; `--spans` is the count of the stopped
//! run, which places the spans in time), then checks the counts and runs the same checked queries and mix as `run`.
//!
//! The truth of hundreds of millions of spans takes the generator an hour on one core, so it can start while the
//! load runs: with `--follow LOG --pid P` it reads the load's progress lines (`[ ...s] spans N ...`) and stays
//! 20 M spans behind them. When process P is gone it opens the store as its writer (the first open after the stop:
//! the write log is applied; timed), reads K, generates on to exactly K, and runs the checks read-only.
//! If the load's result file (`--load-out`) exists, the load ended by itself: nothing to do, exit 0.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use magpiedb::{Options, Span, Store};
use serde_json::{json, Value};

use crate::gen::Gen;
use crate::{queries, truth_summary, Cli, MB};

const BEHIND: u64 = 20_000_000;

/// The last progress count in the load's log: the number after `spans` in its last line that has one.
fn progress(log: &Path) -> u64 {
    let Ok(mut f) = std::fs::File::open(log) else { return 0 };
    let len = f.metadata().map_or(0, |m| m.len());
    let mut tail = String::new();
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(64 << 10)));
    let _ = f.read_to_string(&mut tail);
    tail.lines().rev().find_map(|l| {
        let mut w = l.split_whitespace();
        while let Some(x) = w.next() {
            if x == "spans" {
                return w.next().and_then(|n| n.parse::<u64>().ok());
            }
        }
        None
    }).unwrap_or(0)
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

pub fn run(cli: &Cli, follow: Option<&Path>, pid: Option<i32>, load_out: Option<&Path>) -> Result<(Value, bool), String> {
    let dir = cli.dir();
    let mut g = Gen::new(&cli.gen_cfg());
    let mut buf: Vec<Span> = Vec::new();
    let t_gen = Instant::now();
    // generate whole traces while the stream is under `limit`; false when the stream ended
    let mut upto = |g: &mut Gen, limit: u64| -> bool {
        while g.truth.spans < limit {
            if !g.next_trace(&mut buf) {
                return false;
            }
        }
        true
    };
    if let (Some(log), Some(pid)) = (follow, pid) {
        while alive(pid) {
            let target = progress(log).saturating_sub(BEHIND);
            upto(&mut g, target);
            std::thread::sleep(Duration::from_secs(5));
        }
        eprintln!("prefix: process {pid} is gone; the generator is at {} spans", g.truth.spans);
    }
    if load_out.is_some_and(|p| p.exists()) {
        return Ok((json!({"note": "the load wrote its result: it ended by itself, nothing to check here", "pass": true}), true));
    }
    if !dir.join("meta.json").exists() {
        return Err(format!("no store at {}", dir.display()));
    }

    // The first open after the stop, as the writer: the write log is applied.
    let t = Instant::now();
    let w = Store::open(&dir, Options { pieces: crate::pieces(), ..Options::default() }).map_err(|e| format!("open as writer after the stop: {e}"))?;
    let (k, k_traces) = (w.span_count(), w.trace_count());
    let open_ms = ms(t);
    let t = Instant::now();
    w.close().map_err(|e| format!("close of the writer: {e}"))?;
    let close_ms = ms(t);
    eprintln!("prefix: the store holds {k} spans, {k_traces} traces (open as writer {open_ms} ms, close {close_ms} ms)");
    if g.truth.spans > k {
        return Err(format!("the generator passed the store: {} spans made, the store holds {k}", g.truth.spans));
    }
    upto(&mut g, k);
    let gen_s = t_gen.elapsed().as_secs_f64();
    let mut truth = std::mem::take(&mut g.truth);
    truth.finish();
    let boundary = truth.spans == k;
    eprintln!("prefix: truth of {} spans, {} traces, {:.0} s of generator", truth.spans, truth.traces, gen_s);

    let st = Store::open(&dir, Options { read_only: true, ..Options::default() }).map_err(|e| format!("open read-only: {e}"))?;
    let (spans, traces) = (st.span_count(), st.trace_count());
    let counts_ok = boundary && spans == truth.spans && traces == truth.traces;
    eprintln!("store holds {spans} spans, {traces} traces; truth says {} and {}: {}", truth.spans, truth.traces, if counts_ok { "ok" } else { "MISMATCH" });
    let mut res = json!({"name": cli.name(), "flags": cli.json(), "stopped_load": {"spans": k, "traces": k_traces},
        "first_open_after_the_stop": {"open_ms": open_ms, "close_ms": close_ms},
        "truth_at_a_trace_boundary": boundary, "generator_seconds": gen_s, "truth": truth_summary(&truth),
        "counts": {"ok": counts_ok, "store_spans": spans, "store_traces": traces}});
    let mut ok = counts_ok;
    if counts_ok {
        let (q, q_ok) = queries::sequential(&st, &truth);
        res["queries"] = q;
        ok &= q_ok;
        let (c, c_ok) = queries::concurrent(&st, &truth, cli.conc_threads, cli.conc_secs);
        res["concurrency"] = c;
        ok &= c_ok;
    }
    drop(st);
    res["peak_rss_mb"] = (crate::peak_rss() / MB).into();
    res["ok"] = ok.into();
    Ok((res, ok))
}
