//! The writer's work for a batch of spans must not grow with the size of the trace (ANU-64). Counts, not times.
//!
//! One test in this file, and the file is a test binary of its own: the counters (`magpiedb::testing::WORK`) are of
//! the whole process.

use magpiedb::*;

const SPANS: u64 = 5_000;
const BATCH: u64 = 100;
const BASE: i64 = 1_700_000_000_000;

/// Span `i` of trace `t`: a tree under span 0, two spans per millisecond. The end, the tokens and the first token
/// come only with the version that ends.
fn span(t: &str, i: u64, ended: bool) -> Span {
    let mut s = Span::new(t, format!("s{i:05}"), if i % 3 == 0 { "tool_call" } else { "model_generation" }, BASE + (i / 2) as i64);
    s.parent_span_id = (i > 0).then(|| format!("s{:05}", (i - 1) / 4));
    s.name = format!("step{}", i % 7);
    s.user_id = Some("u1".into());
    s.session_id = Some("sess".into());
    if ended {
        s.ended_at = Some(s.started_at + 1 + (i * 7919 % 5000) as i64);
        (s.input_tokens, s.output_tokens) = (i % 500, i % 200);
        s.time_to_first_token_ms = Some(i % 700);
    }
    s
}

/// What the summary of the trace must be when every span has ended.
fn want(t: &str) -> (String, i64, Option<i64>, u64, u64, u64, Option<u64>) {
    let all: Vec<Span> = (0..SPANS).map(|i| span(t, i, true)).collect();
    let first_token = all.iter().map(|s| s.started_at + s.time_to_first_token_ms.unwrap() as i64).min().unwrap() - BASE;
    ("s00000".into(), BASE, all.iter().filter_map(|s| s.ended_at).max(), SPANS, all.iter().map(|s| s.input_tokens).sum(), all.iter().map(|s| s.output_tokens).sum(), Some(first_token as u64))
}

/// Two traces of 5,000 spans grow in batches of 100, with a commit per batch. Trace `w` by `write`. Trace `u` by
/// `upsert`, as a live agent writes: every 4th span when it starts and again in the next batch when it ends.
///
/// From 256 spans on a trace is a big one: the counted work of a batch is then the same for every batch, whatever
/// the size of the trace (8,125 here; 7,750 of it is the look of each `upsert` at the spans of its own batch that
/// are not committed yet, always fewer than 256). One thing comes on top, now and then: a replaced span leaves a
/// hole in the list of the trace, and when there is one hole for 8 spans a pass over the list closes them. That is
/// at most 9 looks per replaced span plus 16, so 241 per batch of 25 replaced spans when spread over the batches.
/// Below 256 spans the writer looks at each span of the trace, so the second and third batch cost more than the
/// last. Before ANU-64 the last batch cost 33 times the second (19,975 and 658,375): each `upsert` passed over the
/// spans the trace had, and each commit over all of them.
#[test]
fn the_work_of_a_batch_does_not_grow_with_the_trace() {
    let dir = std::env::temp_dir().join(format!("magpie-bigtrace-work-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    // Facts looked at in `apply`, facts passed over and summarized at the commit, span documents read back.
    let work = || testing::work_now()[..4].iter().sum::<u64>();
    let mut per_batch = Vec::new();
    let mut open: Vec<u64> = Vec::new();
    for b in 0..SPANS / BATCH {
        let before = work();
        let mut batch: Vec<Span> = open.drain(..).map(|i| span("u", i, true)).collect();
        for i in b * BATCH..(b + 1) * BATCH {
            batch.push(span("u", i, i % 4 != 0));
            if i % 4 == 0 {
                open.push(i);
            }
        }
        st.upsert(batch).unwrap();
        st.write((b * BATCH..(b + 1) * BATCH).map(|i| span("w", i, true))).unwrap();
        st.commit().unwrap();
        per_batch.push(work() - before);
    }
    st.upsert(open.drain(..).map(|i| span("u", i, true))).unwrap();
    st.commit().unwrap();

    // The counts are worth something only if the store is right.
    let got = st.find_traces(&TraceQuery { limit: 5, sort: Sort::Oldest, ..Default::default() }).unwrap();
    assert_eq!(got.count, 2);
    for t in &got.traces {
        let have = (t.root_span_id.clone(), t.started_at, t.ended_at, t.span_count, t.input_tokens, t.output_tokens, t.time_to_first_token_ms);
        assert_eq!(have, want(&t.trace_id), "the summary of trace {}", t.trace_id);
    }
    assert_eq!(st.span_count(), 2 * SPANS);
    let row = st.get_session("sess").unwrap().unwrap().session;
    assert_eq!((row.trace_count, row.span_count, row.input_tokens), (2, 2 * SPANS, 2 * want("u").4));

    let (second, last) = (per_batch[1], *per_batch.last().unwrap());
    eprintln!("work per batch: first {}, second {second}, middle {}, last {last}", per_batch[0], per_batch[per_batch.len() / 2]);
    assert!(second > 0 && last <= second, "the work of a batch grew with the trace: {per_batch:?}");
    // The batches of the big traces (from the fourth: both traces have passed 256 spans): none below the last, and
    // all together at most the last one plus the share of the hole-closing passes, each.
    let big = &per_batch[3..];
    assert!(big.iter().all(|w| *w >= last), "a batch of a big trace cost less than the last: {per_batch:?}");
    assert!(big.iter().sum::<u64>() <= big.len() as u64 * (last + 9 * 25 + 16), "the work of the batches of a big trace grew: {per_batch:?}");
    st.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
