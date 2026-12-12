// Copy to crates/core/tests/lookup_compat.rs in each build. Run old, new, old, new on one fresh directory.
use magpiedb::*;

#[test]
fn append() -> Result<()> {
    let n: usize = std::env::var("STEP").unwrap().parse().unwrap();
    let st = Store::open(std::env::var("FOLDER").unwrap(), Options { trace_cache_spans: 0, commit_interval: None, ..Options::default() })?;
    assert_eq!((st.trace_count(), st.span_count()), (u64::from(n > 0), n as u64));
    st.write([Span::new("return", n.to_string(), "tool_call", n as i64)])?;
    st.commit()?;
    let t = st.find_traces(&TraceQuery { limit: 3, ..Default::default() })?.traces;
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].span_count, n as u64 + 1);
    assert_eq!(st.get_trace("return")?.len(), n + 1);
    println!("step={n} summaries=1 spans={}", t[0].span_count);
    st.close()
}
