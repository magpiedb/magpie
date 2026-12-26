//! What a page of span ids costs. The text is synthetic: nothing here comes from a real store.
//!   ids make  <folder> <spans>           a store: traces of 9, 50, 2,000 and 10,000 spans, once at the
//!                                        start and once in the middle (MIDDLE), between traces of 5 to 60
//!   ids <case> <folder> <repeats>        one line: the case, a hash of the whole answer, the best and the middle time
//! `run.sh` copies this file to crates/core/examples/ and builds it once for each of the two builds.
use magpiedb::*;
use std::hash::{Hash, Hasher};
use std::time::Instant;

/// The number of the first big trace in the middle: about 390,000 spans come before it. It lies in a segment with many
/// more other ids, so its ids share fewer blocks of the dictionary.
const MIDDLE: u64 = 12_000;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn trace_id(t: u64) -> String {
    let mut r = Rng(t);
    format!("{:016x}{:016x}", r.next(), r.next())
}

fn make(dir: &str, spans: u64) -> Result<()> {
    let st = Store::open(dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let (mut r, mut n, mut t, mut buf) = (Rng(1 << 40), 0, 0, vec![]);
    while n < spans {
        let len = [9, 50, 2_000, 10_000].get(if t < MIDDLE { t } else { t - MIDDLE } as usize).copied().unwrap_or_else(|| 5 + r.next() % 56);
        let mut parent: Option<String> = None;
        for i in 0..len {
            let kind = ["tool_call", "model_generation", "chain"][(i % 3) as usize];
            let mut s = Span::new(trace_id(t), format!("{:016x}", r.next()), kind, 1_790_000_000_000 + (t * 40_000 + i * 37) as i64);
            (s.name, s.ended_at, s.parent_span_id) = (format!("step {}", r.next() % 10), Some(s.started_at + 20), parent.clone());
            (s.input, s.output) = (format!("question {}", r.next() % 5_000), format!("answer {}", r.next() % 5_000));
            parent.get_or_insert_with(|| s.span_id.clone());
            buf.push(s);
        }
        (n, t) = (n + len, t + 1);
        if buf.len() > 5_000 {
            st.write(std::mem::take(&mut buf))?;
        }
    }
    st.write(buf)?;
    st.commit()?;
    let segments = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| s.docs).collect::<Vec<_>>();
    println!("{n} spans, {t} traces, documents per segment of the spans {segments:?}");
    st.close()
}

#[derive(Debug)]
#[allow(dead_code)] // read by `Debug`: the hash
pub enum Page {
    Tree(TraceSpanList),
    List(SpanList),
    Traces(TraceList),
}

/// The only function that callgrind counts (`--toggle-collect`).
#[inline(never)]
#[no_mangle]
pub fn measured(call: &dyn Fn() -> Page) -> Page {
    call()
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (case, dir, n) = (a[1].as_str(), a[2].as_str(), a[3].parse::<u64>().unwrap());
    if case == "make" {
        return make(dir, n);
    }
    let st = Store::open(dir, Options { read_only: true, ..Default::default() })?;
    testing::SPREAD_DOCS.set(u64::MAX); // one thread: callgrind counts all of the call
    let tree = |t: u64, limit: usize| Page::Tree(st.trace_spans(&TraceSpansQuery { trace_id: trace_id(t), limit, cursor: None }).unwrap());
    let list = |filter: Filter, limit: usize| Page::List(st.search_query(&SearchQuery { filter, limit, ..Default::default() }).unwrap());
    let of = |t: u64| Filter { trace_id: Some(trace_id(t)), ..Default::default() };
    let kind = || Filter { kind: Some("tool_call".into()), ..Default::default() };
    let (case, first) = case.strip_suffix("-middle").map_or((case, 0), |c| (c, MIDDLE));
    let call: Box<dyn Fn() -> Page> = match case {
        "tree-9" => Box::new(|| tree(first, 2_000)),
        "tree-50" => Box::new(|| tree(first + 1, 2_000)),
        "tree-2000" => Box::new(|| tree(first + 2, 2_000)),
        "tree-2000-of-10000" => Box::new(|| tree(first + 3, 2_000)),
        "search-9-in-trace" => Box::new(|| list(of(first), 50)),
        "search-50-in-trace" => Box::new(|| list(of(first + 3), 50)),
        "search-1000-in-trace" => Box::new(|| list(of(first + 3), 1_000)),
        "search-9" => Box::new(|| list(kind(), 9)),
        "search-50" => Box::new(|| list(kind(), 50)),
        "search-1000" => Box::new(|| list(kind(), 1_000)),
        "traces-50" => Box::new(|| Page::Traces(st.find_traces(&TraceQuery::default()).unwrap())),
        _ => panic!("no case {case}"),
    };
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", call()).hash(&mut hash); // also warms the call that is counted
    let mut ms: Vec<f64> = (0..n)
        .map(|_| {
            let from = Instant::now();
            std::hint::black_box(measured(&*call));
            from.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!("{} answer {:016x} best {:.3} ms, middle {:.3} ms", a[1], hash.finish(), ms[0], ms[ms.len() / 2]);
    Ok(())
}
