//! ANU-93: a query struct made with `..Default::default()` in Rust has the limit of its JSON form
//! (`DEFAULT_LIMIT`, 50), not 0. Before, `SearchQuery`, `TraceQuery` and `SessionQuery` derived `Default`, so
//! `limit` was 0 and a Rust caller got the count and no rows.

use magpiedb::*;

#[test]
fn rust_default_of_a_query_is_its_json_default() {
    let d = std::env::temp_dir().join(format!("magpie-defaults-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&d).unwrap();
    let st = Store::open(&d, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let mut s = Span::new("t1", "a", "agent_run", 1000);
    s.session_id = Some("s1".into());
    st.write([s]).unwrap();
    st.commit().unwrap();

    // The same limit as the JSON form with no `limit`.
    let json = |text: &str| -> usize {
        let q: TraceQuery = serde_json::from_str(text).unwrap();
        q.limit
    };
    assert_eq!(json("{}"), DEFAULT_LIMIT);
    assert_eq!(SearchQuery::default().limit, DEFAULT_LIMIT);
    assert_eq!(TraceQuery::default().limit, DEFAULT_LIMIT);
    assert_eq!(SessionQuery::default().limit, DEFAULT_LIMIT);

    // And so a query made in Rust with no limit gives rows.
    let spans = st.search_query(&SearchQuery { filter: Filter { kind: Some("agent_run".into()), ..Default::default() }, ..Default::default() }).unwrap();
    assert_eq!(spans.spans.len(), 1);
    let traces = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some("t1".into()), ..Default::default() }, ..Default::default() }).unwrap();
    assert_eq!((traces.count, traces.traces.len()), (1, 1));
    let sessions = st.find_sessions(&SessionQuery { sort: Sort::Oldest, ..Default::default() }).unwrap();
    assert_eq!((sessions.count, sessions.sessions.len()), (1, 1));
    // The rest of the default is unchanged: no condition, newest first, no cursor, no previews.
    let t = TraceQuery::default();
    assert!(t.root.is_none() && t.any_span.is_empty() && t.any_score.is_empty() && t.cursor.is_none() && t.preview_chars.is_none());
    assert_eq!(t.sort, Sort::Newest);
    let s = SearchQuery::default();
    assert!(s.cursor.is_none() && s.preview_chars.is_none() && s.sort == Sort::Newest);
    st.close().unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}
