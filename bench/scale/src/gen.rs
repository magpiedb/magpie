//! Deterministic fake agent traces, generated in process, with the true answers of the 8 SPEC queries
//! (plus Q9, Q10, Q11, and Q13, Q14, Q18, Q19 of SPEC) computed while generating. Nothing is kept except small
//! top-N lists, sums per hour, user and model, and counts per duration.

use std::collections::{BTreeMap, HashMap, HashSet};

use magpiedb::{Span, Status};
use serde::Serialize;

pub const END_MS: i64 = 1_793_491_200_000; // 2026-11-01T00:00:00Z, same as bench/gen.mjs
pub const WINDOW_MS: i64 = 30 * 86_400_000;
pub const AGG_FROM: i64 = END_MS - 7 * 86_400_000;
/// Q11: Q6 on a window that starts and ends off the hour (20 min 34.567 s after one, 39 min 5.678 s before one),
/// so saved sums need the spans for the two edges (magpiedb rollup.rs).
pub const Q11_FROM: i64 = AGG_FROM + 1_234_567;
pub const Q11_TO: i64 = END_MS - 86_400_000 - 2_345_678;
pub const RARE: &str = "zqrareword";
pub const COMMON: &str = "zqcommonword";
pub const PHRASE: &str = "zqalpha zqbeta zqgamma";
pub const DECOY: &str = "zqgamma zqbeta zqalpha";
pub const Q5_USER: &str = "user_0";
pub const MODELS: [&str; 6] = ["gpt-6-luna", "claude-opus-5-5", "gemini-4-pro", "gpt-6-mini", "claude-sonnet-5-5", "llama-5-70b"];
pub const Q7_MODEL: &str = MODELS[0];
/// Q20: traces with no span of this model.
pub const Q20_MODEL: &str = MODELS[3];
/// Q20: the cost limit of a trace is this many nano-dollars for each byte of mean span size and each span of the
/// mean trace (`Truth::q20_cost_min`): about one trace in six costs that much or more, at 1 KB and at 25 KB spans
/// (with the failed traces, Q20 matches about a fifth of all traces).
pub const Q20_NANOS_PER_BYTE_AND_SPAN: u64 = 1000;
const TOOLS: [&str; 5] = ["search_docs", "run_db", "send_email", "fetch_url", "read_file"];
const SERVICES: [&str; 8] = ["svc-api", "svc-worker", "svc-chat", "svc-batch", "svc-voice", "svc-admin", "svc-eval", "svc-sync"];
const ENVS: [&str; 5] = ["prod", "prod", "prod", "staging", "dev"];
const NTAGS: u64 = 12;

pub const F_RARE: u8 = 1;
pub const F_COMMON: u8 = 2;
pub const F_PHRASE: u8 = 4;
pub const F_DECOY: u8 = 8;

pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

pub fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    #[inline]
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        mix64(self.0)
    }
    #[inline]
    pub fn f64(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    #[inline]
    pub fn below(&mut self, n: u64) -> u64 {
        ((self.next() as u128 * n as u128) >> 64) as u64
    }
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    pub fn exp1(&mut self) -> f64 {
        -(1.0 - self.f64()).ln()
    }
}

/// The needles in one text, read from the text itself. All needles contain a `q`, and the vocabulary and every
/// fixed string of the generator have no `q`, so `memchr('q')` finds every candidate. A needle counts only as a
/// whole word (the same rule as the store's tokenizer: runs of letters and digits).
pub fn needles(s: &str) -> u8 {
    let b = s.as_bytes();
    let (mut flags, mut from) = (0u8, 0usize);
    let word_end = |mut e: usize| {
        while e < b.len() && b[e].is_ascii_alphanumeric() {
            e += 1;
        }
        e
    };
    while let Some(p) = s[from..].find('q') {
        let q = from + p;
        from = q + 1;
        if q == 0 || b[q - 1] != b'z' || (q >= 2 && b[q - 2].is_ascii_alphanumeric()) {
            continue;
        }
        let st = q - 1;
        let e = word_end(q + 1);
        let multi = |phrase: &str| s[st..].starts_with(phrase) && word_end(st + phrase.len()) == st + phrase.len();
        match &s[st..e] {
            RARE => flags |= F_RARE,
            COMMON => flags |= F_COMMON,
            "zqalpha" if multi(PHRASE) => flags |= F_PHRASE,
            "zqgamma" if multi(DECOY) => flags |= F_DECOY,
            _ => {}
        }
    }
    flags
}

/// The best 50 by (time descending, id ascending).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Top50(pub Vec<(i64, String)>);

impl Top50 {
    fn better(a: (i64, &str), b: (i64, &str)) -> bool {
        a.0 > b.0 || (a.0 == b.0 && a.1 < b.1)
    }
    pub fn push(&mut self, ts: i64, id: &str) {
        if self.0.len() == 50 {
            let l = self.0.last().unwrap();
            if !Self::better((ts, id), (l.0, &l.1)) {
                return;
            }
        }
        let pos = self.0.partition_point(|x| Self::better((x.0, &x.1), (ts, id)));
        self.0.insert(pos, (ts, id.to_string()));
        self.0.truncate(50);
    }
    pub fn ids(&self) -> Vec<String> {
        self.0.iter().map(|x| x.1.clone()).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Truth {
    pub spans: u64,
    pub traces: u64,
    /// Bytes of input + output of all spans.
    pub raw_bytes: u64,
    pub q1_rare_spans: u64,
    pub q2_common_spans: u64,
    pub q2_newest50: Top50,
    pub q3_phrase_spans: u64,
    pub decoy_spans: u64,
    /// The 20 traces with the smallest fnv(trace_id): (hash, trace_id, spans, input+output bytes).
    pub q4_traces: Vec<(u64, String, u64, u64)>,
    pub q5_traces: u64,
    pub q5_newest50: Top50,
    /// model -> (spans, total tokens), model_generation spans with started_at >= AGG_FROM.
    pub q6_by_model: BTreeMap<String, (u64, u64)>,
    /// Same, for Q11_FROM <= started_at < Q11_TO.
    pub q11_by_model: BTreeMap<String, (u64, u64)>,
    pub q7_traces: u64,
    pub q7_newest50: Top50,
    pub q8_spans: u64,
    pub q9_traces: u64,
    pub q9_newest50: Top50,
    pub q10_newest50: Top50,
    /// Q13: sessions whose start (their earliest trace start) is in [AGG_FROM, END_MS), and the newest 50 of them.
    pub q13_sessions: u64,
    pub q13_newest50: Vec<Session>,
    /// Q14: model -> (spans, p50, p95, p99) of the duration (ms) of model_generation spans with started_at >= AGG_FROM.
    /// Nearest rank: the value at rank ceil(p/100 x n) of the sorted durations.
    pub q14_by_model: BTreeMap<String, (u64, i64, i64, i64)>,
    /// Q18: the 10 users with the highest cost (nano-dollars) of spans with started_at >= AGG_FROM; ties by user id.
    pub q18_top10: Vec<(String, u64)>,
    /// Q19: hour start -> (spans, errors, tokens, nano-dollars) of model_generation spans with environment "prod" and
    /// AGG_FROM <= started_at < END_MS.
    pub q19_hours: BTreeMap<i64, (u64, u64, u64, u64)>,
    /// Q20 (SPEC): traces that failed (a span has an error) or cost `q20_cost_min` nano-dollars or more, and that
    /// have no span of the model Q20_MODEL: the count and the newest 50.
    pub q20_cost_min: u64,
    pub q20_traces: u64,
    pub q20_newest50: Top50,
    /// Q21a (SPEC): (hour start, model, spans, nano-dollars) of model_generation spans with AGG_FROM <= started_at <
    /// END_MS, by hour, then model.
    pub q21_cells: Vec<(i64, String, u64, u64)>,
    #[serde(skip)]
    pub acc: Acc,
}

/// Q13: one row of the session list.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Session {
    pub id: String,
    pub start: i64,
    pub traces: u64,
    /// First 100 characters of the root input of the earliest trace (start, then trace id).
    pub first_input: String,
    /// First 100 characters of the root output of the latest trace (start descending, then trace id).
    pub last_output: String,
    pub tokens: u64,
    pub cost_nanos: u64,
    pub errors: u64,
    #[serde(skip)]
    pub first: (i64, String),
    #[serde(skip)]
    pub last: (i64, String),
}

/// What the new truth needs while generating; turned into the fields above by `Truth::finish`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Acc {
    session: Option<Session>,
    durations: BTreeMap<String, BTreeMap<i64, u64>>,
    cost_by_user: HashMap<u64, u64>,
    cells: BTreeMap<(i64, &'static str), (u64, u64)>,
    finished: bool,
}

pub const PREVIEW_CHARS: usize = 100;
pub const Q19_ENV: &str = "prod";
pub const HOUR_MS: i64 = 3_600_000;

/// Nano-dollars of a span, as the store keeps them (magpiedb `Span::cost_nanos`).
pub fn cost_nanos(s: &Span) -> u64 {
    s.cost.map_or(0, |c| (c * 1e9).round() as u64)
}

pub fn preview(s: &str) -> String {
    s.chars().take(PREVIEW_CHARS).collect()
}

/// Nearest rank of `p` percent in `n` sorted values, 1-based.
pub fn rank(n: u64, p: u64) -> u64 {
    (p * n).div_ceil(100).max(1)
}

/// The newest 50 sessions: start descending, then id.
pub fn push_session(top: &mut Vec<Session>, s: Session) {
    let better = |a: &Session, b: &Session| a.start > b.start || (a.start == b.start && a.id < b.id);
    if top.len() == 50 && !better(&s, top.last().unwrap()) {
        return;
    }
    let pos = top.partition_point(|x| better(x, &s));
    top.insert(pos, s);
    top.truncate(50);
}

impl Truth {
    fn end_session(&mut self) {
        if let Some(s) = self.acc.session.take() {
            if s.start >= AGG_FROM && s.start < END_MS {
                self.q13_sessions += 1;
                push_session(&mut self.q13_newest50, s);
            }
        }
    }

    /// After the last trace: the percentiles, the top users and the last session. `prefix` calls it after the last
    /// trace that a stopped load wrote.
    pub fn finish(&mut self) {
        if self.acc.finished {
            return;
        }
        self.acc.finished = true;
        self.end_session();
        for (m, h) in &self.acc.durations {
            let n: u64 = h.values().sum();
            let at = |p: u64| {
                let (r, mut seen) = (rank(n, p), 0);
                *h.iter().find(|(_, c)| {
                    seen += **c;
                    seen >= r
                }).unwrap().0
            };
            self.q14_by_model.insert(m.clone(), (n, at(50), at(95), at(99)));
        }
        let mut users: Vec<(String, u64)> = self.acc.cost_by_user.iter().map(|(u, c)| (format!("user_{u}"), *c)).collect();
        users.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        users.truncate(10);
        self.q18_top10 = users;
        self.q21_cells = self.acc.cells.iter().map(|((h, m), (n, c))| (*h, m.to_string(), *n, *c)).collect();
    }

    pub fn add_q4(&mut self, id: &str, spans: u64, bytes: u64) {
        let h = fnv(id);
        if self.q4_traces.len() < 20 || h < self.q4_traces.last().unwrap().0 {
            let pos = self.q4_traces.partition_point(|x| x.0 < h);
            self.q4_traces.insert(pos, (h, id.to_string(), spans, bytes));
            self.q4_traces.truncate(20);
        }
    }
}

#[derive(Clone)]
pub struct GenCfg {
    pub spans: u64,
    pub span_bytes: u64,
    pub spans_per_trace: u64,
    pub users: u64,
    pub seed: u64,
}

pub struct Gen {
    cfg: GenCfg,
    rng: Rng,
    vocab: Vec<Box<str>>,
    zipf: Vec<u32>,
    p: [f64; 4], // per planted message: rare, common, phrase, decoy
    m0: f64,     // message bytes that give the mean span size, before the controller
    scale: f64,
    sum_bytes: u64,
    trace_idx: u64,
    span_idx: u64,
    pub truth: Truth,
}

fn sample_k(r: &mut Rng, mean: u64) -> u64 {
    ((mean as f64 * r.exp1()).round() as u64).clamp(2, (3 * mean).max(2))
}

impl Gen {
    pub fn new(cfg: &GenCfg) -> Gen {
        let mut rng = Rng::new(cfg.seed);
        // vocabulary: 50,000 unique words of 3..11 letters, no `q`, letters with English-like frequency
        let w: [(char, f64); 25] = [
            ('e', 12.0), ('t', 9.0), ('a', 8.0), ('o', 7.5), ('i', 7.0), ('n', 6.7), ('s', 6.3), ('h', 6.0), ('r', 6.0),
            ('d', 4.0), ('l', 4.0), ('c', 2.8), ('u', 2.8), ('m', 2.4), ('w', 2.4), ('f', 2.2), ('g', 2.0), ('y', 2.0),
            ('p', 1.9), ('b', 1.5), ('v', 1.0), ('k', 0.8), ('j', 0.15), ('x', 0.15), ('z', 0.07),
        ];
        let tot: f64 = w.iter().map(|x| x.1).sum();
        let mut table = Vec::with_capacity(4096);
        for (c, wt) in w {
            for _ in 0..((wt / tot * 4096.0).round() as usize).max(1) {
                table.push(c);
            }
        }
        let mut seen = HashSet::new();
        let mut vocab: Vec<Box<str>> = Vec::with_capacity(50_000);
        while vocab.len() < 50_000 {
            let len = 3 + rng.below(5) + rng.below(5);
            let word: String = (0..len).map(|_| table[rng.below(table.len() as u64) as usize]).collect();
            if seen.insert(word.clone()) {
                vocab.push(word.into());
            }
        }
        // Zipf-like: rank = N * u^3, tabulated on 16 bits
        let zipf = (0..65536u32).map(|k| ((50_000.0 * ((k as f64 + 0.5) / 65536.0).powi(3)) as u32).min(49_999)).collect();

        // How many spans one planted message ends up in (itself + the later LLM inputs that repeat it), and the
        // text bytes per span in message units, from a simulation of the trace shapes.
        let mut r = Rng::new(cfg.seed ^ 0xCA11B);
        let (mut spans, mut touch, mut units) = (0f64, 0f64, 0f64);
        for _ in 0..20_000 {
            let k = sample_k(&mut r, cfg.spans_per_trace);
            let ch = k - 1;
            spans += k as f64;
            units += 1.0;
            for j in 0..ch {
                touch += 1.0 + if ch - 1 >= j { ((ch - 1) / 2 - j / 2) as f64 } else { 0.0 };
                units += if j % 2 == 0 { (j + 2) as f64 } else { 1.0 };
            }
        }
        let tps = touch / spans;
        let n = cfg.spans as f64;
        let target = |rate: f64, min_spans: f64| rate.max(min_spans / n).min(0.05) / tps;
        let p = [target(1e-5, 40.0), target(1.0 / 40.0, 0.0), target(1.0 / 30_000.0, 30.0), target(1.0 / 30_000.0, 30.0)];
        Gen {
            cfg: cfg.clone(),
            rng,
            vocab,
            zipf,
            p,
            m0: cfg.span_bytes as f64 / (units / spans),
            scale: 1.0,
            sum_bytes: 0,
            trace_idx: 0,
            span_idx: 0,
            truth: Truth { q20_cost_min: cfg.span_bytes * cfg.spans_per_trace * Q20_NANOS_PER_BYTE_AND_SPAN, ..Default::default() },
        }
    }

    /// Appends about `n` bytes of text.
    fn words(&mut self, n: usize, out: &mut String) {
        out.reserve(n + 16);
        let start = out.len();
        let (mut r, mut p, mut c) = (0u64, 0u64, 0u32);
        while out.len() - start < n {
            if c == 0 {
                r = self.rng.next();
                p = self.rng.next();
                c = 4;
            }
            c -= 1;
            let k = ((r >> (16 * c)) & 0xffff) as usize;
            out.push_str(&self.vocab[self.zipf[k] as usize]);
            if (p >> (8 * c)) & 0x7f == 0 {
                out.push(if (p >> (8 * c + 7)) & 1 == 0 { ',' } else { '.' });
            }
            out.push(' ');
        }
        out.pop();
    }

    fn plant(&mut self, t: &mut String) {
        let x = self.rng.f64();
        let [a, b, c, d] = self.p;
        let needle = if x < a {
            RARE
        } else if x < a + b {
            COMMON
        } else if x < a + b + c {
            PHRASE
        } else if x < a + b + c + d {
            DECOY
        } else {
            return;
        };
        let pos = self.rng.below(t.len() as u64 + 1) as usize;
        match t[pos..].find(' ') {
            Some(i) => t.insert_str(pos + i, &format!(" {needle}")),
            None => {
                t.push(' ');
                t.push_str(needle);
            }
        }
    }

    /// One message: most are smaller than `base`, a tail up to 10 x.
    fn msg(&mut self, base: f64, plantable: bool) -> String {
        let len = (base * self.rng.exp1()).min(base * 10.0).max(16.0) as usize;
        let mut s = String::new();
        self.words(len, &mut s);
        if plantable {
            self.plant(&mut s);
        }
        s
    }

    /// Generates the next trace into `out` (root first) and adds it to the truth. False when all spans are made.
    pub fn next_trace(&mut self, out: &mut Vec<Span>) -> bool {
        out.clear();
        let left = self.cfg.spans - self.span_idx;
        if left == 0 {
            self.truth.finish();
            return false;
        }
        let k = sample_k(&mut self.rng, self.cfg.spans_per_trace).min(left) as usize;
        let tidx = self.trace_idx;
        let trace_id = format!("{:016x}{:016x}", mix64(tidx ^ 0x51), mix64(tidx ^ 0xA7));
        let sid = |i: u64| format!("{:016x}", mix64(i ^ 0x5EED));
        let frac = self.span_idx as f64 / self.cfg.spans as f64;
        let start = END_MS - WINDOW_MS + (frac * (WINDOW_MS - 3_600_000) as f64) as i64 + self.rng.below(1000) as i64;
        let u = self.rng.f64();
        let unum = ((self.cfg.users as f64 * u * u * u) as u64).min(self.cfg.users - 1);
        let user = format!("user_{unum}");
        let session = format!("sess_{}", tidx >> 2);
        let model = MODELS[self.rng.below(6) as usize];
        let service = SERVICES[self.rng.below(8) as usize];
        let env = ENVS[self.rng.below(5) as usize];
        let t1 = self.rng.below(NTAGS);
        let t2 = (t1 + 1 + self.rng.below(NTAGS - 1)) % NTAGS;
        let tags = vec![format!("tag-{t1}"), format!("tag-{t2}")];
        let root_id = sid(self.span_idx);
        let mk = |id: String, parent: Option<&str>, kind: &str, name: String, at: i64| {
            let mut s = Span::new(trace_id.clone(), id, kind, at);
            s.parent_span_id = parent.map(Into::into);
            s.name = name;
            s.user_id = Some(user.clone());
            s.session_id = Some(session.clone());
            s.service = Some(service.into());
            s.environment = Some(env.into());
            s.tags = tags.clone();
            s.status = Status::Ok;
            s
        };

        let base = self.scale * self.m0;
        let cap = (8 * self.cfg.span_bytes).max(4096) as usize;
        let first = self.msg(base, false);
        let mut hist = format!("user: {first}");
        let mut clock = start;
        out.push(mk(root_id.clone(), None, "agent_run", "agent run".into(), start));
        let (mut tool_err, mut has_gen) = (false, false);
        for j in 0..k - 1 {
            let id = sid(self.span_idx + 1 + j as u64);
            if j % 2 == 0 {
                has_gen = true;
                let input = hist.clone();
                let reply = self.msg(base, true);
                let mut s = mk(id, Some(&root_id), "model_generation", format!("llm: {model}"), clock);
                s.model = Some(model.into());
                s.input_tokens = (input.len() / 4) as u64;
                s.output_tokens = (reply.len() / 4) as u64;
                s.cost = Some(s.input_tokens as f64 * 2.5e-6 + s.output_tokens as f64 * 1e-5);
                clock += self.rng.range(300, 9000) as i64;
                s.ended_at = Some(clock);
                hist.push_str("\nassistant: ");
                hist.push_str(&reply);
                s.input = input;
                s.output = reply;
                out.push(s);
            } else {
                let tool = TOOLS[self.rng.below(5) as usize];
                let mut inp = String::from("{\"input\":\"");
                let nb = self.rng.range(3, 12) as usize * 7;
                self.words(nb, &mut inp);
                inp.push_str("\"}");
                let result = self.msg(base, true);
                let mut s = mk(id, Some(&root_id), "tool_call", format!("tool: {tool}"), clock);
                if self.rng.below(50) == 0 {
                    s.error = Some(format!("ToolError: {tool} timed out"));
                    s.status = Status::Error;
                    tool_err = true;
                }
                clock += self.rng.range(20, 3000) as i64;
                s.ended_at = Some(clock);
                hist.push_str("\ntool ");
                hist.push_str(tool);
                hist.push_str(": ");
                hist.push_str(&result);
                s.input = inp;
                s.output = result;
                out.push(s);
            }
            if hist.len() > cap {
                let cut = hist.len() - cap;
                let to = hist[cut..].find('\n').map_or(cut, |i| cut + i + 1);
                hist.drain(..to);
            }
        }
        {
            let root = &mut out[0];
            root.ended_at = Some(clock);
            root.input = first;
        }
        let o = out.last().map(|s| s.output.clone()).filter(|_| out.len() > 1).unwrap_or_default();
        out[0].output = o[..o.len().min(400)].to_string();

        // truth, from the final text of every span
        let t = &mut self.truth;
        let (mut tbytes, mut common) = (0u64, false);
        let (mut tokens, mut cost, mut errors) = (0u64, 0u64, 0u64);
        for s in out.iter() {
            let c = cost_nanos(s);
            (tokens, cost, errors) = (tokens + s.input_tokens + s.output_tokens, cost + c, errors + s.has_error() as u64);
            if s.started_at >= AGG_FROM && c > 0 {
                *t.acc.cost_by_user.entry(unum).or_insert(0) += c;
            }
            if s.kind == "model_generation" && s.started_at >= AGG_FROM {
                let m = s.model.as_deref().unwrap();
                if !t.acc.durations.contains_key(m) {
                    t.acc.durations.insert(m.to_string(), BTreeMap::new());
                }
                *t.acc.durations.get_mut(m).unwrap().entry(s.ended_at.unwrap() - s.started_at).or_insert(0) += 1;
            }
            if s.kind == "model_generation" && s.started_at >= AGG_FROM && s.started_at < END_MS {
                let e = t.acc.cells.entry((s.started_at.div_euclid(HOUR_MS) * HOUR_MS, model)).or_insert((0, 0));
                *e = (e.0 + 1, e.1 + c);
            }
            if s.kind == "model_generation" && s.environment.as_deref() == Some(Q19_ENV) && s.started_at >= AGG_FROM && s.started_at < END_MS {
                let e = t.q19_hours.entry(s.started_at.div_euclid(HOUR_MS) * HOUR_MS).or_insert((0, 0, 0, 0));
                *e = (e.0 + 1, e.1 + s.has_error() as u64, e.2 + s.input_tokens + s.output_tokens, e.3 + c);
            }
            let fl = needles(&s.input) | needles(&s.output);
            tbytes += (s.input.len() + s.output.len()) as u64;
            if fl & F_RARE != 0 {
                t.q1_rare_spans += 1;
            }
            if fl & F_PHRASE != 0 {
                t.q3_phrase_spans += 1;
            }
            if fl & F_DECOY != 0 {
                t.decoy_spans += 1;
            }
            if fl & F_COMMON != 0 {
                t.q2_common_spans += 1;
                t.q2_newest50.push(s.started_at, &s.span_id);
                common = true;
                if s.kind == "tool_call" && s.started_at >= AGG_FROM {
                    t.q8_spans += 1;
                }
            }
            if s.kind == "model_generation" && s.started_at >= AGG_FROM {
                let m = s.model.as_deref().unwrap();
                if !t.q6_by_model.contains_key(m) {
                    t.q6_by_model.insert(m.to_string(), (0, 0));
                }
                let e = t.q6_by_model.get_mut(m).unwrap();
                e.0 += 1;
                e.1 += s.input_tokens + s.output_tokens;
            }
            if s.kind == "model_generation" && s.started_at >= Q11_FROM && s.started_at < Q11_TO {
                let m = s.model.as_deref().unwrap();
                if !t.q11_by_model.contains_key(m) {
                    t.q11_by_model.insert(m.to_string(), (0, 0));
                }
                let e = t.q11_by_model.get_mut(m).unwrap();
                e.0 += 1;
                e.1 += s.input_tokens + s.output_tokens;
            }
        }
        t.spans += k as u64;
        t.traces += 1;
        t.raw_bytes += tbytes;
        t.q10_newest50.push(start, &trace_id);
        if user == Q5_USER {
            t.q5_traces += 1;
            t.q5_newest50.push(start, &trace_id);
        }
        if tool_err && has_gen && model == Q7_MODEL {
            t.q7_traces += 1;
            t.q7_newest50.push(start, &trace_id);
        }
        if common {
            t.q9_traces += 1;
            t.q9_newest50.push(start, &trace_id);
        }
        if (errors > 0 || cost >= t.q20_cost_min) && !out.iter().any(|s| s.model.as_deref() == Some(Q20_MODEL)) {
            t.q20_traces += 1;
            t.q20_newest50.push(start, &trace_id);
        }
        t.add_q4(&trace_id, k as u64, tbytes);
        // Q13: the traces of a session are generated one after the other (session = trace number / 4)
        if t.acc.session.as_ref().is_some_and(|s| s.id != session) {
            t.end_session();
        }
        let se = t.acc.session.get_or_insert_with(|| Session { id: session.clone(), start: i64::MAX, ..Default::default() });
        if se.traces == 0 || (start, &trace_id) < (se.first.0, &se.first.1) {
            (se.start, se.first, se.first_input) = (start, (start, trace_id.clone()), preview(&out[0].input));
        }
        if se.traces == 0 || start > se.last.0 || (start == se.last.0 && trace_id < se.last.1) {
            (se.last, se.last_output) = ((start, trace_id.clone()), preview(&out[0].output));
        }
        se.traces += 1;
        (se.tokens, se.cost_nanos, se.errors) = (se.tokens + tokens, se.cost_nanos + cost, se.errors + errors);

        // size controller: keep the running mean span size at the target
        self.sum_bytes += tbytes;
        self.span_idx += k as u64;
        self.trace_idx += 1;
        let avg = self.sum_bytes as f64 / self.span_idx as f64;
        self.scale = (self.scale * (self.cfg.span_bytes as f64 / avg).powf(0.25).clamp(0.95, 1.05)).clamp(1e-3, 1e3);
        true
    }
}
