//! What was accepted, and the read-back that proves every accepted span is in the store, whole and once.

use crate::client::Http;
use crate::gen::Gen;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The state of each trace number this run gave out. A request holds whole traces, so a trace has one state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum State {
    /// Never sent (or not yet).
    None = 0,
    /// The server said 2xx: every span of it must be in the store.
    Acked = 1,
    /// The server refused it (4xx, 429, an error status) on every try: no span of it may be in the store.
    Refused = 2,
    /// No answer on some try (a broken connection, a timeout, a kill) and no 2xx: it may be in the store or not.
    Unknown = 3,
}

#[derive(Default)]
pub struct Ledger {
    st: Vec<u8>,
    /// spans per trace number (most runs: one size for all)
    pub spans_of: Vec<u32>,
}

impl Ledger {
    pub fn set(&mut self, first: u64, n: u64, spans: u32, s: State) {
        let end = (first + n) as usize;
        if self.st.len() < end {
            self.st.resize(end, 0);
            self.spans_of.resize(end, 0);
        }
        for t in first as usize..end {
            self.st[t] = s as u8;
            self.spans_of[t] = spans;
        }
    }
    pub fn state(&self, t: u64) -> State {
        match self.st.get(t as usize).copied().unwrap_or(0) {
            1 => State::Acked,
            2 => State::Refused,
            3 => State::Unknown,
            _ => State::None,
        }
    }
    pub fn len(&self) -> u64 {
        self.st.len() as u64
    }
    pub fn count(&self, s: State) -> (u64, u64) {
        let mut traces = 0;
        let mut spans = 0;
        for (t, x) in self.st.iter().enumerate() {
            if *x == s as u8 {
                traces += 1;
                spans += self.spans_of[t] as u64;
            }
        }
        (traces, spans)
    }
}

/// Waits until `GET /v1/storage` shows at least `min_spans` spans (a commit is 0.5 s after a write, and later on a
/// busy machine), then for the count to hold still for 2 s. Returns the last count and the wait in ms.
pub async fn wait_committed(http: &Http, min_spans: u64, max: Duration) -> (Option<u64>, u64) {
    let t = Instant::now();
    let mut last = None;
    let mut still_since = Instant::now();
    loop {
        let n = http.get("/v1/storage").await.ok().and_then(|(_, v)| v["spans"].as_u64());
        if n != last {
            still_since = Instant::now();
            last = n;
        }
        if n.is_some_and(|n| n >= min_spans) && still_since.elapsed() >= Duration::from_secs(2) {
            return (last, t.elapsed().as_millis() as u64);
        }
        if t.elapsed() > max {
            return (last, t.elapsed().as_millis() as u64);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The fields a read-back span must have, equal to the expected ones (strings byte for byte).
const FIELDS: [&str; 13] = ["traceId", "spanId", "parentSpanId", "name", "kind", "model", "startedAt", "endedAt", "inputTokens", "outputTokens", "userId", "input", "output"];

pub fn same(got: &Value, want: &Value) -> Option<&'static str> {
    FIELDS.into_iter().find(|f| got.get(*f).unwrap_or(&Value::Null) != want.get(*f).unwrap_or(&Value::Null))
}

/// Exports every span of the store and checks it against the ledger. `expect(t, s)` is the span the store must give
/// back. Spans whose ids this generator did not make (`foreign`) are counted, not checked (a base data set).
/// `plant_wrong`: the reference of the first accepted span is changed by one byte (a planted fault: must be caught).
pub async fn read_back(http: &Http, g: &Gen, l: &Ledger, expect: &(dyn Fn(u64, u32) -> Value + Sync), plant_wrong: bool) -> Value {
    let t0 = Instant::now();
    // bit per (trace, span): every trace number of the run has room for its span count
    let mut offset = Vec::with_capacity(l.len() as usize + 1);
    let mut total = 0u64;
    for t in 0..l.len() {
        offset.push(total);
        total += l.spans_of[t as usize] as u64;
    }
    let mut seen = vec![0u64; (total as usize).div_ceil(64)];
    let planted = if plant_wrong { (0..l.len()).find(|t| l.state(*t) == State::Acked).map(|t| (t, 0u32)) } else { None };
    let (mut ours, mut foreign, mut changed, mut duplicate, mut bad_json, mut out_of_run) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut changed_fields: std::collections::BTreeMap<&'static str, u64> = Default::default();
    let mut first_changed: Option<(u64, u32)> = None;
    let res = http
        .export(&json!({}), |line| {
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                bad_json += 1;
                return;
            };
            let (Some(ti), Some(si)) = (v["traceId"].as_str(), v["spanId"].as_str()) else {
                bad_json += 1;
                return;
            };
            let Some((t, s)) = g.decode(ti, si) else {
                foreign += 1;
                return;
            };
            ours += 1;
            if t >= l.len() || s >= l.spans_of[t as usize] {
                out_of_run += 1;
                return;
            }
            let bit = offset[t as usize] + s as u64;
            let (w, b) = ((bit / 64) as usize, bit % 64);
            if seen[w] & (1 << b) != 0 {
                duplicate += 1;
            }
            seen[w] |= 1 << b;
            let mut want = expect(t, s);
            if planted == Some((t, s)) {
                want["input"] = json!(format!("{}x", want["input"].as_str().unwrap_or("")));
            }
            if let Some(f) = same(&v, &want) {
                changed += 1;
                *changed_fields.entry(f).or_default() += 1;
                first_changed.get_or_insert((t, s));
            }
        })
        .await;
    let mut missing_spans = 0u64;
    let mut missing_traces = 0u64;
    let mut refused_present = 0u64;
    let mut unknown_present = 0u64;
    let mut unknown_partial = 0u64;
    for t in 0..l.len() {
        let n = l.spans_of[t as usize] as u64;
        let have = (0..n).filter(|s| {
            let bit = offset[t as usize] + s;
            seen[(bit / 64) as usize] & (1 << (bit % 64)) != 0
        });
        let have = have.count() as u64;
        match l.state(t) {
            State::Acked if have < n => {
                missing_spans += n - have;
                missing_traces += 1;
            }
            State::Refused | State::None if have > 0 => refused_present += have,
            State::Unknown if have > 0 => {
                unknown_present += have;
                if have < n {
                    unknown_partial += 1;
                }
            }
            _ => {}
        }
    }
    let (acked_traces, acked_spans) = l.count(State::Acked);
    let ok = res.is_ok() && missing_spans == 0 && changed == 0 && duplicate == 0 && bad_json == 0 && refused_present == 0 && out_of_run == 0;
    json!({
        "ok": ok,
        "export": res.as_ref().map(|n| json!(n)).unwrap_or_else(|e| json!(e)),
        "acked_traces": acked_traces, "acked_spans": acked_spans,
        "spans_of_this_run_read": ours, "foreign_spans": foreign,
        "missing_spans": missing_spans, "missing_traces": missing_traces,
        "changed_spans": changed, "changed_fields": changed_fields, "first_changed": first_changed.map(|(t, s)| json!([t, s])),
        "duplicate_spans": duplicate, "bad_lines": bad_json, "ids_outside_the_run": out_of_run,
        "refused_or_unsent_but_present": refused_present,
        "unknown_present_spans": unknown_present, "unknown_traces_partly_present": unknown_partial,
        "planted_wrong_at": planted.map(|(t, s)| json!([t, s])),
        "read_ms": t0.elapsed().as_millis() as u64,
    })
}
