//! The load generator of bench/spurdb (ANU-137): the same OTLP/HTTP protobuf requests, byte for byte, to every server.
//!
//!   spurload prep  --data <data/profile> --out <pool> [--spans 226] [--max-bytes 12000000] [--rounds K --days D]
//!       Reads spans.ndjson and writes a pool: every request encoded ahead of time, uncompressed, plus the places of
//!       the ids and times in it. The order is the order of live traffic: by the END time of each span.
//!       With --rounds K: the "long" rule (see `Rule`). Without: the ids and times of the data set itself.
//!   spurload truth --data <data/profile> --out <truth.json> [--rounds K --days D] [--base-truth <truth.json>]
//!       The answers of the queries for exactly the spans that `send` sends (rounds 0..K), by brute force.
//!   spurload send  --pool <pool> --url http://127.0.0.1:4318/v1/traces --conns C (--rounds K | --seconds S)
//!                  [--from-round R] [--mbps M] [--out r.json] [--acks acks.bin] [--retry-lost 1]
//!       C connections, each one request at a time (a closed loop). Request n of the run is always the same bytes.
//!   spurload null  --addr 127.0.0.1:4999
//!       A server that reads every body and answers 200: what the sender alone can do.
//!
//! The "long" rule. Round r (0, 1, ...) is the whole base data set once more with other ids and times:
//!   trace id = base id XOR mask16(r), span ids = base id XOR mask8(r) (splitmix64 of a fixed seed);
//!   trace start = L0 + r x W + (base start - first base start) x W / P, W = D days / K, P = the span of base starts;
//!   every span keeps its offset from its trace start. So the stream is in time order, like live traffic, and each
//!   round has the same composition of requests. Texts, users, models and tokens do not change.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const L0: i64 = 1_795_478_400_000; // 2026-11-24T00:00:00Z
const DAY: i64 = 86_400_000;
const SEED: u64 = 137;

fn die(m: impl std::fmt::Display) -> ! {
    eprintln!("spurload: {m}");
    std::process::exit(2)
}

struct Args(HashMap<String, String>);
impl Args {
    fn parse(a: impl Iterator<Item = String>) -> Args {
        let v: Vec<String> = a.collect();
        if v.len() % 2 != 0 {
            die("flags come in pairs: --name value");
        }
        Args(v.chunks(2).map(|c| (c[0].trim_start_matches("--").to_string(), c[1].clone())).collect())
    }
    fn opt(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(|s| s.as_str())
    }
    fn get(&self, k: &str) -> &str {
        self.opt(k).unwrap_or_else(|| die(format!("--{k} is needed")))
    }
    fn num<T: std::str::FromStr>(&self, k: &str) -> Option<T> {
        self.opt(k).map(|s| s.parse().unwrap_or_else(|_| die(format!("--{k}: not a number"))))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line<'a> {
    trace_id: Cow<'a, str>,
    user_id: Option<Cow<'a, str>>,
    span_id: Cow<'a, str>,
    parent_span_id: Option<Cow<'a, str>>,
    name: Cow<'a, str>,
    span_type: Cow<'a, str>,
    model: Option<Cow<'a, str>>,
    started_at: i64,
    ended_at: i64,
    input_tokens: i64,
    output_tokens: i64,
    error: Option<Cow<'a, str>>,
    input: Cow<'a, str>,
    output: Cow<'a, str>,
}

struct Span {
    trace: [u8; 16],
    span: [u8; 8],
    parent: Option<[u8; 8]>,
    user: Option<String>,
    name: String,
    kind: String,
    model: Option<String>,
    start: i64,
    end: i64,
    tin: i64,
    tout: i64,
    error: Option<String>,
    input: String,
    output: String,
    trace_start: i64,
}

fn unhex<const N: usize>(s: &str) -> [u8; N] {
    let mut o = [0u8; N];
    if s.len() != 2 * N {
        die("an id of the wrong length");
    }
    for i in 0..N {
        o[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or_else(|_| die("an id that is not hex"));
    }
    o
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn load(data: &str) -> Vec<Span> {
    let f = std::fs::File::open(format!("{data}/spans.ndjson")).unwrap_or_else(|e| die(format!("{data}: {e}")));
    let mut out = Vec::new();
    for l in std::io::BufReader::with_capacity(1 << 22, f).split(b'\n') {
        let l = l.unwrap_or_else(|e| die(e));
        if l.is_empty() {
            continue;
        }
        let x: Line = serde_json::from_slice(&l).unwrap_or_else(|e| die(format!("a line that is not a span: {e}")));
        let o = |c: Option<Cow<str>>| c.map(|c| c.into_owned());
        out.push(Span {
            trace: unhex(&x.trace_id),
            span: unhex(&x.span_id),
            parent: x.parent_span_id.as_deref().map(unhex),
            user: o(x.user_id),
            name: x.name.into_owned(),
            kind: x.span_type.into_owned(),
            model: o(x.model),
            start: x.started_at,
            end: x.ended_at,
            tin: x.input_tokens,
            tout: x.output_tokens,
            error: o(x.error).filter(|e| !e.is_empty()),
            input: x.input.into_owned(),
            output: x.output.into_owned(),
            trace_start: 0,
        });
    }
    let mut first: HashMap<[u8; 16], i64> = HashMap::new();
    for s in &out {
        let e = first.entry(s.trace).or_insert(s.start);
        *e = (*e).min(s.start);
    }
    for s in &mut out {
        s.trace_start = first[&s.trace];
    }
    out
}

/// How round r changes ids and times. `None` masks: the data set itself (round 0 only).
#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
struct Rule {
    long: bool,
    rounds: u64,
    window_ms: i64, // W: the time that one round covers
    base0: i64,     // the first trace start of the base
    period: i64,    // P: last - first trace start + 1
}

fn splitmix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Rule {
    fn new(a: &Args, spans: &[Span]) -> Rule {
        let lo = spans.iter().map(|s| s.trace_start).min().unwrap_or(0);
        let hi = spans.iter().map(|s| s.trace_start).max().unwrap_or(0);
        match a.num::<u64>("rounds") {
            None => Rule { long: false, rounds: 1, window_ms: 0, base0: lo, period: hi - lo + 1 },
            Some(k) => {
                let days = a.num::<i64>("days").unwrap_or(7);
                Rule { long: true, rounds: k, window_ms: days * DAY / k as i64, base0: lo, period: hi - lo + 1 }
            }
        }
    }
    fn masks(&self, r: u64) -> ([u8; 16], [u8; 8]) {
        if !self.long {
            return ([0; 16], [0; 8]);
        }
        let k = |i: u64| splitmix(splitmix(SEED ^ (r << 8)) ^ i).to_le_bytes();
        let mut t = [0u8; 16];
        t[..8].copy_from_slice(&k(1));
        t[8..].copy_from_slice(&k(2));
        (t, k(3))
    }
    fn trace_start(&self, r: u64, base: i64) -> i64 {
        if !self.long {
            return base;
        }
        L0 + r as i64 * self.window_ms + ((base - self.base0) as i128 * self.window_ms as i128 / self.period as i128) as i64
    }
}
fn xor<const N: usize>(a: &[u8; N], m: &[u8; N]) -> [u8; N] {
    let mut o = *a;
    for i in 0..N {
        o[i] ^= m[i];
    }
    o
}

// ---------- protobuf, by hand: the places of the ids and times are known while the bytes are written ----------
fn varint(o: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        o.push(v as u8 | 0x80);
        v >>= 7;
    }
    o.push(v as u8);
}
fn len_field(o: &mut Vec<u8>, tag: u64, b: &[u8]) {
    varint(o, tag << 3 | 2);
    varint(o, b.len() as u64);
    o.extend_from_slice(b);
}
enum V<'a> {
    S(&'a str),
    I(i64),
}
fn attr(o: &mut Vec<u8>, tag: u64, k: &str, v: V) {
    let mut any = Vec::with_capacity(16);
    match v {
        V::S(s) => {
            any.reserve(s.len());
            len_field(&mut any, 1, s.as_bytes())
        }
        V::I(i) => {
            varint(&mut any, 3 << 3);
            varint(&mut any, i as u64)
        }
    }
    let mut kv = Vec::with_capacity(any.len() + k.len() + 12);
    len_field(&mut kv, 1, k.as_bytes());
    len_field(&mut kv, 2, &any);
    len_field(o, tag, &kv);
}

/// The places (from the start of the span message) of: trace id, span id, parent id (0: none), start, end.
type Places = [u32; 5];

/// The attributes an instrumented app sends (GenAI semantic conventions; crates/server/e2e/mapping.mjs, F95).
fn encode_span(s: &Span) -> (Vec<u8>, Places) {
    let mut o = Vec::with_capacity(s.input.len() + s.output.len() + 512);
    let mut p: Places = [0; 5];
    len_field(&mut o, 1, &s.trace);
    p[0] = (o.len() - 16) as u32;
    len_field(&mut o, 2, &s.span);
    p[1] = (o.len() - 8) as u32;
    if let Some(x) = &s.parent {
        len_field(&mut o, 4, x);
        p[2] = (o.len() - 8) as u32;
    }
    len_field(&mut o, 5, s.name.as_bytes());
    varint(&mut o, 6 << 3);
    varint(&mut o, if s.kind == "model_generation" { 3 } else { 1 });
    for (i, tag, t) in [(3, 7u64, s.start), (4, 8, s.end)] {
        varint(&mut o, tag << 3 | 1);
        o.extend_from_slice(&((t as u64) * 1_000_000).to_le_bytes());
        p[i] = (o.len() - 8) as u32;
    }
    let op = match s.kind.as_str() {
        "agent_run" => "invoke_agent",
        "model_generation" => "chat",
        "tool_call" => "execute_tool",
        k => die(format!("a span type this sender does not know: {k}")),
    };
    attr(&mut o, 9, "gen_ai.operation.name", V::S(op));
    if let Some(u) = &s.user {
        attr(&mut o, 9, "user.id", V::S(u));
    }
    if let Some(m) = &s.model {
        attr(&mut o, 9, "gen_ai.request.model", V::S(m));
    }
    match s.kind.as_str() {
        "model_generation" => {
            attr(&mut o, 9, "gen_ai.usage.input_tokens", V::I(s.tin));
            attr(&mut o, 9, "gen_ai.usage.output_tokens", V::I(s.tout));
            attr(&mut o, 9, "gen_ai.prompt", V::S(&s.input));
            attr(&mut o, 9, "gen_ai.completion", V::S(&s.output));
        }
        "tool_call" => {
            attr(&mut o, 9, "gen_ai.tool.name", V::S(s.name.strip_prefix("tool: ").unwrap_or(&s.name)));
            attr(&mut o, 9, "gen_ai.tool.call.arguments", V::S(&s.input));
            attr(&mut o, 9, "gen_ai.tool.call.result", V::S(&s.output));
        }
        _ => {
            attr(&mut o, 9, "input.value", V::S(&s.input));
            attr(&mut o, 9, "output.value", V::S(&s.output));
        }
    }
    let mut st = Vec::new();
    if let Some(e) = &s.error {
        len_field(&mut st, 2, e.as_bytes());
        varint(&mut st, 3 << 3);
        varint(&mut st, 2);
    }
    len_field(&mut o, 15, &st);
    varint(&mut o, 16 << 3 | 5);
    o.extend_from_slice(&0x101u32.to_le_bytes());
    (o, p)
}

fn envelope(spans: &[(Vec<u8>, Places)], service: &str) -> (Vec<u8>, Vec<Places>) {
    let mut res = Vec::new();
    for (k, v) in [
        ("service.name", service),
        ("telemetry.sdk.language", "nodejs"),
        ("telemetry.sdk.name", "opentelemetry"),
        ("telemetry.sdk.version", "3.1.1"),
        ("deployment.environment.name", "bench"),
    ] {
        attr(&mut res, 1, k, V::S(v));
    }
    let mut scope = Vec::new();
    len_field(&mut scope, 1, b"magpie-bench");
    len_field(&mut scope, 2, b"1.0.0");
    let vlen = |n: usize| {
        let mut t = Vec::new();
        varint(&mut t, n as u64);
        t.len()
    };
    let field = |n: usize| 1 + vlen(n) + n;
    let ss: usize = field(scope.len()) + spans.iter().map(|(b, _)| field(b.len())).sum::<usize>();
    let rs = field(res.len()) + field(ss);
    let mut o = Vec::with_capacity(rs + 16);
    varint(&mut o, 1 << 3 | 2);
    varint(&mut o, rs as u64);
    len_field(&mut o, 1, &res);
    varint(&mut o, 2 << 3 | 2);
    varint(&mut o, ss as u64);
    len_field(&mut o, 1, &scope);
    let mut places = Vec::with_capacity(spans.len());
    for (b, p) in spans {
        varint(&mut o, 2 << 3 | 2);
        varint(&mut o, b.len() as u64);
        let at = o.len() as u32;
        o.extend_from_slice(b);
        places.push([p[0] + at, p[1] + at, if p[2] == 0 { 0 } else { p[2] + at }, p[3] + at, p[4] + at]);
    }
    (o, places)
}

#[derive(Serialize, Deserialize)]
struct Head {
    rule: Rule,
    requests: Vec<(u64, u32, u32)>, // offset of the body, its length, its spans
    spans: u64,
    bytes: u64,
    spans_per_request: usize,
    max_bytes: usize,
    sha256: String,
}

fn prep(a: &Args) {
    let spans = load(a.get("data"));
    let rule = Rule::new(a, &spans);
    let per: usize = a.num("spans").unwrap_or(226);
    let max: usize = a.num("max-bytes").unwrap_or(12_000_000);
    // Live order: a span is sent when it ends. In the time of the long rule, the order inside a round is the same for
    // every round.
    let mut order: Vec<(i64, i64, u32)> =
        spans.iter().enumerate().map(|(i, s)| (rule.trace_start(0, s.trace_start) + (s.end - s.trace_start), s.start, i as u32)).collect();
    order.sort_unstable();
    let out = a.get("out");
    let mut bodies = BufWriter::with_capacity(1 << 22, std::fs::File::create(format!("{out}.bin")).unwrap_or_else(|e| die(e)));
    let mut idx = BufWriter::with_capacity(1 << 22, std::fs::File::create(format!("{out}.idx")).unwrap_or_else(|e| die(e)));
    let mut h = Head { rule, requests: vec![], spans: 0, bytes: 0, spans_per_request: per, max_bytes: max, sha256: String::new() };
    let mut sha = Sha256::new();
    let mut batch: Vec<(Vec<u8>, Places)> = vec![];
    let mut who: Vec<u32> = vec![];
    let mut size = 0usize;
    let mut flush = |batch: &mut Vec<(Vec<u8>, Places)>, who: &mut Vec<u32>, h: &mut Head| {
        if batch.is_empty() {
            return;
        }
        let (b, places) = envelope(batch, "magpie-bench");
        sha.update(&b);
        h.requests.push((h.bytes, b.len() as u32, batch.len() as u32));
        for (p, &i) in places.iter().zip(who.iter()) {
            let s = &spans[i as usize];
            for x in p {
                idx.write_all(&x.to_le_bytes()).unwrap();
            }
            for t in [s.trace_start, s.start, s.end] {
                idx.write_all(&t.to_le_bytes()).unwrap();
            }
        }
        bodies.write_all(&b).unwrap_or_else(|e| die(e));
        h.bytes += b.len() as u64;
        h.spans += batch.len() as u64;
        batch.clear();
        who.clear();
    };
    for (_, _, i) in order {
        let e = encode_span(&spans[i as usize]);
        if !batch.is_empty() && (batch.len() == per || size + e.0.len() + 300 > max) {
            flush(&mut batch, &mut who, &mut h);
            size = 0;
        }
        size += e.0.len() + 6;
        batch.push(e);
        who.push(i);
    }
    flush(&mut batch, &mut who, &mut h);
    drop(flush);
    bodies.flush().unwrap();
    idx.flush().unwrap();
    h.sha256 = format!("{:x}", sha.finalize());
    std::fs::write(format!("{out}.json"), serde_json::to_vec(&h).unwrap()).unwrap();
    let big = h.requests.iter().map(|r| r.1).max().unwrap_or(0);
    println!(
        "{}",
        serde_json::json!({"spans_per_round": h.spans, "bytes_per_round": h.bytes, "requests_per_round": h.requests.len(), "rounds": rule.rounds,
        "spans": h.spans * rule.rounds, "bytes": h.bytes * rule.rounds, "largest_request": big, "spans_per_request": per, "long_rule": rule.long,
        "window_ms_per_round": rule.window_ms, "sha256_of_round_0_before_the_rule": h.sha256})
    );
}

// ---------- the truth of exactly what is sent ----------
/// The words of the questions, by the rule of bench/SPEC.md: runs of letters and digits, in lower case.
fn spec_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}
/// The words of a plain text: runs of ASCII letters and digits in lower case, and every other character that is not
/// ASCII by itself (so this needs no Unicode tables; bench.py `plain_words` is the same rule).
fn words(text: &str, o: &mut Vec<String>) {
    let mut w = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            w.push(c.to_ascii_lowercase());
            continue;
        }
        if !w.is_empty() {
            o.push(std::mem::take(&mut w));
        }
        if !c.is_ascii() && !c.is_whitespace() {
            o.push(c.to_string());
        }
    }
    if !w.is_empty() {
        o.push(w);
    }
}
fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..32].to_string()
}
/// The words that a text must still have when a server writes JSON as plain lines. Written from the rule in
/// crates/server/README.md (the GenAI mapping), not with its code: a value keeps its words; the key of a single value is
/// kept, but not the names of the content itself (`content`, `text`, `arguments` ...) and not the name of a list or an
/// object; a message loses its labels (`type`, `id` ...).
fn words_sha(s: &str) -> String {
    const LABELS: &[&str] = &["type", "id", "index", "finish_reason", "gen_ai.system", "gen_ai.provider.name", "block_type", "providerOptions", "providerMetadata"];
    const CONTENT: &[&str] = &["content", "parts", "text", "response", "result", "arguments", "value", "message", "messages", "prompt", "output", "input"];
    use serde_json::Value as V;
    fn nested(s: &str) -> Option<V> {
        let t = s.trim_start();
        (t.starts_with('{') || t.starts_with('[')).then(|| serde_json::from_str(s).ok()).flatten()
    }
    fn walk(v: &V, o: &mut Vec<String>) {
        match v {
            V::Null => {}
            V::String(s) => match nested(s) {
                Some(j) => walk(&j, o),
                None => words(s, o),
            },
            V::Array(a) => a.iter().for_each(|x| walk(x, o)),
            V::Object(m) => {
                let message = m.contains_key("role") || CONTENT.iter().any(|k| m.contains_key(*k));
                for (k, x) in m {
                    if message && LABELS.contains(&k.as_str()) {
                        continue;
                    }
                    let one = match x {
                        V::Null | V::Array(_) | V::Object(_) => false,
                        V::String(s) => nested(s).is_none(),
                        _ => true,
                    };
                    if one && k != "role" && !CONTENT.contains(&k.as_str()) {
                        words(k, o);
                    }
                    walk(x, o);
                }
            }
            x => words(&x.to_string(), o),
        }
    }
    let mut w = vec![];
    walk(&V::String(s.to_string()), &mut w);
    w.sort_unstable();
    sha(&w.join(" "))
}

/// The words of the arguments or the result of a tool (data, D675): every key and every value, also `null`. A text that
/// is JSON is opened. Written from the rule in crates/server/README.md, not with its code. Before D675 the server lost
/// keys (`words_sha` says which), and this check expected that: the first release run on EC2 stopped here.
fn data_words_sha(s: &str) -> String {
    use serde_json::Value as V;
    fn nested(s: &str) -> Option<V> {
        s.trim_start().starts_with(['{', '[']).then(|| serde_json::from_str(s).ok()).flatten()
    }
    fn walk(v: &V, o: &mut Vec<String>) {
        match v {
            V::String(s) => match nested(s) {
                Some(j) => walk(&j, o),
                None => words(s, o),
            },
            V::Array(a) => a.iter().for_each(|x| walk(x, o)),
            V::Object(m) => {
                for (k, x) in m {
                    words(k, o);
                    walk(x, o);
                }
            }
            x => words(&x.to_string(), o),
        }
    }
    let mut w = vec![];
    walk(&V::String(s.to_string()), &mut w);
    w.sort_unstable();
    sha(&w.join(" "))
}

fn truth(a: &Args) {
    let data = a.get("data");
    let spans = load(data);
    let rule = Rule::new(a, &spans);
    let base: serde_json::Value = serde_json::from_slice(&std::fs::read(format!("{data}/truth.json")).unwrap_or_else(|e| die(e))).unwrap();
    let s = |v: &serde_json::Value| v.as_str().unwrap().to_string();
    let (rare, common, phrase) = (s(&base["needles"]["RARE"]), s(&base["needles"]["COMMON"]), s(&base["needles"]["PHRASE"]));
    let (user, q7_model) = (s(&base["params"]["Q5_USER"]), s(&base["params"]["Q7_MODEL"]));
    let phrase_words = spec_words(&phrase);
    struct F {
        rare: bool,
        common: bool,
        phrase: bool,
    }
    let facts: Vec<F> = spans
        .iter()
        .map(|x| {
            let has = |t: &str, f: &dyn Fn(&[String]) -> bool| f(&spec_words(t));
            // a fast test first: most spans hold no needle
            let any = [&x.input, &x.output].iter().any(|t| t.contains("zq") || t.contains("ZQ"));
            if !any {
                let quick = |n: &str| x.input.contains(n) || x.output.contains(n);
                if !(quick(&rare) || quick(&common) || quick(&phrase_words[0])) {
                    return F { rare: false, common: false, phrase: false };
                }
            }
            let one = |n: &str| has(&x.input, &|w| w.iter().any(|y| y == n)) || has(&x.output, &|w| w.iter().any(|y| y == n));
            let ph = |w: &[String]| w.windows(phrase_words.len()).any(|y| y == phrase_words.as_slice());
            F { rare: one(&rare), common: one(&common), phrase: has(&x.input, &ph) || has(&x.output, &ph) }
        })
        .collect();
    let agg_from = if rule.long { L0 + rule.window_ms * rule.rounds as i64 - 2 * DAY } else { base["params"]["AGG_FROM"].as_i64().unwrap() };
    let mut newest_start = 0i64;
    let mut q1 = 0u64;
    let mut q3 = 0u64;
    let mut q8 = 0u64;
    let mut q6: BTreeMap<String, i64> = BTreeMap::new();
    let mut commons: Vec<(i64, String)> = vec![];
    let mut users: Vec<(i64, String)> = vec![];
    let mut q7: Vec<(i64, String)> = vec![];
    let mut failed: HashSet<[u8; 16]> = HashSet::new();
    let mut ran: HashSet<[u8; 16]> = HashSet::new();
    let mut traces: BTreeMap<[u8; 16], (i64, u32)> = BTreeMap::new();
    for x in &spans {
        if x.kind == "tool_call" && x.error.is_some() {
            failed.insert(x.trace);
        }
        if x.kind == "model_generation" && x.model.as_deref() == Some(&q7_model) {
            ran.insert(x.trace);
        }
        traces.entry(x.trace).or_insert((x.trace_start, 0)).1 += 1;
    }
    for r in 0..rule.rounds {
        let (mt, ms) = rule.masks(r);
        for (x, f) in spans.iter().zip(&facts) {
            let start = rule.trace_start(r, x.trace_start) + (x.start - x.trace_start);
            newest_start = newest_start.max(start);
            q1 += f.rare as u64;
            q3 += f.phrase as u64;
            if f.common {
                commons.push((start, hex(&xor(&x.span, &ms))));
                q8 += (x.kind == "tool_call" && start >= agg_from) as u64;
            }
            if x.kind == "model_generation" && start >= agg_from {
                *q6.entry(x.model.clone().unwrap_or_else(|| "(no model)".into())).or_default() += x.tin + x.tout;
            }
            if x.kind == "agent_run" {
                if x.user.as_deref() == Some(&user) {
                    users.push((start, hex(&xor(&x.trace, &mt))));
                }
                if failed.contains(&x.trace) && ran.contains(&x.trace) {
                    q7.push((start, hex(&xor(&x.trace, &mt))));
                }
            }
        }
    }
    let newest = |mut v: Vec<(i64, String)>| {
        v.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        v.truncate(50);
        v.into_iter().map(|x| x.1).collect::<Vec<_>>()
    };
    let q2n = commons.len();
    let q7n = q7.len();
    // Whole traces: 20, spread over the rounds and the base by the seed; every field of every span.
    let keys: Vec<[u8; 16]> = traces.keys().copied().collect();
    let mut by: HashMap<[u8; 16], Vec<&Span>> = HashMap::new();
    let picks: Vec<(u64, [u8; 16])> =
        (0..20u64).map(|i| (splitmix(SEED + 1000 + i) % rule.rounds, keys[(splitmix(SEED + 2000 + i) % keys.len() as u64) as usize])).collect();
    let want: HashSet<[u8; 16]> = picks.iter().map(|p| p.1).collect();
    for x in spans.iter().filter(|x| want.contains(&x.trace)) {
        by.entry(x.trace).or_default().push(x);
    }
    let q4: Vec<_> = picks
        .iter()
        .map(|(r, t)| {
            let (mt, ms) = rule.masks(*r);
            let shift = rule.trace_start(*r, traces[t].0) - traces[t].0;
            let sp: Vec<_> = by[t]
                .iter()
                .map(|x| {
                    let text_words = if x.kind == "tool_call" { data_words_sha } else { words_sha };
                    serde_json::json!({"spanId": hex(&xor(&x.span, &ms)), "parentSpanId": x.parent.map(|p| hex(&xor(&p, &ms))), "start": x.start + shift, "end": x.end + shift,
                    "kind": x.kind, "userId": x.user, "model": x.model, "tokens": if x.kind == "model_generation" { x.tin + x.tout } else { 0 }, "failed": x.error.is_some(),
                    "input": sha(&x.input), "output": sha(&x.output), "inputWords": text_words(&x.input), "outputWords": text_words(&x.output)})
                })
                .collect();
            let bytes: usize = by[t].iter().map(|x| x.input.len() + x.output.len()).sum();
            serde_json::json!({"traceId": hex(&xor(t, &mt)), "round": r, "start": traces[t].0 + shift, "textBytes": bytes, "spans": sp})
        })
        .collect();
    let n = spans.len() as u64 * rule.rounds;
    let t = serde_json::json!({
        "spans": n, "traces": traces.len() as u64 * rule.rounds, "rule": rule, "newest_start": newest_start, "needles": base["needles"],
        "params": {"AGG_FROM": agg_from, "Q5_USER": user, "Q7_MODEL": q7_model},
        "q1_rare_spans": q1, "q2_common_spans": q2n, "q2_newest50": newest(commons), "q3_phrase_spans": q3, "q4": q4,
        "q5_newest50": newest(users), "q6_tokens_by_model": q6, "q7_traces": q7n, "q7_newest50": newest(q7), "q8_spans": q8,
    });
    // The data set itself: this brute force must give the answers that bench/gen.mjs or bench/real/convert.mjs gave.
    if !rule.long {
        for k in [
            "spans",
            "traces",
            "q1_rare_spans",
            "q2_common_spans",
            "q2_newest50",
            "q3_phrase_spans",
            "q5_newest50",
            "q6_tokens_by_model",
            "q7_traces",
            "q7_newest50",
            "q8_spans",
        ] {
            if !base[k].is_null() && base[k] != t[k] {
                die(format!("{k}: this truth is not the truth of {data}/truth.json"));
            }
        }
    } else {
        for k in ["q1_rare_spans", "q2_common_spans", "q3_phrase_spans", "q7_traces"] {
            if base[k].as_u64().unwrap() * rule.rounds != t[k].as_u64().unwrap() {
                die(format!("{k}: not the base count x rounds"));
            }
        }
    }
    std::fs::write(a.get("out"), serde_json::to_vec_pretty(&t).unwrap()).unwrap();
    println!("{}", serde_json::json!({"truth": a.get("out"), "spans": n, "checked_against_base_truth": true}));
}

// ---------- send ----------
struct Pool {
    head: Head,
    body: Vec<u8>,
    idx: Vec<([u32; 5], [i64; 3])>,
    first: Vec<usize>, // the first span of each request in idx
}

fn open_pool(p: &str) -> Pool {
    let head: Head = serde_json::from_slice(&std::fs::read(format!("{p}.json")).unwrap_or_else(|e| die(format!("{p}.json: {e}")))).unwrap();
    let mut body = Vec::with_capacity(head.bytes as usize);
    std::fs::File::open(format!("{p}.bin")).unwrap().read_to_end(&mut body).unwrap();
    let raw = std::fs::read(format!("{p}.idx")).unwrap();
    let idx: Vec<_> = raw
        .chunks_exact(44)
        .map(|c| {
            let u = |i: usize| u32::from_le_bytes(c[4 * i..4 * i + 4].try_into().unwrap());
            let t = |i: usize| i64::from_le_bytes(c[20 + 8 * i..28 + 8 * i].try_into().unwrap());
            ([u(0), u(1), u(2), u(3), u(4)], [t(0), t(1), t(2)])
        })
        .collect();
    let mut first = vec![];
    let mut n = 0;
    for r in &head.requests {
        first.push(n);
        n += r.2 as usize;
    }
    if body.len() as u64 != head.bytes || idx.len() as u64 != head.spans {
        die("the pool files do not fit together");
    }
    Pool { head, body, idx, first }
}

impl Pool {
    /// Request n of a run: request n % R of round n / R, with the ids and times of that round.
    fn request(&self, n: u64, out: &mut Vec<u8>) -> u32 {
        let rq = self.head.requests.len() as u64;
        let (r, i) = (n / rq, (n % rq) as usize);
        let (off, len, spans) = self.head.requests[i];
        out.clear();
        out.extend_from_slice(&self.body[off as usize..off as usize + len as usize]);
        if self.head.rule.long {
            let (mt, ms) = self.head.rule.masks(r);
            for (p, t) in &self.idx[self.first[i]..self.first[i] + spans as usize] {
                let x = |o: &mut Vec<u8>, at: u32, m: &[u8]| {
                    for (b, m) in o[at as usize..at as usize + m.len()].iter_mut().zip(m) {
                        *b ^= m;
                    }
                };
                x(out, p[0], &mt);
                x(out, p[1], &ms);
                if p[2] != 0 {
                    x(out, p[2], &ms);
                }
                let shift = self.head.rule.trace_start(r, t[0]) - t[0];
                for (at, ms) in [(p[3], t[1]), (p[4], t[2])] {
                    out[at as usize..at as usize + 8].copy_from_slice(&(((ms + shift) as u64) * 1_000_000).to_le_bytes());
                }
            }
        }
        spans
    }
}

#[derive(Default)]
struct Tally {
    lat_us: Vec<u32>,
    status: BTreeMap<u16, u64>,
    lost_conn: u64,
    acks: Vec<(u64, u32)>, // request, times it was sent with no answer before its 200
}

/// One answer: status and Retry-After; `Err`: the connection broke before a whole answer.
async fn answer(s: &mut tokio::net::tcp::ReadHalf<'_>, buf: &mut Vec<u8>) -> std::io::Result<(u16, bool)> {
    buf.clear();
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
        if s.read_buf(buf).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
    let status: u16 = head.split(' ').nth(1).and_then(|x| x.parse().ok()).ok_or_else(|| bad("no status"))?;
    let field = |k: &str| head.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
    let close = field("connection:").is_some_and(|v| v == "close");
    let n: usize = match field("content-length:") {
        Some(v) => v.parse().map_err(|_| bad("content-length"))?,
        None => return Ok((status, true)),
    };
    while buf.len() < end + n {
        if s.read_buf(buf).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok((status, close))
}

async fn send(a: &Args) {
    let pool = Arc::new(open_pool(a.get("pool")));
    let url = a.get("url").strip_prefix("http://").unwrap_or_else(|| die("--url http://..."));
    let (host, path) = url.split_once('/').map(|(h, p)| (h.to_string(), format!("/{p}"))).unwrap_or_else(|| die("--url with a path"));
    let conns: usize = a.num("conns").unwrap_or(32);
    let rq = pool.head.requests.len() as u64;
    let from = a.num::<u64>("from-round").unwrap_or(0) * rq;
    let seconds: Option<f64> = a.num("seconds");
    let last = match a.num::<u64>("rounds") {
        Some(k) => from + k * rq,
        None if seconds.is_some() => u64::MAX,
        None => from + pool.head.rule.rounds * rq,
    };
    if !pool.head.rule.long && last > rq && last != u64::MAX {
        die("this pool has one round only (no long rule)");
    }
    let mbps: Option<f64> = a.num("mbps");
    let next = Arc::new(AtomicU64::new(from));
    let sent_bytes = Arc::new(AtomicU64::new(0)); // bytes handed out, for --mbps
    let ok = Arc::new([const { AtomicU64::new(0) }; 3]); // requests, spans, bytes accepted
    let stop = Arc::new(AtomicBool::new(false));
    let all = Arc::new(Mutex::new(Tally::default()));
    let t0 = Instant::now();
    let unix0 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let mut tasks = vec![];
    for _ in 0..conns {
        let (pool, next, ok, stop, all, host, path, sent_bytes) =
            (pool.clone(), next.clone(), ok.clone(), stop.clone(), all.clone(), host.clone(), path.clone(), sent_bytes.clone());
        tasks.push(tokio::spawn(async move {
            let mut t = Tally::default();
            let mut conn: Option<tokio::net::TcpStream> = None;
            let (mut body, mut buf) = (Vec::new(), Vec::with_capacity(4096));
            'requests: loop {
                if stop.load(Relaxed) {
                    break;
                }
                let n = next.fetch_add(1, Relaxed);
                if n >= last {
                    break;
                }
                let spans = pool.request(n, &mut body);
                if let Some(m) = mbps {
                    let at = sent_bytes.fetch_add(body.len() as u64, Relaxed) as f64 / (m * 1e6);
                    let now = t0.elapsed().as_secs_f64();
                    if at > now {
                        tokio::time::sleep(Duration::from_secs_f64(at - now)).await;
                    }
                }
                let head = format!("POST {path} HTTP/1.1\r\nhost: {host}\r\ncontent-type: application/x-protobuf\r\ncontent-length: {}\r\n\r\n", body.len());
                let mut wait = 20u64;
                let mut unanswered = 0u32;
                let begin = Instant::now();
                loop {
                    if conn.is_none() {
                        match tokio::net::TcpStream::connect(&host).await {
                            Ok(c) => {
                                let _ = c.set_nodelay(true);
                                conn = Some(c)
                            }
                            Err(_) => {
                                if stop.load(Relaxed) {
                                    break 'requests;
                                }
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        }
                    }
                    let (got, written) = {
                        let c = conn.as_mut().unwrap();
                        let (mut rd, mut wr) = c.split();
                        // The answer is read while the body is still going out: a server may refuse before it has the body.
                        let write = async {
                            wr.write_all(head.as_bytes()).await?;
                            wr.write_all(&body).await
                        };
                        let read = answer(&mut rd, &mut buf);
                        tokio::pin!(write);
                        tokio::pin!(read);
                        let mut written = false;
                        let got = loop {
                            tokio::select! {
                                biased;
                                r = &mut read => break r,
                                w = &mut write, if !written => {
                                    written = true;
                                    if w.is_err() {
                                        // the server closed its side: an answer may still be there
                                        break tokio::time::timeout(Duration::from_secs(2), &mut read).await.unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()));
                                    }
                                }
                            }
                        };
                        (got, written)
                    };
                    match got {
                        Ok((200, close)) => {
                            if close || !written {
                                conn = None;
                            }
                            *t.status.entry(200).or_default() += 1;
                            t.lat_us.push(begin.elapsed().as_micros().min(u32::MAX as u128) as u32);
                            t.acks.push((n, unanswered));
                            ok[0].fetch_add(1, Relaxed);
                            ok[1].fetch_add(spans as u64, Relaxed);
                            ok[2].fetch_add(body.len() as u64, Relaxed);
                            break;
                        }
                        Ok((st, close)) => {
                            if close || !written {
                                conn = None;
                            }
                            *t.status.entry(st).or_default() += 1;
                            if !matches!(st, 429 | 502 | 503 | 504) {
                                eprintln!("spurload: request {n}: HTTP {st}, not sent again");
                                break;
                            }
                        }
                        Err(_) => {
                            conn = None;
                            t.lost_conn += 1;
                            unanswered += 1;
                        }
                    }
                    if stop.load(Relaxed) {
                        break 'requests;
                    }
                    tokio::time::sleep(Duration::from_millis(wait)).await; // refused: the same request again, later
                    wait = (wait * 2).min(1000);
                }
            }
            let mut g = all.lock().unwrap();
            g.lat_us.extend(t.lat_us);
            g.acks.extend(t.acks);
            g.lost_conn += t.lost_conn;
            for (k, v) in t.status {
                *g.status.entry(k).or_default() += v;
            }
        }));
    }
    // One line per second: the accepted requests, spans and bytes so far.
    let mut series: Vec<[u64; 3]> = vec![];
    let mut tick = tokio::time::interval_at(tokio::time::Instant::from_std(t0) + Duration::from_secs(1), Duration::from_secs(1));
    let mut left = futures_all(tasks);
    loop {
        tokio::select! {
            _ = &mut left => break,
            _ = tokio::signal::ctrl_c() => stop.store(true, Relaxed),
            _ = tick.tick() => {
                series.push([ok[0].load(Relaxed), ok[1].load(Relaxed), ok[2].load(Relaxed)]);
                if seconds.is_some_and(|s| t0.elapsed().as_secs_f64() >= s) { stop.store(true, Relaxed); }
            }
        }
    }
    let took = t0.elapsed().as_secs_f64();
    let mut t = std::mem::take(&mut *all.lock().unwrap());
    t.lat_us.sort_unstable();
    let q = |p: f64| t.lat_us.get(((p * t.lat_us.len() as f64).ceil() as usize).saturating_sub(1)).map(|x| *x as f64 / 1000.0);
    if let Some(p) = a.opt("acks") {
        t.acks.sort_unstable();
        let mut f = BufWriter::new(std::fs::File::create(p).unwrap());
        for (n, u) in &t.acks {
            writeln!(f, "{n} {u}").unwrap();
        }
    }
    let [r, s, b] = [0, 1, 2].map(|i| ok[i].load(Relaxed));
    // The steady window: --warm seconds cut off at the start, then --window seconds.
    let (warm, window) = (a.num::<usize>("warm").unwrap_or(10), a.num::<usize>("window").unwrap_or(300));
    let steady = (series.len() > warm + 1).then(|| {
        let to = (warm + window).min(series.len() - 1);
        let (x, y, n) = (series[warm], series[to], (to - warm) as f64);
        serde_json::json!({"from_s": warm + 1, "seconds": n, "mb_per_s": (y[2] - x[2]) as f64 / 1e6 / n, "spans_per_s": (y[1] - x[1]) as f64 / n, "requests_per_s": (y[0] - x[0]) as f64 / n})
    });
    let resent = t.acks.iter().filter(|x| x.1 > 0).count();
    let out = serde_json::json!({
        "unix_start": unix0, "conns": conns, "seconds": took, "requests": r, "spans": s, "bytes": b, "mb_per_s": b as f64 / 1e6 / took, "spans_per_s": s as f64 / took,
        "requests_per_s": r as f64 / took, "steady": steady, "offered_mbps": mbps, "from_request": from, "status": t.status, "connections_broken": t.lost_conn,
        "accepted_after_a_try_with_no_answer": resent, "latency_ms": {"p50": q(0.5), "p95": q(0.95), "p99": q(0.99), "max": q(1.0)},
        "accepted_bytes_each_second": series.iter().map(|x| x[2]).collect::<Vec<_>>(),
    });
    match a.opt("out") {
        Some(p) => std::fs::write(p, serde_json::to_vec(&out).unwrap()).unwrap(),
        None => {}
    }
    let mut short = out.clone();
    short.as_object_mut().unwrap().remove("accepted_bytes_each_second");
    println!("{short}");
}

fn futures_all(tasks: Vec<tokio::task::JoinHandle<()>>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        for t in tasks {
            t.await.unwrap();
        }
    })
}

async fn null(a: &Args) {
    let l = tokio::net::TcpListener::bind(a.get("addr")).await.unwrap_or_else(|e| die(e));
    loop {
        let (mut s, _) = l.accept().await.unwrap();
        tokio::spawn(async move {
            let _ = s.set_nodelay(true);
            let mut b = Vec::with_capacity(1 << 20);
            loop {
                b.clear();
                let end = loop {
                    if let Some(p) = b.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    match s.read_buf(&mut b).await {
                        Ok(n) if n > 0 => {}
                        _ => return,
                    }
                };
                let head = String::from_utf8_lossy(&b[..end]).to_ascii_lowercase();
                let n: usize = head.lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse().ok())).unwrap_or(0);
                let mut left = (end + n).saturating_sub(b.len());
                while left > 0 {
                    b.clear();
                    match s.read_buf(&mut b).await {
                        Ok(k) if k > 0 => left = left.saturating_sub(k),
                        _ => return,
                    }
                }
                if s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\n\r\n").await.is_err() {
                    return;
                }
            }
        });
    }
}

/// The trace and span ids (16 + 8 bytes each) of every request in the --acks file of `send`.
fn ids(a: &Args) {
    let p = open_pool(a.get("pool"));
    let mut o = BufWriter::new(std::fs::File::create(a.get("out")).unwrap());
    let mut b = vec![];
    for l in std::fs::read_to_string(a.get("acks")).unwrap().lines() {
        let n: u64 = l.split(' ').next().unwrap().parse().unwrap();
        let i = (n % p.head.requests.len() as u64) as usize;
        let k = p.request(n, &mut b) as usize;
        for (at, _) in &p.idx[p.first[i]..p.first[i] + k] {
            o.write_all(&b[at[0] as usize..at[0] as usize + 16]).unwrap();
            o.write_all(&b[at[1] as usize..at[1] as usize + 8]).unwrap();
        }
    }
    o.flush().unwrap();
}

/// One request of a pool to a file (for a look at the bytes).
fn cut(a: &Args) {
    let p = open_pool(a.get("pool"));
    let mut b = vec![];
    p.request(a.num("request").unwrap_or(0), &mut b);
    std::fs::write(a.get("out"), &b).unwrap();
}

fn main() {
    let mut v = std::env::args().skip(1);
    let cmd = v.next().unwrap_or_default();
    let a = Args::parse(v);
    let rt = || tokio::runtime::Builder::new_multi_thread().worker_threads(a.num("threads").unwrap_or(4)).enable_all().build().unwrap();
    match cmd.as_str() {
        "prep" => prep(&a),
        "truth" => truth(&a),
        "send" => rt().block_on(send(&a)),
        "null" => rt().block_on(null(&a)),
        "cut" => cut(&a),
        "ids" => ids(&a),
        _ => die("prep | truth | send | null | cut | ids (see the head of main.rs)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::{collector::trace::v1::ExportTraceServiceRequest, common::v1::any_value::Value as Av};
    use prost::Message;

    fn data() -> (std::path::PathBuf, String) {
        let d = std::env::temp_dir().join(format!("spurload-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut l = String::new();
        for t in 0..3u32 {
            let tid = format!("{:032x}", 0xabc0 + t);
            for s in 0..5u32 {
                let (kind, name) =
                    [("agent_run", "agent run"), ("model_generation", "llm: m"), ("tool_call", "tool: search")][if s == 0 { 0 } else { 1 + (s % 2) as usize }];
                let v = serde_json::json!({"traceId": tid, "userId": format!("user_{t}"), "spanId": format!("{:016x}", t * 100 + s + 1), "parentSpanId": if s == 0 { None } else { Some(format!("{:016x}", t * 100 + 1)) },
                    "name": name, "spanType": kind, "model": if s % 2 == 0 && s > 0 { Some("m1") } else { None }, "startedAt": 1_700_000_000_000i64 + t as i64 * 50_000 + s as i64, "endedAt": 1_700_000_000_100i64 + t as i64 * 50_000 + s as i64 * 3,
                    "inputTokens": 5, "outputTokens": 7, "error": if s == 3 { Some("boom") } else { None }, "input": format!("in {t} {s}\n\u{2028}x"), "output": format!("out {t} {s}")});
                l += &format!("{v}\n");
            }
        }
        std::fs::write(d.join("spans.ndjson"), l).unwrap();
        let p = d.to_str().unwrap().to_string();
        (d, p)
    }
    fn args(v: &[(&str, &str)]) -> Args {
        Args(v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect())
    }

    /// The bytes decode as OTLP, and every field of round r is the rule applied to the line.
    #[test]
    fn every_round_decodes_and_follows_the_rule() {
        let (d, p) = data();
        for long in [false, true] {
            let out = format!("{p}/pool{long}");
            let mut f = vec![("data", p.as_str()), ("out", out.as_str()), ("spans", "4")];
            if long {
                f.push(("rounds", "3"));
            }
            prep(&args(&f));
            let pool = open_pool(&out);
            let lines = load(&p);
            let by: HashMap<[u8; 8], &Span> = lines.iter().map(|s| (s.span, s)).collect();
            let mut ids = HashSet::new();
            let rounds = if long { 3 } else { 1 };
            let mut last_end = 0;
            for n in 0..rounds * pool.head.requests.len() as u64 {
                let r = n / pool.head.requests.len() as u64;
                let (mt, ms) = pool.head.rule.masks(r);
                let mut b = vec![];
                let k = pool.request(n, &mut b);
                let m = ExportTraceServiceRequest::decode(b.as_slice()).unwrap();
                let sp = &m.resource_spans[0].scope_spans[0].spans;
                assert_eq!(sp.len(), k as usize);
                for s in sp {
                    let id: [u8; 8] = s.span_id.clone().try_into().unwrap();
                    let x = by[&xor(&id, &ms)];
                    assert_eq!(s.trace_id, xor(&x.trace, &mt));
                    assert!(ids.insert((s.trace_id.clone(), s.span_id.clone())));
                    assert_eq!(s.parent_span_id, x.parent.map(|q| xor(&q, &ms).to_vec()).unwrap_or_default());
                    assert_eq!(s.end_time_unix_nano - s.start_time_unix_nano, (x.end - x.start) as u64 * 1_000_000);
                    if !long {
                        assert_eq!(s.start_time_unix_nano, x.start as u64 * 1_000_000);
                    } else {
                        let day = s.start_time_unix_nano as i64 / 1_000_000 - L0;
                        assert!(day >= r as i64 * pool.head.rule.window_ms && day < 7 * DAY + DAY);
                    }
                    assert!(s.end_time_unix_nano >= last_end);
                    last_end = s.end_time_unix_nano;
                    assert_eq!(s.name, x.name);
                    assert_eq!(s.status.as_ref().unwrap().code, if x.error.is_some() { 2 } else { 0 });
                    let get = |k: &str| s.attributes.iter().find(|a| a.key == k).and_then(|a| a.value.clone()).and_then(|v| v.value);
                    let text = |k: &str| match get(k) {
                        Some(Av::StringValue(s)) => Some(s),
                        _ => None,
                    };
                    let (i, o) = match x.kind.as_str() {
                        "model_generation" => ("gen_ai.prompt", "gen_ai.completion"),
                        "tool_call" => ("gen_ai.tool.call.arguments", "gen_ai.tool.call.result"),
                        _ => ("input.value", "output.value"),
                    };
                    assert_eq!(text(i).as_deref(), Some(x.input.as_str()));
                    assert_eq!(text(o).as_deref(), Some(x.output.as_str()));
                    assert_eq!(text("user.id"), x.user);
                }
            }
            assert_eq!(ids.len(), rounds as usize * lines.len());
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn words_of_json_and_of_its_plain_text_are_equal() {
        assert_eq!(words_sha(r#"{"query": "a b\nc", "n": 3}"#), words_sha("query: a b\nc\nn: 3"));
        assert_eq!(words_sha(r#"[{"role": "user", "type": "text", "content": "Hi \u00e9t"}]"#), words_sha("user: Hi \u{e9}t"));
        assert_ne!(words_sha("a b"), words_sha("a c"));
        // The data of a tool keeps every key, also of a list, of an empty value and of a name that a message has.
        assert_eq!(
            data_words_sha(r#"{"id": "orchard", "view_range": [1, 50], "note": null, "content": {"type": "x"}}"#),
            data_words_sha("id: orchard\nview_range:\n  - 1\n  - 50\nnote: null\ncontent:\n  type: x")
        );
        assert_ne!(data_words_sha(r#"{"view_range": [1, 50]}"#), data_words_sha("1 50"));
    }
}
