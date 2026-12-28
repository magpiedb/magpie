use magpiedb::*;

fn span(t: &str, s: &str, parent: Option<&str>, kind: &str, at: i64, input: &str) -> Span {
    let mut x = Span::new(t, s, kind, at);
    x.parent_span_id = parent.map(Into::into);
    x.input = input.into();
    x.user_id = Some("u1".into());
    x
}

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-smoke-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn words(t: &str) -> Filter {
    Filter { text: Some(Text::words(t)), ..Default::default() }
}

#[test]
fn smoke() -> Result<()> {
    let dir = dir("basic");
    let st = Store::open(&dir, Options::default())?;
    let mut a = span("t1", "r1", None, "agent_run", 100, "hello world");
    a.ended_at = Some(150);
    a.name = "support agent".into();
    let mut m = span("t1", "m1", Some("r1"), "model_generation", 110, "alpha beta gamma");
    m.model = Some("gpt".into());
    m.input_tokens = 10;
    m.output_tokens = 5;
    m.cost = Some(0.0000012);
    let mut tool = span("t1", "c1", Some("r1"), "tool_call", 120, "gamma beta alpha");
    tool.error = Some("boom".into());
    tool.attributes = Some(serde_json::json!({"k": 1, "user": {"plan": "pro"}, "ok": true}));
    tool.tags = vec!["prod".into(), "eu".into()];
    tool.events = Some(serde_json::json!([{"name": "exception"}]));
    let b = span("t2", "r2", None, "agent_run", 200, "Hello again");
    assert_eq!(st.write(vec![a, m, tool.clone(), b])?, 4);
    st.commit()?;
    assert_eq!((st.span_count(), st.trace_count()), (4, 2));

    assert_eq!(st.count(&words("hello"))?, 2);
    assert_eq!(st.count(&Filter::default())?, 4); // spans only: summaries are not counted
    assert_eq!(st.count(&Filter { text: Some(Text::phrase("alpha beta gamma")), ..Default::default() })?, 1);
    let hits = st.search(&words("hello"), Sort::Newest, 10)?;
    assert_eq!(hits.iter().map(|h| h.span_id.as_str()).collect::<Vec<_>>(), ["r2", "r1"]);
    assert_eq!(hits[1].trace_id, "t1");
    let tr = st.get_trace("t1")?;
    assert_eq!(tr.len(), 3);
    assert_eq!(tr[2], tool); // every field comes back
    assert_eq!(tr[1].cost, Some(0.0000012));
    // attributes: exact match on string, number, bool, nested path
    let attr = |p: &str, v: serde_json::Value| Filter { attributes: vec![(p.into(), v)], ..Default::default() };
    assert_eq!(st.count(&attr("user.plan", "pro".into()))?, 1);
    assert_eq!(st.count(&attr("k", 1.into()))?, 1);
    assert_eq!(st.count(&attr("ok", true.into()))?, 1);
    assert_eq!(st.count(&attr("k", 2.into()))?, 0);
    assert_eq!(st.count(&Filter { tag: Some("eu".into()), ..Default::default() })?, 1);

    // cross-span: answered from the summary (facts), and by a join (text)
    let both = |any_span: Vec<Filter>| TraceQuery { any_span, limit: 10, ..Default::default() };
    let tl = st.find_traces(&both(vec![
        Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() },
        Filter { kind: Some("model_generation".into()), model: Some("gpt".into()), ..Default::default() },
    ]))?;
    assert_eq!(tl.count, 1);
    let t = &tl.traces[0];
    assert_eq!((t.trace_id.as_str(), t.root_span_id.as_str(), t.started_at, t.ended_at), ("t1", "r1", 100, Some(150)));
    assert_eq!((t.span_count, t.error_count, t.input_tokens, t.output_tokens, t.cost_nanos), (3, 1, 10, 5, 1200));
    assert_eq!((t.name.as_deref(), t.user_id.as_deref()), (Some("support agent"), Some("u1")));
    assert_eq!(st.find_traces(&both(vec![words("gamma"), Filter { model: Some("gpt".into()), ..Default::default() }]))?.count, 1);
    // one span must hold both: no model_generation span failed
    assert_eq!(st.find_traces(&both(vec![Filter { kind: Some("model_generation".into()), has_error: Some(true), ..Default::default() }]))?.count, 0);
    let all = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?;
    assert_eq!(all.traces.iter().map(|t| t.trace_id.as_str()).collect::<Vec<_>>(), ["t2", "t1"]);
    let by = |f: TraceFilter| st.find_traces(&TraceQuery { filter: f, limit: 10, ..Default::default() }).map(|l| l.count);
    assert_eq!(by(TraceFilter { has_error: Some(true), ..Default::default() })?, 1);
    assert_eq!(by(TraceFilter { has_error: Some(false), ..Default::default() })?, 1);
    assert_eq!(by(TraceFilter { tag: Some("prod".into()), user_id: Some("u1".into()), from: Some(100), to: Some(200), ..Default::default() })?, 1);

    let g = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Model), &[Metric::TotalTokens, Metric::CostNanos])?;
    assert_eq!(g, vec![
        GroupRow { key: GroupKey::Missing, key2: None, count: 3, sums: vec![0, 0], percentiles: vec![] },
        GroupRow { key: GroupKey::Str("gpt".into()), key2: None, count: 1, sums: vec![15, 1200], percentiles: vec![] },
    ]);
    let g = st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: 100 }, &[Metric::DurationMs])?;
    assert_eq!(g.iter().map(|r| (r.key.clone(), r.count, r.sums[0])).collect::<Vec<_>>(),
        vec![(GroupKey::Time(100), 3, 50), (GroupKey::Time(200), 1, 0)]);
    // a second writer on the same directory is refused
    assert!(Store::open(&dir, Options::default()).is_err());
    let ro = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
    assert_eq!(ro.span_count(), 4);
    assert!(matches!(ro.write(vec![]), Err(Error::ReadOnly)));
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A span written at start and again at end; a trace that grows over commits; late scores; delete.
#[test]
fn updates_scores_delete() -> Result<()> {
    let dir = dir("updates");
    let st = Store::open(&dir, Options::default())?;
    let trace = |st: &Store| -> Result<TraceRef> {
        Ok(st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some("t".into()), ..Default::default() }, limit: 1, ..Default::default() })?.traces.remove(0))
    };
    // commit 1: the root starts
    st.upsert(vec![span("t", "root", None, "agent_run", 10, "start")])?;
    st.commit()?;
    assert_eq!((trace(&st)?.span_count, trace(&st)?.ended_at), (1, None));
    // commit 2: a child starts and ends in one commit (two upserts of the same span), the root is still open
    let mut child = span("t", "c", Some("root"), "tool_call", 20, "running");
    st.upsert(vec![child.clone()])?;
    child.ended_at = Some(30);
    child.input_tokens = 7;
    child.error = Some("failed".into());
    st.upsert(vec![child])?;
    st.commit()?;
    let t = trace(&st)?;
    assert_eq!((t.span_count, t.error_count, t.input_tokens, t.ended_at), (2, 1, 7, Some(30)));
    // commit 3: the root ends: replaces its version from commit 1
    let mut root = span("t", "root", None, "agent_run", 10, "start");
    root.ended_at = Some(40);
    root.output = "done".into();
    st.upsert(vec![root])?;
    st.commit()?;
    let t = trace(&st)?;
    assert_eq!((t.span_count, t.ended_at, st.span_count(), st.trace_count()), (2, Some(40), 2, 1));
    assert_eq!(st.get_trace("t")?.iter().map(|s| (s.span_id.clone(), s.ended_at)).collect::<Vec<_>>(),
        [("root".to_string(), Some(40)), ("c".to_string(), Some(30))]);
    assert_eq!(st.count(&words("done"))?, 1);
    // `write` does not replace: the same span twice is two spans, and the summary says so
    st.write(vec![span("dup", "s", None, "agent_run", 1, "x"), span("dup", "s", None, "agent_run", 1, "x")])?;
    st.commit()?;
    assert_eq!(st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some("dup".into()), ..Default::default() }, limit: 1, ..Default::default() })?.traces[0].span_count, 2);

    // scores arrive later; the same (trace, span, name, source) replaces
    let mut s1 = Score::new("t", "helpful", 0.2, 100);
    s1.source = Some("human".into());
    let mut s2 = s1.clone();
    s2.value = 0.9;
    s2.comment = Some("changed my mind".into());
    let mut s3 = Score::new("t", "toxicity", 0.0, 90);
    s3.span_id = Some("c".into());
    s3.label = Some("pass".into());
    st.write_scores(vec![s1, s3.clone()])?;
    st.commit()?;
    st.write_scores(vec![s2.clone()])?;
    st.commit()?;
    assert_eq!(st.get_scores("t")?, vec![s3, s2]);
    let scored = |f: ScoreFilter| st.find_traces(&TraceQuery { any_score: vec![f], limit: 10, ..Default::default() }).map(|l| l.count);
    assert_eq!(scored(ScoreFilter { name: "helpful".into(), min: Some(0.5), ..Default::default() })?, 1);
    assert_eq!(scored(ScoreFilter { name: "helpful".into(), max: Some(0.5), ..Default::default() })?, 0);
    assert_eq!(scored(ScoreFilter { name: "toxicity".into(), label: Some("pass".into()), ..Default::default() })?, 1);
    assert_eq!((st.span_count(), st.count(&Filter { trace_id: Some("t".into()), ..Default::default() })?), (4, 2)); // scores are not spans

    // delete a trace: spans, scores and summary go
    st.delete_trace("t")?;
    st.commit()?;
    assert_eq!((st.get_trace("t")?.len(), st.get_scores("t")?.len(), st.trace_count(), st.span_count()), (0, 0, 1, 2));
    // delete, then write the same trace id again in one commit
    st.delete_trace("dup")?;
    st.write(vec![span("dup", "new", None, "agent_run", 5, "y")])?;
    st.commit()?;
    assert_eq!((st.span_count(), st.trace_count(), st.get_trace("dup")?[0].span_id.as_str()), (1, 1, "new"));

    // reopen: same data; a store made by another schema version is refused cleanly
    st.close()?;
    let st = Store::open(&dir, Options::default())?;
    assert_eq!((st.span_count(), st.trace_count()), (1, 1));
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn text_in_any_language_and_long_tokens() -> Result<()> {
    for cluster in [false, true] {
        let dir = dir(if cluster { "text-clustered" } else { "text" });
        let st = Store::open(&dir, Options { cluster_by_trace: cluster, ..Default::default() })?;
        let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        st.write(vec![
            span("zh", "a", None, "agent_run", 1, "错误: 内存不足, 请重试"),
            span("ja", "b", None, "agent_run", 2, "東京タワーに行きました"),
            span("id", "c", None, "agent_run", 3, &format!("commit {sha} failed")),
            span("zh", "d", Some("a"), "tool_call", 4, "内存 足够"),
        ])?;
        st.commit()?;
        let phrase = |t: &str| st.count(&Filter { text: Some(Text::phrase(t)), ..Default::default() });
        assert_eq!(phrase("内存不足")?, 1);
        assert_eq!(phrase("内存")?, 2);
        assert_eq!(phrase("足不存内")?, 0);
        assert_eq!(phrase("東京タワー")?, 1);
        assert_eq!(st.count(&words(sha))?, 1); // a 64-character hash is one searchable word
        assert_eq!(phrase(&format!("commit {sha} failed"))?, 1);
        assert_eq!(st.get_trace("zh")?.len(), 2);
        st.close()?;
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// The write log: a copy of the store folder made before any commit holds the writes only in the log.
/// Opening the copy must apply them once, and a second open must not apply them again.
#[test]
fn write_log_replays_once() -> Result<()> {
    let (dir, copy) = (dir("wal"), dir("wal-copy"));
    let manual = || Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
    let st = Store::open(&dir, manual())?;
    st.write(vec![span("t", "a", None, "agent_run", 1, "committed")])?;
    st.commit()?;
    st.upsert(vec![span("t", "b", Some("a"), "tool_call", 2, "only in the log")])?;
    st.upsert(vec![span("t", "a", None, "agent_run", 1, "replaced in the log")])?;
    st.write_scores(vec![Score::new("t", "quality", 1.0, 5)])?;
    st.write(vec![span("gone", "x", None, "agent_run", 3, "deleted in the log")])?;
    st.delete_trace("gone")?;
    // a "crash": copy the files as they are now (nothing above is committed), without the lock file
    magpiedb::testing::copy_layout(&dir, &copy)?; // the copy has the layout of the store
    std::fs::create_dir_all(magpiedb::testing::live(&copy).join("wal"))?;
    std::fs::create_dir_all(magpiedb::testing::live(&copy).join("traces"))?;
    for sub in ["", "wal", "traces"] {
        for e in std::fs::read_dir(magpiedb::testing::live(&dir).join(sub))? {
            let p = e?.path();
            let name = p.file_name().unwrap().to_string_lossy();
            // Not Tantivy's short-lived files (`..managed.json.PID.N.tmp`): one can go during its copy.
            if p.is_file() && !name.contains("lock") && !name.ends_with(".tmp") {
                // A file the open store deletes during the copy is not part of the "crash".
                match std::fs::copy(&p, magpiedb::testing::live(&copy).join(sub).join(p.file_name().unwrap())) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    r => {
                        r?;
                    }
                }
            }
        }
    }
    assert_eq!(st.span_count(), 1); // the original has not committed
    for _ in 0..2 {
        let c = Store::open(&copy, manual())?;
        assert_eq!((c.span_count(), c.trace_count(), c.get_scores("t")?.len()), (2, 1, 1));
        assert_eq!(c.count(&words("replaced"))?, 1);
        assert_eq!(c.count(&words("committed"))?, 0);
        assert_eq!(c.find_traces(&TraceQuery { limit: 5, ..Default::default() })?.traces[0].span_count, 2);
        c.close()?;
    }
    // auto commit: no call to commit, the span becomes searchable on the timer
    let auto = Store::open(&copy, Options { commit_interval: Some(std::time::Duration::from_millis(50)), ..Default::default() })?;
    auto.write(vec![span("t2", "z", None, "agent_run", 9, "timer")])?;
    let t0 = std::time::Instant::now();
    while auto.count(&words("timer"))? == 0 {
        assert!(t0.elapsed().as_secs() < 5, "the commit timer did not commit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(auto); // drop without close: the lock is free again
    Store::open(&copy, manual())?.close()?;
    st.close()?;
    for d in [dir, copy] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Numbers must come back from the write log bit for bit (JSON needs the exact float parser for that).
#[test]
fn write_log_keeps_floats_exact() -> Result<()> {
    let (dir, copy) = (dir("wal-float"), dir("wal-float-copy"));
    let manual = || Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
    let st = Store::open(&dir, manual())?;
    let values = [1.1600000000000001, 0.1 + 0.2, 1e-7, 123456789.12345679, f64::MIN_POSITIVE];
    st.write_scores(values.iter().enumerate().map(|(i, v)| Score::new("t", format!("s{i}"), *v, i as i64)))?;
    let mut s = span("t", "a", None, "agent_run", 1, "x");
    s.attributes = Some(serde_json::json!({"temperature": 0.30000000000000004}));
    st.write(vec![s.clone()])?;
    magpiedb::testing::copy_layout(&dir, &copy)?; // the copy has the layout of the store
    std::fs::create_dir_all(magpiedb::testing::live(&copy).join("wal"))?;
    std::fs::create_dir_all(magpiedb::testing::live(&copy).join("traces"))?;
    for sub in ["", "wal", "traces"] {
        for e in std::fs::read_dir(magpiedb::testing::live(&dir).join(sub))? {
            let p = e?.path();
            let name = p.file_name().unwrap().to_string_lossy();
            // Not Tantivy's short-lived files (`..managed.json.PID.N.tmp`): one can go during its copy.
            if p.is_file() && !name.contains("lock") && !name.ends_with(".tmp") {
                // A file the open store deletes during the copy is not part of the "crash".
                match std::fs::copy(&p, magpiedb::testing::live(&copy).join(sub).join(p.file_name().unwrap())) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    r => {
                        r?;
                    }
                }
            }
        }
    }
    let c = Store::open(&copy, manual())?;
    let got: Vec<u64> = c.get_scores("t")?.iter().map(|s| s.value.to_bits()).collect();
    assert_eq!(got, values.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
    assert_eq!(c.get_trace("t")?[0].attributes, s.attributes);
    c.close()?;
    st.close()?;
    for d in [dir, copy] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The child half of `crash_between_the_two_commits`. Does nothing unless that test started it.
#[test]
fn crash_between_the_two_commits_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_CHILD_DIR") else { return Ok(()) };
    let durability = match std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    let st = Store::open(&dir, Options { commit_interval: None, durability, ..Default::default() })?;
    let failed = |mut s: Span| {
        s.status = Status::Error;
        s
    };
    let in_session = |mut s: Span, id: &str| {
        s.session_id = Some(id.into());
        s
    };
    st.write(vec![in_session(span("a", "r", None, "agent_run", 1, "first"), "s1"), failed(span("a", "x", Some("r"), "tool_call", 2, "second"))])?;
    st.write(vec![in_session(failed(span("gone", "r", None, "agent_run", 3, "doomed")), "s2")])?;
    st.write_scores(vec![Score::new("a", "quality", 0.5, 4)])?;
    st.commit()?;
    // The commit that stops half way: one more span, a replaced span, a new trace, a new score value, a delete, and
    // trace a moves from session s1 to s3 (its root is replaced). Session rows: s1 {a}, s2 {gone} before; s1 {new},
    // s3 {a} after.
    st.write(vec![span("a", "y", Some("r"), "model_generation", 5, "third")])?;
    st.upsert(vec![span("a", "x", Some("r"), "tool_call", 2, "second replaced")])?;
    st.upsert(vec![in_session(span("a", "r", None, "agent_run", 1, "first"), "s3")])?;
    st.write(vec![in_session(failed(span("new", "r", None, "agent_run", 6, "fresh")), "s1")])?;
    st.write_scores(vec![Score::new("a", "quality", 0.9, 7)])?;
    st.delete_trace("gone")?;
    testing::ABORT_BETWEEN_COMMITS.store(true, std::sync::atomic::Ordering::Relaxed);
    st.commit()?;
    unreachable!("the commit did not stop the process");
}

/// A crash after the traces index committed and before the span index did. The summaries must match the spans
/// after open, and with the write log on, nothing written is lost.
#[test]
fn crash_between_the_two_commits() -> Result<()> {
    for durability in ["none", "os", "disk"] {
        let d = dir(&format!("between-{durability}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["crash_between_the_two_commits_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_CHILD_DIR", &d)
            .env("MAGPIE_CHILD_DURABILITY", durability)
            .output()?;
        assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        let st = Store::open(&d, Options { commit_interval: None, ..Default::default() })?;
        let traces = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?;
        for t in &traces.traces {
            let spans = st.get_trace(&t.trace_id)?;
            assert_eq!(t.span_count, spans.len() as u64, "{durability}: summary of {}", t.trace_id);
            assert_eq!(t.started_at, spans.iter().map(|s| s.started_at).min().unwrap(), "{durability}: summary of {}", t.trace_id);
        }
        let ids: Vec<&str> = traces.traces.iter().map(|t| t.trace_id.as_str()).collect();
        if durability == "none" {
            // No log: the half-done commit is lost, and the summaries are back to the commit before it.
            assert_eq!(ids, ["gone", "a"], "{durability}");
            assert_eq!((st.get_trace("a")?.len(), st.count(&words("replaced"))?, st.span_count()), (2, 0, 3));
        } else {
            // The log applies the lost commit again.
            assert_eq!(ids, ["new", "a"], "{durability}");
            assert_eq!((st.get_trace("a")?.len(), st.count(&words("replaced"))?, st.span_count()), (3, 1, 4));
            assert_eq!(st.get_scores("a")?.iter().map(|s| s.value).collect::<Vec<_>>(), [0.9]);
            assert!(st.get_scores("gone")?.is_empty());
        }
        assert_eq!(st.trace_count(), ids.len() as u64, "{durability}");
        // Session rows (newest first) agree with the traces: the repair takes the half-done commit's rows back too.
        let rows: Vec<(String, u64, String, String)> = st
            .find_sessions(&SessionQuery { limit: 10, ..Default::default() })?
            .sessions
            .into_iter()
            .map(|r| (r.session_id, r.trace_count, r.first_trace_id, r.first_input))
            .collect();
        let row = |s: &str, t: &str, input: &str| (s.to_string(), 1, t.to_string(), input.to_string());
        let want = if durability == "none" { vec![row("s2", "gone", "doomed"), row("s1", "a", "first")] } else { vec![row("s1", "new", "fresh"), row("s3", "a", "first")] };
        assert_eq!(rows, want, "{durability}");
        assert_eq!(st.get_session("s2")?.is_some(), durability == "none", "{durability}");
        // A text join reads trace numbers: a summary and its spans must agree on the number after the repair.
        let with = |w: &str| -> Result<Vec<String>> {
            let q = TraceQuery { any_span: vec![words(w)], limit: 10, ..Default::default() };
            Ok(st.find_traces(&q)?.traces.into_iter().map(|t| t.trace_id).collect())
        };
        assert_eq!(with("first")?, ["a"], "{durability}");
        assert_eq!(with("doomed")?.len(), usize::from(durability == "none"), "{durability}");
        assert_eq!(with("fresh")?.len(), usize::from(durability != "none"), "{durability}");
        // Saved sums (no filter: whole hours, read from rows) must count the same spans as the store holds.
        let rows = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Kind), &[Metric::TotalTokens, Metric::ErrorCount])?;
        assert_eq!(rows.iter().map(|r| r.count).sum::<u64>(), st.span_count(), "{durability}: {rows:?}");
        // failed: a/x and gone/r before the lost commit; after it only new/r (a/x was replaced by a span that did not fail)
        let errors = rows.iter().map(|r| r.sums[1]).sum::<u64>();
        assert_eq!((errors, st.count(&Filter { has_error: Some(true), ..Default::default() })?), if durability == "none" { (2, 2) } else { (1, 1) }, "{durability}: {rows:?}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Saved sums follow replaced and deleted spans, and agree with a scan of the spans.
#[test]
fn saved_sums_follow_updates() -> Result<()> {
    let dir = dir("rollup");
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    const H: i64 = 3_600_000;
    let gen = |t: &str, s: &str, at: i64, model: &str, tokens: u64| {
        let mut x = span(t, s, None, "model_generation", at, "w");
        x.model = Some(model.into());
        x.input_tokens = tokens;
        x.output_tokens = 1;
        x.ended_at = Some(at + 10);
        x
    };
    st.write(vec![gen("a", "1", 0, "m1", 5), gen("a", "2", H + 1, "m1", 7), gen("b", "1", 2 * H, "m2", 11)])?;
    st.commit()?;
    st.upsert(vec![gen("a", "2", H + 1, "m2", 100)])?; // same span, new model and tokens
    st.commit()?;
    st.delete_trace("b")?;
    st.write(vec![gen("c", "1", 3 * H - 1, "m1", u64::MAX - 1)])?; // a huge sum stays exact
    st.commit()?;
    let ms = [Metric::InputTokens, Metric::TotalTokens, Metric::DurationMs];
    let by_model = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Model), &ms);
    assert!(by_model.is_err(), "m1 input tokens do not fit in 64 bits: {by_model:?}");
    let f = Filter { kind: Some("model_generation".into()), from: Some(-5), to: Some(3 * H - 1), ..Default::default() };
    let rows = st.aggregate(&f, GroupBy::Time { bucket_ms: H }, &ms)?;
    let got: Vec<(GroupKey, u64, Vec<u64>)> = rows.into_iter().map(|r| (r.key, r.count, r.sums)).collect();
    assert_eq!(got, vec![(GroupKey::Time(0), 1, vec![5, 6, 10]), (GroupKey::Time(H), 1, vec![100, 101, 10])]);
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// JSON in prompts: words after `\n` are found. Flat OpenTelemetry keys with dots match a dotted path.
#[test]
fn json_text_and_dotted_attribute_keys() -> Result<()> {
    let dir = dir("json");
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    let mut a = span("t", "a", None, "agent_run", 1, r#"[{"role":"user","content":"hi\nRefund policy please"}]"#);
    a.attributes = Some(serde_json::json!({"gen_ai.request.model": "gpt-x", "user": {"plan": "pro"}}));
    st.write(vec![a])?;
    st.commit()?;
    assert_eq!(st.count(&words("refund"))?, 1);
    assert_eq!(st.count(&Filter { text: Some(Text::phrase("refund policy")), ..Default::default() })?, 1);
    let attr = |k: &str, v: &str| Filter { attributes: vec![(k.into(), serde_json::json!(v))], ..Default::default() };
    assert_eq!(st.count(&attr("gen_ai.request.model", "gpt-x"))?, 1);
    assert_eq!(st.count(&attr("user.plan", "pro"))?, 1);
    assert_eq!(st.count(&attr("gen_ai.request", "gpt-x"))?, 0);
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Files of a commit that did not finish (left by a crash) are deleted when a writer opens: a later commit may need
/// the same file name.
#[test]
fn files_of_an_unfinished_commit_are_removed() -> Result<()> {
    let dir = dir("unfinished");
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    st.write(vec![span("t", "a", None, "agent_run", 1, "kept")])?;
    st.close()?;
    let left = ["0123456789abcdef0123456789abcdef.42.del", "0123456789abcdef0123456789abcdef.store", "traces/fedcba9876543210fedcba9876543210.7.del"];
    for f in left {
        std::fs::write(magpiedb::testing::live(&dir).join(f), b"left by a crash")?;
    }
    std::fs::write(magpiedb::testing::live(&dir).join("notes.txt"), b"not a segment file")?;
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    for f in left {
        assert!(!magpiedb::testing::live(&dir).join(f).exists(), "{f} should be gone");
    }
    assert!(magpiedb::testing::live(&dir).join("notes.txt").exists());
    assert_eq!(st.count(&words("kept"))?, 1);
    st.write(vec![span("t", "b", None, "agent_run", 2, "more")])?;
    st.commit()?;
    assert_eq!(st.span_count(), 2);
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The six files of a new segment go on Tantivy's list before the first of them is made (CHANGES-FROM-TANTIVY.md,
/// change 9). A stop after that leaves the names with none, some or all of the files, in either index: a store that
/// opens on that takes the files away, its next commit the names, and its answers are those of its last commit.
#[test]
fn a_segment_on_the_list_with_not_all_of_its_files() -> Result<()> {
    let dir = dir("listed");
    let open = || Store::open(&dir, Options { commit_interval: None, ..Default::default() });
    let st = open()?;
    st.write(vec![span("t", "s0", None, "agent_run", 1, "kept")])?;
    st.close()?;
    let live = magpiedb::testing::live(&dir);
    let list = |sub: &str| -> Vec<String> { serde_json::from_slice(&std::fs::read(live.join(sub).join(".managed.json")).unwrap()).unwrap() };
    for made in 0..=6 {
        for (sub, id) in [("", "0123456789abcdef0123456789abcdef"), ("traces", "fedcba9876543210fedcba9876543210")] {
            let mut names = list(sub);
            for (i, part) in ["fieldnorm", "term", "idx", "pos", "fast", "store"].iter().enumerate() {
                let name = format!("{id}.{part}");
                if i < made {
                    // The last file that was made is cut.
                    std::fs::write(live.join(sub).join(&name), if i + 1 < made { "left by a stop" } else { "" })?;
                }
                names.push(name);
            }
            std::fs::write(live.join(sub).join(".managed.json"), serde_json::to_vec(&names).unwrap())?;
        }
        let read = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
        assert_eq!(read.span_count(), 1 + made as u64);
        read.close()?;
        let st = open()?;
        assert_eq!((st.span_count(), st.trace_count()), (1 + made as u64, 1), "{made} files");
        st.write(vec![span("t", &format!("s{}", made + 1), None, "agent_run", 2, "kept")])?;
        st.commit()?;
        assert_eq!(st.count(&words("kept"))?, 2 + made as u64, "{made} files");
        st.close()?;
        for (sub, id) in [("", "0123456789abcdef"), ("traces", "fedcba9876543210")] {
            assert!(!list(sub).iter().any(|n| n.starts_with(id)), "{made} files: {:?}", list(sub));
            for e in std::fs::read_dir(live.join(sub))? {
                let name = e?.file_name().into_string().unwrap();
                assert!(!name.starts_with(id), "{made} files: {name}");
            }
        }
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

// ---------------------------------------------------------------- read-only stores and commit points (ANU-25, ANU-27)

/// A read-only store on two Tantivy folders, as a store on S3 is opened. It reloads only on `refresh`.
fn on_folders(d: &std::path::Path) -> Result<Store> {
    let dir = |p: std::path::PathBuf| tantivy::directory::MmapDirectory::open(p).map_err(tantivy::TantivyError::from);
    Store::open_on(dir(magpiedb::testing::live(&d))?, dir(magpiedb::testing::live(&d).join("traces"))?)
}

/// (spans, summed summaries, spans in the saved sums, spans in a scan, tokens in the saved sums, tokens in a scan).
/// A reader at one commit sees one number four times, and one token sum twice.
fn counts(st: &Store) -> Result<[u64; 6]> {
    let traces = st.find_traces(&TraceQuery { limit: st.trace_count() as usize + 1000, ..Default::default() })?;
    let rows = st.aggregate(&Filter::default(), GroupBy::All, &[Metric::TotalTokens])?; // the saved sums (rollup.rs)
    let scan = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Name), &[Metric::TotalTokens])?; // every span
    let sum = |g: &[GroupRow]| (g.iter().map(|r| r.count).sum::<u64>(), g.iter().map(|r| r.sums[0]).sum::<u64>());
    let ((rc, rt), (sc, stok)) = (sum(&rows), sum(&scan));
    Ok([st.span_count(), traces.traces.iter().map(|t| t.span_count).sum(), rc, sc, rt, stok])
}

fn one_commit(c: [u64; 6]) -> bool {
    c[..4].iter().all(|&n| n == c[0]) && c[4] == c[5]
}

/// A writer commits again and again; read-only stores reload meanwhile. The traces index commits first, so a
/// reader that reloads each index on its own sees summaries and saved sums one commit ahead of the spans for a
/// moment (ANU-27). After every reload, both indexes must be at one commit.
#[test]
fn read_only_sees_both_indexes_at_one_commit() -> Result<()> {
    let d = dir("follow");
    let w = Store::open(&d, Options { commit_interval: None, durability: Durability::None, ..Default::default() })?;
    w.write(vec![span("t0", "r", None, "agent_run", 0, "start")])?;
    w.commit()?;
    let on = on_folders(&d)?; // reloads on `refresh` only: every check sees one snapshot
    let watched = Store::open(&d, Options { read_only: true, ..Default::default() })?; // reloads on its own
    let done = std::sync::atomic::AtomicBool::new(false);
    let commits = 120u64; // each commit is two drive flushes on macOS; 120 still gives the reader many reloads
    let token = |mut s: Span| {
        (s.input_tokens, s.output_tokens) = (1, 2);
        s
    };
    std::thread::scope(|sc| -> Result<()> {
        let writer = sc.spawn(|| -> Result<()> {
            for c in 1..=commits {
                // new spans in new and old traces, a replaced span (its summary is rebuilt), a score
                let t = format!("t{}", c % 40);
                w.write(vec![token(span(&t, &format!("s{c}"), Some("r"), "tool_call", c as i64 * 1000, "work")), token(span(&format!("n{c}"), "r", None, "agent_run", c as i64, "new"))])?;
                w.upsert(vec![token(span(&t, "r", None, "agent_run", 1, &format!("root {c}")))])?;
                w.write_scores(vec![Score::new(&t, "q", c as f64, c as i64)])?;
                w.commit()?;
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        });
        let mut seen = std::collections::HashSet::new();
        let (mut watched_checks, mut refresh_errors) = (0, 0);
        while !done.load(std::sync::atomic::Ordering::Relaxed) {
            // `refresh` may wait and fail while the writer is between its two commits: it keeps its commit then
            if on.refresh().is_err() {
                refresh_errors += 1;
            }
            let c = counts(&on)?;
            assert!(one_commit(c), "store on folders, after a reload: {c:?}");
            seen.insert(c[0]);
            // The watched store can reload between two calls; a check counts only when the span count did not move
            // (every commit adds spans, and a store never goes back).
            let before = watched.span_count();
            let c = counts(&watched)?;
            if watched.span_count() == before && c[0] == before {
                assert!(one_commit(c), "watched store: {c:?}");
                watched_checks += 1;
            }
        }
        writer.join().unwrap()?;
        eprintln!("store on folders saw {} commits, {refresh_errors} refreshes failed; watched store: {watched_checks} checks", seen.len());
        assert!(seen.len() > 20, "the reader saw only {} commits: the test did not test much", seen.len());
        Ok(())
    })?;
    // both reach the last commit
    on.refresh()?;
    let want = w.span_count();
    assert_eq!((on.span_count(), on.trace_count()), (want, w.trace_count()));
    assert!(one_commit(counts(&on)?));
    let t = std::time::Instant::now();
    while watched.span_count() != want && t.elapsed() < std::time::Duration::from_secs(20) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(watched.span_count(), want, "the watched store did not reload on its own");
    assert!(one_commit(counts(&watched)?));
    w.close()?;
    drop((on, watched));
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

fn copy_files(from: &std::path::Path, to: &std::path::Path, files: impl IntoIterator<Item = std::path::PathBuf>) {
    for f in files {
        std::fs::create_dir_all(to.join(&f).parent().unwrap()).unwrap();
        std::fs::copy(magpiedb::testing::live(&from).join(&f), to.join(&f)).unwrap_or_else(|e| panic!("{}: {e}; folder has {:?}", f.display(), std::fs::read_dir(magpiedb::testing::live(&from).join(&f).parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
    }
}

type Uploaded = std::sync::Arc<std::sync::Mutex<Vec<(u64, std::path::PathBuf)>>>;

/// A commit hook that "uploads" each commit point: its files, then its two `meta.json`, into `<up>/<n>`. It copies
/// inside the hook, as an uploader must: a merge can delete the files of a point soon after it.
fn upload_points(st: &Store, store_dir: &std::path::Path, up: &std::path::Path) -> Result<Uploaded> {
    let got: Uploaded = Default::default();
    let (g, src, dst) = (got.clone(), store_dir.to_path_buf(), up.to_path_buf());
    st.on_commit(move |cp| {
        let mut g = g.lock().unwrap();
        let to = dst.join(g.len().to_string());
        copy_files(&src, &to, cp.files().unwrap());
        std::fs::write(to.join("traces/meta.json"), &cp.traces_meta).unwrap();
        std::fs::write(to.join("meta.json"), &cp.spans_meta).unwrap();
        g.push((cp.wal_seq, to));
    })?;
    Ok(got)
}

fn files_under(d: &std::path::Path, sub: &str) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(magpiedb::testing::live(&d).join(sub)).unwrap().flatten().filter(|e| e.path().is_file() && e.file_name() != "meta.json").map(|e| std::path::Path::new(sub).join(e.file_name())).collect()
}

/// The reader's folders are a copy that the test moves one index at a time: the traces index one commit ahead of
/// the spans, as after the first of the writer's two commits. A reload then keeps the commit it has.
#[test]
fn read_only_keeps_its_commit_while_the_traces_index_is_ahead() -> Result<()> {
    let (w_dir, up, r_dir) = (dir("ahead-w"), dir("ahead-up"), dir("ahead-r"));
    let w = Store::open(&w_dir, Options { commit_interval: None, ..Default::default() })?;
    let points = upload_points(&w, &w_dir, &up)?;
    w.write(vec![span("a", "r", None, "agent_run", 1, "one"), span("a", "x", Some("r"), "tool_call", 2, "two")])?;
    w.commit()?;
    let first = points.lock().unwrap().last().unwrap().clone();
    copy_files(&first.1, &r_dir, files_under(&first.1, "").into_iter().chain(files_under(&first.1, "traces")));
    std::fs::copy(magpiedb::testing::live(&first.1).join("traces/meta.json"), magpiedb::testing::live(&r_dir).join("traces/meta.json"))?;
    std::fs::copy(magpiedb::testing::live(&first.1).join("meta.json"), magpiedb::testing::live(&r_dir).join("meta.json"))?;
    let r = on_folders(&r_dir)?;
    assert_eq!(counts(&r)?, [2, 2, 2, 2, 0, 0]);
    // commit 2: a replaced span, one more span in trace a, a new trace
    w.upsert(vec![span("a", "x", Some("r"), "tool_call", 2, "two again"), span("b", "r", None, "agent_run", 3, "three")])?;
    w.write(vec![span("a", "y", Some("r"), "tool_call", 4, "four")])?;
    w.commit()?;
    let second = points.lock().unwrap().last().unwrap().clone();
    assert!(second.0 > first.0);
    // the traces index of commit 2 arrives first
    copy_files(&second.1, &r_dir, files_under(&second.1, "traces"));
    std::fs::copy(magpiedb::testing::live(&second.1).join("traces/meta.json"), magpiedb::testing::live(&r_dir).join("traces/meta.json"))?;
    testing::READ_WAIT_MS.store(300, std::sync::atomic::Ordering::Relaxed);
    let res = r.refresh();
    let opened = on_folders(&r_dir).map(|_| ());
    let path_opened = Store::open(&r_dir, Options { read_only: true, ..Default::default() }).map(|_| ());
    testing::READ_WAIT_MS.store(10_000, std::sync::atomic::Ordering::Relaxed);
    assert!(res.is_err(), "refresh did not report that the indexes are apart");
    assert!(opened.is_err() && path_opened.is_err(), "a new reader opened two indexes at different commits");
    assert_eq!(counts(&r)?, [2, 2, 2, 2, 0, 0], "the reader moved to a mixed state");
    // then the span index
    copy_files(&second.1, &r_dir, files_under(&second.1, ""));
    std::fs::copy(magpiedb::testing::live(&second.1).join("meta.json"), magpiedb::testing::live(&r_dir).join("meta.json"))?;
    r.refresh()?;
    assert_eq!(counts(&r)?, [4, 4, 4, 4, 0, 0]);
    assert_eq!(r.get_trace("a")?.len(), 3);
    assert_eq!(r.count(&words("again"))?, 1);
    w.close()?;
    drop(r);
    for d in [&w_dir, &up, &r_dir] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Every commit point the hook gives names the files of one commit: a copy of only those files and the two
/// `meta.json` opens as exactly that commit.
#[test]
fn commit_points_open_as_their_commit() -> Result<()> {
    let d = dir("points");
    let up = dir("points-up");
    // small segments that merge often: points after merges too
    // durability off: this test is about commit points, and a log flush per write only makes it slow
    let w = Store::open(&d, Options { commit_interval: None, final_segment_bytes: 1, durability: Durability::None, ..Default::default() })?;
    let got = upload_points(&w, &d, &up)?;
    assert_eq!(got.lock().unwrap().len(), 1, "on_commit gives the current point at once");
    let mut want = std::collections::HashMap::new(); // wal_seq -> (spans, traces, matches of "word")
    let last = |want: &mut std::collections::HashMap<u64, (u64, u64, u64)>| -> Result<()> {
        let seq = got.lock().unwrap().last().unwrap().0;
        want.insert(seq, (w.span_count(), w.trace_count(), w.count(&words("word"))?));
        Ok(())
    };
    last(&mut want)?;
    for c in 0..40 {
        w.write((0..5).map(|i| span(&format!("t{}", (c * 5 + i) % 17), &format!("s{c}-{i}"), Some("r"), "tool_call", c * 10 + i, if i % 2 == 0 { "word" } else { "other" })))?;
        if c % 7 == 3 {
            w.delete_trace(&format!("t{}", c % 17))?;
        }
        w.commit()?;
        last(&mut want)?;
    }
    w.close()?;
    let got = got.lock().unwrap().clone();
    assert!(got.len() >= 41, "one point per commit at least: {}", got.len());
    assert!(got.windows(2).all(|p| p[0].0 <= p[1].0), "points come in commit order");
    let merged = got.windows(2).filter(|p| p[0].0 == p[1].0).count();
    eprintln!("{} commit points, {merged} of them after a merge (same commit, other files)", got.len());
    for (seq, folder) in &got {
        let r = on_folders(folder)?;
        let n = (r.span_count(), r.trace_count(), r.count(&words("word"))?);
        assert_eq!(Some(&n), want.get(seq), "point at wal_seq {seq} ({})", folder.display());
        assert!(one_commit(counts(&r)?), "point {seq}: {:?}", counts(&r)?);
        assert_eq!(r.disk_bytes()?, walk(folder), "disk_bytes of a store on folders: its files and both meta.json");
    }
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&up)?;
    Ok(())
}

/// Bytes of all files under a folder, except the lock files and Tantivy's short-lived `.tmp` files (one can be gone
/// between the listing and the look at its size).
fn walk(d: &std::path::Path) -> u64 {
    let mut n = 0;
    for e in std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".tmp") {
            continue;
        }
        let m = e.metadata().unwrap();
        if m.is_dir() {
            n += walk(&e.path());
        } else if !name.contains("lock") {
            n += m.len();
        }
    }
    n
}

/// A dropped store leaves no work behind. Tantivy's drop of an index writer frees the folder's lock at once but lets
/// tasks already queued run: the end of a merge wrote `meta.json` and deleted the merged segments' files while the
/// next store opened the folder, and that store failed with "file does not exist" (F24). Now the store waits for its
/// merges on drop as on `close`. Replaced roots (deleted summaries) and tiny segments keep merges going all the time.
/// Without the fix this test failed 3 of 6 runs: merges of the dropped stores still wrote files after the last `close`
/// ("directory not empty" at the clean-up); the model test saw the "file does not exist" side (seed 24, 1 of 32).
#[test]
fn drop_then_open_again_at_once() -> Result<()> {
    let d = dir("drop-open");
    let opts = Options { commit_interval: None, durability: Durability::None, final_segment_bytes: 1, ..Default::default() };
    for round in 0..20 {
        let s = Store::open(&d, opts.clone())?;
        for c in 0..4 {
            let t = format!("t{}", (round * 4 + c) % 7);
            s.write(vec![span(&t, &format!("s{round}-{c}"), Some("r"), "tool_call", c as i64, "word")])?;
            s.upsert(vec![span(&t, "r", None, "agent_run", 0, &format!("root {round}"))])?;
            s.commit()?;
        }
        drop(s); // not `close`
    }
    let s = Store::open(&d, opts)?;
    assert_eq!((s.span_count(), s.trace_count(), s.count(&words("word"))?), (20 * 4 + 7, 7, 20 * 4));
    s.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// `Store::segments`: each commit of new spans makes a span segment with the time range of its spans; the traces
/// index has segments too; the documents add up.
#[test]
fn segments_have_their_time_range() -> Result<()> {
    let dir = dir("segments");
    // no merges here: the two commits stay two segments
    let st = Store::open(&dir, Options { commit_interval: None, final_segment_bytes: 1, ..Default::default() })?;
    // a new store has no span segment (its traces index already holds the commit record)
    assert!(st.segments()?.iter().all(|s| s.index == "traces" && s.from.is_none()));
    st.write(vec![span("a", "r", None, "agent_run", 100, "one"), span("a", "c", Some("r"), "tool_call", 150, "two")])?;
    st.commit()?;
    st.write(vec![span("b", "r", None, "agent_run", 900, "three")])?;
    st.commit()?;
    let segs = st.segments()?;
    let mut spans: Vec<(Option<i64>, Option<i64>, u32)> = segs.iter().filter(|s| s.index == "spans").map(|s| (s.from, s.to, s.docs)).collect();
    spans.sort();
    assert_eq!(spans, [(Some(100), Some(150), 2), (Some(900), Some(900), 1)], "{segs:?}");
    let traces: Vec<_> = segs.iter().filter(|s| s.index == "traces").collect();
    assert!(!traces.is_empty() && traces.iter().all(|s| s.id.len() == 32), "{segs:?}");
    // The trace summaries start at 100 and 900 (in one segment or two: the traces index merges on its own).
    let ranges: Vec<(i64, i64)> = traces.iter().filter_map(|s| Some((s.from?, s.to?))).collect();
    assert_eq!((ranges.iter().map(|r| r.0).min(), ranges.iter().map(|r| r.1).max()), (Some(100), Some(900)), "{segs:?}");
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Session rows: `""` is no session; a trace with no root span stands in its earliest span (as its summary does);
/// previews are cut at `SESSION_PREVIEW_CHARS` characters, not bytes, and come from another span when the root has
/// no text; moving and deleting traces keep the rows exact; pages go by cursor.
#[test]
fn session_rows() -> Result<()> {
    let dir = dir("sessions");
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    let mk = |t: &str, s: &str, parent: Option<&str>, at: i64, session: &str, input: &str, output: &str| {
        let mut x = span(t, s, parent, "agent_run", at, input);
        (x.session_id, x.output, x.ended_at, x.input_tokens) = (Some(session.into()), output.into(), Some(at + 10), 1);
        x
    };
    st.write(vec![mk("e", "r", None, 1, "", "empty session", "")])?;
    // The parent of both spans was never sent: no root. The earliest span stands in.
    st.write(vec![mk("orphan", "late", Some("ghost"), 20, "s", "late in", "late out"), mk("orphan", "early", Some("ghost"), 10, "s", "early in", "early out")])?;
    st.write(vec![mk("t2", "r", None, 30, "s", "second", &"é".repeat(300))])?;
    st.commit()?;
    let list = st.find_sessions(&SessionQuery { limit: 10, ..Default::default() })?;
    assert_eq!(list.count, 1, "{list:?}");
    let s = &list.sessions[0];
    assert_eq!((s.session_id.as_str(), s.user_id.as_deref(), s.trace_count, s.span_count, s.input_tokens), ("s", Some("u1"), 2, 3, 3));
    assert_eq!((s.started_at, s.ended_at), (10, Some(40)));
    assert_eq!((s.first_trace_id.as_str(), s.first_input.as_str()), ("orphan", "early in"));
    assert_eq!((s.last_trace_id.as_str(), s.last_output.chars().count(), s.last_output.len()), ("t2", SESSION_PREVIEW_CHARS, 2 * SESSION_PREVIEW_CHARS));
    assert!(st.get_session("")?.is_none());
    let one = st.get_session("s")?.expect("session s");
    assert_eq!((&one.session, one.traces.iter().map(|t| t.trace_id.as_str()).collect::<Vec<_>>()), (s, vec!["orphan", "t2"]));
    // t2 moves to another session (its root is replaced); orphan is deleted: s has no trace left.
    st.upsert(vec![mk("t2", "r", None, 30, "other", "second", "moved")])?;
    st.delete_trace("orphan")?;
    st.commit()?;
    let rows: Vec<(String, u64, String)> =
        st.find_sessions(&SessionQuery { limit: 10, ..Default::default() })?.sessions.into_iter().map(|r| (r.session_id, r.trace_count, r.last_output)).collect();
    assert_eq!(rows, [("other".to_string(), 1, "moved".to_string())]);
    assert!(st.get_session("s")?.is_none());
    // Filters: user and start time [from, to).
    let n = |f: SessionFilter| st.find_sessions(&SessionQuery { filter: f, ..Default::default() }).map(|l| l.count);
    assert_eq!(n(SessionFilter { user_id: Some("u1".into()), ..Default::default() })?, 1);
    assert_eq!(n(SessionFilter { user_id: Some("u2".into()), ..Default::default() })?, 0);
    assert_eq!(n(SessionFilter { from: Some(30), to: Some(31), ..Default::default() })?, 1);
    assert_eq!(n(SessionFilter { from: Some(31), ..Default::default() })?, 0);
    // A root with no text (an OpenTelemetry root often has none): the first input and the last output of the trace.
    st.write(vec![
        mk("bare", "r", None, 50, "bare", "", ""),
        mk("bare", "llm2", Some("r"), 52, "bare", "second prompt", "second answer"),
        mk("bare", "llm1", Some("r"), 51, "bare", "first prompt", "first answer"),
    ])?;
    st.commit()?;
    let bare = st.get_session("bare")?.expect("session bare").session;
    assert_eq!((bare.first_input.as_str(), bare.last_output.as_str()), ("first prompt", "second answer"));
    let t = st.find_traces(&TraceQuery { limit: 1, preview_chars: Some(5), ..Default::default() })?; // newest first: bare
    assert_eq!((t.traces[0].input_preview.as_deref(), t.traces[0].output_preview.as_deref()), (Some("first"), Some("secon")));
    // Pages: newest first, one session per page; a cursor of the trace list is refused.
    let page = |cursor: Option<String>| st.find_sessions(&SessionQuery { limit: 1, cursor, ..Default::default() });
    let p1 = page(None)?;
    assert_eq!((p1.count, p1.sessions[0].session_id.as_str(), p1.next_cursor.is_some()), (2, "bare", true));
    let p2 = page(p1.next_cursor)?;
    assert_eq!((p2.count, p2.sessions[0].session_id.as_str(), p2.next_cursor), (2, "other", None));
    assert!(t.next_cursor.is_some() && page(t.next_cursor).is_err() && page(Some("x".into())).is_err());
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Filter trees (`and`, `or`, `not`), `root`, and ranges of trace totals, written as JSON. Answers worked out by hand.
///
/// Traces: a = a root "chat", a gpt call, a failed tool call named "late"; b = a root "chat" and a claude call, no
/// span ended; c = two spans with no parent (the tool call "early" is the root, the agent run "late" is not);
/// d = no span without a parent (the gpt call is the root); e = one span that took 0 ms.
#[test]
fn filter_trees_root_and_total_ranges() -> Result<()> {
    use serde_json::json;
    let dir = dir("trees");
    let st = Store::open(&dir, Options::default())?;
    let mk = |t: &str, s: &str, parent: Option<&str>, kind: &str, name: &str, at: i64, end: Option<i64>| {
        let mut x = span(t, s, parent, kind, at, "");
        (x.name, x.ended_at) = (name.into(), end);
        x
    };
    let mut ma = mk("a", "ma", Some("ra"), "model_generation", "", 110, Some(200));
    (ma.model, ma.input_tokens, ma.output_tokens, ma.cost) = (Some("gpt".into()), 100, 50, Some(0.002));
    let mut ta = mk("a", "ta", Some("ra"), "tool_call", "late", 120, Some(130));
    ta.error = Some("boom".into());
    let mut mb = mk("b", "mb", Some("rb"), "model_generation", "", 210, None);
    (mb.model, mb.input_tokens, mb.output_tokens) = (Some("claude".into()), 10, 5);
    let mut d1 = mk("d", "d1", Some("gone"), "model_generation", "orphan", 400, Some(450));
    (d1.model, d1.input_tokens) = (Some("gpt".into()), 7);
    st.write(vec![
        mk("a", "ra", None, "agent_run", "chat", 100, Some(500)),
        ma,
        ta,
        mk("b", "rb", None, "agent_run", "chat", 200, None),
        mb,
        mk("c", "c2", None, "agent_run", "late", 320, Some(330)),
        mk("c", "c1", None, "tool_call", "early", 310, Some(315)),
        d1,
        mk("d", "d2", Some("gone"), "tool_call", "", 405, Some(410)),
        mk("e", "re", None, "agent_run", "solo", 500, Some(500)),
    ])?;
    st.write_scores(vec![Score::new("a", "quality", 0.9, 1)])?;
    st.commit()?;

    let spans = |f: serde_json::Value| -> Result<u64> { st.count(&serde_json::from_value(f).expect("a filter")) };
    // not: a span with no model does not have the model gpt
    assert_eq!(spans(json!({"not": {"model": "gpt"}}))?, 8);
    assert_eq!(spans(json!({"or": [{"kind": "tool_call"}, {"model": "claude"}]}))?, 4);
    assert_eq!(spans(json!({"or": []}))?, 0);
    assert_eq!(spans(json!({"and": [], "or": null, "not": null}))?, 10);
    assert_eq!(spans(json!({"and": [{"or": [{"kind": "agent_run"}, {"kind": "tool_call"}]}, {"not": {"name": "chat"}}]}))?, 5);
    assert_eq!(spans(json!({"kind": "model_generation", "not": {"or": [{"model": "gpt"}, {"hasError": true}]}}))?, 1);
    assert_eq!(spans(json!({"not": {"not": {"kind": "tool_call"}}}))?, 3);
    // a filter that cannot run is an error wherever it is in the tree
    assert!(matches!(st.count(&serde_json::from_value(json!({"or": [{"kind": "x"}, {"not": {"text": {"words": "!!"}}}]})).unwrap()), Err(Error::InvalidQuery(_))));

    let traces = |q: serde_json::Value| -> Result<Vec<String>> {
        let l = st.find_traces(&TraceQuery { sort: Sort::Oldest, ..serde_json::from_value(q).expect("a trace query") })?;
        assert_eq!(l.count, l.traces.len() as u64);
        Ok(l.traces.into_iter().map(|t| t.trace_id).collect())
    };
    // or in a span condition: the summary answers each branch
    assert_eq!(traces(json!({"anySpan": [{"or": [{"kind": "tool_call"}, {"model": "claude"}]}]}))?, ["a", "b", "c", "d"]);
    // or next to another field: both on ONE span (a has an agent run, and another span named late)
    assert_eq!(traces(json!({"anySpan": [{"kind": "agent_run", "or": [{"name": "late"}, {"name": "solo"}]}]}))?, ["c", "e"]);
    // not in a span condition: "a tool call that is not named late", not "no span named late"
    assert_eq!(traces(json!({"anySpan": [{"kind": "tool_call", "not": {"name": "late"}}]}))?, ["c", "d"]);
    assert_eq!(traces(json!({"anySpan": [{"and": [{"kind": "tool_call"}, {"hasError": true}]}]}))?, ["a"]);
    assert_eq!(traces(json!({"anySpan": [{"or": []}]}))?, [""; 0]);
    // not on a trace: no span is a tool call
    assert_eq!(traces(json!({"filter": {"not": {"anySpan": [{"kind": "tool_call"}]}}}))?, ["b", "e"]);
    assert_eq!(traces(json!({"filter": {"not": {"anyScore": [{"name": "quality"}]}}}))?, ["b", "c", "d", "e"]);
    assert_eq!(traces(json!({"filter": {"or": [{"hasError": true}, {"totalTokens": {"min": 15, "max": 15}}]}}))?, ["a", "b"]);
    assert_eq!(traces(json!({"filter": {"or": []}}))?, [""; 0]);
    assert_eq!(traces(json!({"filter": {"not": {"or": []}}}))?, ["a", "b", "c", "d", "e"]);
    assert_eq!(
        traces(json!({"filter": {"and": [{"or": [{"name": "chat"}, {"name": "solo"}]}, {"not": {"or": [{"hasError": true}, {"not": {"durationMs": {}}}]}}]}}))?,
        ["e"]
    );
    // totals. b has no ended span: it has no duration, so it is in no duration range
    assert_eq!(traces(json!({"filter": {"durationMs": {}}}))?, ["a", "c", "d", "e"]);
    assert_eq!(traces(json!({"filter": {"not": {"durationMs": {}}}}))?, ["b"]);
    assert_eq!(traces(json!({"filter": {"durationMs": {"max": 20}}}))?, ["c", "e"]);
    assert_eq!(traces(json!({"filter": {"durationMs": {"min": 50}}}))?, ["a", "d"]);
    assert_eq!(traces(json!({"filter": {"spanCount": {"min": 3}}}))?, ["a"]);
    assert_eq!(traces(json!({"filter": {"spanCount": {"max": 1, "min": null}}}))?, ["e"]);
    assert_eq!(traces(json!({"filter": {"errorCount": {"min": 1}}}))?, ["a"]);
    assert_eq!(traces(json!({"filter": {"inputTokens": {"min": 8, "max": 100}}}))?, ["a", "b"]);
    assert_eq!(traces(json!({"filter": {"outputTokens": {"min": 1, "max": 5}}}))?, ["b"]);
    assert_eq!(traces(json!({"filter": {"costNanos": {"min": 2_000_000}}}))?, ["a"]);
    assert_eq!(traces(json!({"filter": {"costNanos": {"max": 0}}}))?, ["b", "c", "d", "e"]);
    assert_eq!(traces(json!({"filter": {"totalTokens": {"min": 5, "max": 1}}}))?, [""; 0]);
    // root: the span that the summary names. c: the earlier of its two spans with no parent. d: its earliest span.
    assert_eq!(traces(json!({"root": {"name": "chat"}}))?, ["a", "b"]);
    assert_eq!(traces(json!({"root": {"name": "early"}}))?, ["c"]);
    assert_eq!(traces(json!({"root": {"name": "late"}}))?, [""; 0]);
    assert_eq!(traces(json!({"root": {"kind": "agent_run"}}))?, ["a", "b", "e"]);
    assert_eq!(traces(json!({"root": {"kind": "tool_call"}}))?, ["c"]);
    assert_eq!(traces(json!({"root": {"model": "gpt"}}))?, ["d"]);
    assert_eq!(traces(json!({"root": {"name": "chat", "not": {"hasError": true}}, "filter": {"durationMs": {"min": 1}}}))?, ["a"]);
    assert_eq!(traces(json!({"filter": {"or": [{"root": {"model": "gpt"}}, {"spanCount": {"max": 1}}]}}))?, ["d", "e"]);
    assert_eq!(traces(json!({"filter": {"not": {"root": {"kind": "agent_run"}}}}))?, ["c", "d"]);
    // rootOnly in a span condition is another question: some span with no parent
    assert_eq!(traces(json!({"anySpan": [{"rootOnly": true, "kind": "agent_run"}]}))?, ["a", "b", "c", "e"]);

    // sums with a tree on kind and model (from the saved rows): 3 tool calls and 2 gpt calls
    let sums = |f: serde_json::Value, g: GroupBy| st.aggregate(&serde_json::from_value(f).expect("a filter"), g, &[Metric::InputTokens]);
    let all = sums(json!({"or": [{"kind": "tool_call"}, {"model": "gpt"}]}), GroupBy::All)?;
    assert_eq!((all[0].count, all[0].sums[0]), (5, 107));
    let by_kind = sums(json!({"not": {"model": "gpt"}}), GroupBy::Field(StrField::Kind))?;
    assert_eq!(by_kind.iter().map(|r| (r.count, r.sums[0])).collect::<Vec<_>>(), [(4, 0), (1, 10), (3, 0)]);
    // a time range below the top of the tree: the rows have no time, so this one reads the spans (2 tool calls from 300, 2 gpt calls)
    let late = sums(json!({"or": [{"kind": "tool_call", "from": 300}, {"model": "gpt"}]}), GroupBy::All)?;
    assert_eq!((late[0].count, late[0].sums[0]), (4, 107));

    // shapes that are refused
    let bad = |q: serde_json::Value, want: &str| {
        let e = serde_json::from_value::<TraceQuery>(q).expect_err("must be refused").to_string();
        assert!(e.contains(want), "{e}");
    };
    bad(json!({"filter": {"or": [{"hasError": true}, {"bogus": 1}]}}), "unknown field `bogus`");
    bad(json!({"filter": {"not": "hasError"}}), "invalid type: string \"hasError\", expected struct TraceFilter");
    bad(json!({"filter": {"or": {"hasError": true}}}), "invalid type: map, expected a sequence");
    bad(json!({"filter": {"costNanos": {"min": -1}}}), "invalid value: integer `-1`");
    bad(json!({"filter": {"costNanos": 5}}), "invalid type: integer `5`");
    bad(json!({"filter": {"durationMs": {"minimum": 1}}}), "unknown field `minimum`");
    bad(json!({"root": {"spanCount": {"min": 1}}}), "unknown field `spanCount`");
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

const HOUR: i64 = 3_600_000;

/// The ids of the span segments, with their live and deleted documents.
fn span_segments(st: &Store) -> Result<Vec<(String, u32, u32)>> {
    let mut v: Vec<(String, u32, u32)> = st.segments()?.into_iter().filter(|s| s.index == "spans").map(|s| (s.id, s.docs, s.deleted_docs)).collect();
    v.sort();
    Ok(v)
}

/// Retention: segments that hold old spans only go as whole files at the commit of the drop, with no merge. The
/// segment that crosses the cutoff stays as it is, with its old spans dead, and is not written again.
#[test]
fn drop_before_removes_whole_segments_without_a_merge() -> Result<()> {
    let d = dir("drop-segments");
    // The smallest merge limit: a segment of more than 1,000 spans is finished, so it never merges with its
    // neighbours, and it is written again alone when a third of it is dead.
    let opts = || Options { commit_interval: None, final_segment_bytes: 1, ..Default::default() };
    let st = Store::open(&d, opts())?;
    // One commit, so one span segment, per line: hours 0, 1, 2 and 3 together, 4, 5.
    const N: usize = 1100;
    let hours: [&[(i64, usize)]; 5] = [&[(0, N)], &[(1, N)], &[(2, 3 * N), (3, N)], &[(4, N)], &[(5, N)]];
    for commit in hours {
        for &(h, n) in commit {
            st.write((0..n).map(|i| span(&format!("t{h}-{i}"), "r", None, "agent_run", h * HOUR + i as i64, "word")))?;
        }
        st.commit()?;
    }
    let before = span_segments(&st)?;
    assert_eq!(before.iter().map(|s| (s.1, s.2)).collect::<Vec<_>>().len(), 5, "{before:?}");
    let bytes_before = st.disk_bytes()?;
    // The cutoff goes down to the hour line at 3 h: hours 0, 1 and 2 go.
    let report = st.drop_before(3 * HOUR + 1234)?;
    let n = N as u64;
    assert_eq!(report, DropReport { cutoff: 3 * HOUR, spans_dropped: 5 * n, traces_dropped: 5 * n, traces_cut: 0, segments_removed: 2 });
    let after = span_segments(&st)?;
    let ids = |v: &[(String, u32, u32)]| v.iter().map(|s| s.0.clone()).collect::<std::collections::BTreeSet<String>>();
    assert!(ids(&after).is_subset(&ids(&before)), "a merge wrote a new segment: {before:?} -> {after:?}");
    let gone: Vec<&(String, u32, u32)> = before.iter().filter(|s| !ids(&after).contains(&s.0)).collect();
    let m = N as u32;
    assert_eq!(gone.iter().map(|s| s.1).collect::<Vec<_>>(), [m, m], "the two segments of hours 0 and 1: {before:?} -> {after:?}");
    // The segment of hours 2 and 3: three quarters of its spans are dead, and it is not written again (the wait
    // for merges below shows it): it crosses the cutoff, so it goes as a file when the rest of it is old.
    let mut left: Vec<(u32, u32)> = after.iter().map(|s| (s.1, s.2)).collect();
    left.sort();
    assert_eq!(left, [(m, 0), (m, 0), (m, 3 * m)]);
    assert_eq!((st.span_count(), st.trace_count(), st.count(&words("word"))?), (3 * n, 3 * n, 3 * n));
    assert_eq!(st.count(&Filter { to: Some(3 * HOUR), ..Default::default() })?, 0);
    // The files of the two segments are gone from the folder when the drop returns, not at some later commit.
    let files = |d: &std::path::Path| -> Vec<String> { std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect() };
    let names = files(&d);
    assert!(gone.iter().all(|s| names.iter().all(|n| !n.starts_with(&s.0))), "files of {gone:?} are still there: {names:?}");
    assert!(st.disk_bytes()? < bytes_before);
    // Nothing to drop: no change, and a second drop at a later line takes the crossing segment as a whole file.
    assert_eq!(st.drop_before(3 * HOUR + 5)?, DropReport { cutoff: 3 * HOUR, ..Default::default() });
    assert_eq!(span_segments(&st)?, after);
    st.close()?; // waits for merges
    let st = Store::open(&d, opts())?;
    assert_eq!(span_segments(&st)?, after, "after close and open");
    let report = st.drop_before(4 * HOUR)?;
    assert_eq!(report, DropReport { cutoff: 4 * HOUR, spans_dropped: n, traces_dropped: n, traces_cut: 0, segments_removed: 1 });
    let mut left: Vec<(u32, u32)> = span_segments(&st)?.iter().map(|s| (s.1, s.2)).collect();
    left.sort();
    assert_eq!(left, [(m, 0), (m, 0)]);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A store knows its span size, and so its merge limit, right after it opens: a commit with no new span (a delete,
/// a drop, a score) does not merge finished segments. Before, the size was counted from the spans written since the
/// open; with none it was taken as 1 byte, the limit was the largest one, and that commit merged 8 finished
/// neighbours into one (found on 10 M spans: the first drop after an open wrote 8.3 M of them again).
#[test]
fn a_reopened_store_keeps_its_merge_limit() -> Result<()> {
    let d = dir("reopen-limit");
    // Spans of 100 bytes and segments of 200,000 bytes: a segment of more than 2,000 spans is finished.
    let opts = || Options { commit_interval: None, final_segment_bytes: 200_000, ..Default::default() };
    let st = Store::open(&d, opts())?;
    for c in 0..9 {
        st.write((0..2100).map(|i| span(&format!("t{c}-{i}"), "r", None, "agent_run", c * 10_000 + i, &"x".repeat(100))))?;
        st.commit()?;
    }
    st.close()?;
    let st = Store::open(&d, opts())?;
    let before = span_segments(&st)?;
    assert_eq!(before.iter().map(|s| s.1).collect::<Vec<_>>(), [2100; 9], "9 finished segments");
    st.delete_trace("no-such-trace")?;
    st.commit()?;
    st.close()?; // waits for merges
    let st = Store::open(&d, opts())?;
    assert_eq!(span_segments(&st)?, before, "a commit with no new span merged finished segments");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// What `drop_before_keeps_summaries_sessions_scores_and_sums_exact` and the crash test write. Cutoff: 1 h.
/// - `old`: both spans in hour 0, session s1, a score. It goes whole, with its score.
/// - `alone`: hour 0, the only trace of session s3. It goes, and the session row with it.
/// - `cut`: its root (session s1, user u1, failed) in hour 0, one span at the cutoff and one after it (session s2).
///   It keeps those two; its summary is made again from them.
/// - `new`: hour 2, session s1. It stays as it is.
/// - a score on a trace with no spans stays.
fn retention_data(st: &Store) -> Result<()> {
    let mk = |t: &str, s: &str, parent: Option<&str>, at: i64, session: Option<&str>, text: &str, tokens: u64| {
        let mut x = span(t, s, parent, if parent.is_none() { "agent_run" } else { "model_generation" }, at, text);
        x.session_id = session.map(Into::into);
        x.model = parent.map(|_| "m1".into());
        x.input_tokens = tokens;
        x
    };
    let mut root = mk("cut", "r", None, 10, Some("s1"), "cutroot", 1);
    root.status = Status::Error;
    st.write(vec![mk("old", "r", None, 5, Some("s1"), "oldroot", 2), mk("old", "c", Some("r"), HOUR - 1, None, "oldchild", 4)])?;
    st.write(vec![root, mk("cut", "c1", Some("r"), HOUR, Some("s2"), "atcutoff", 8), mk("cut", "c2", Some("r"), HOUR + 7, None, "aftercutoff", 16)])?;
    st.write(vec![mk("new", "r", None, 2 * HOUR, Some("s1"), "newroot", 32), mk("alone", "r", None, 7, Some("s3"), "aloneroot", 64)])?;
    st.write_scores(vec![Score::new("old", "quality", 0.1, 1), Score::new("cut", "quality", 0.2, 2), Score::new("no-spans", "quality", 0.3, 3)])?;
    Ok(())
}

/// The store after `retention_data` and a drop at 1 h.
fn check_retention_data(st: &Store, ctx: &str) -> Result<()> {
    assert_eq!((st.span_count(), st.trace_count()), (3, 2), "{ctx}");
    assert!(st.get_trace("old")?.is_empty() && st.get_scores("old")?.is_empty(), "{ctx}");
    assert_eq!(st.get_trace("cut")?.into_iter().map(|s| s.span_id).collect::<Vec<_>>(), ["c1", "c2"], "{ctx}");
    assert_eq!((st.get_scores("cut")?.len(), st.get_scores("no-spans")?.len()), (1, 1), "{ctx}");
    // The summary of the cut trace, from the two spans left: no root is left, so the earliest span stands in; the
    // session is now s2; the failed root and its token are gone.
    let all = st.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 10, ..Default::default() })?;
    assert_eq!(all.count, 2, "{ctx}");
    let t = &all.traces[0];
    assert_eq!(
        (t.trace_id.as_str(), t.root_span_id.as_str(), t.started_at, t.session_id.as_deref(), t.span_count, t.error_count, t.input_tokens),
        ("cut", "c1", HOUR, Some("s2"), 2, 0, 24),
        "{ctx}"
    );
    assert_eq!(all.traces[1].trace_id, "new", "{ctx}");
    // Session rows: s1 had old, cut and new and keeps new; s2 is new, with the cut trace.
    let rows: Vec<(String, u64, i64, String, u64)> = st
        .find_sessions(&SessionQuery { sort: Sort::Oldest, limit: 10, ..Default::default() })?
        .sessions
        .into_iter()
        .map(|r| (r.session_id, r.trace_count, r.started_at, r.first_trace_id, r.input_tokens))
        .collect();
    assert_eq!(rows, [("s2".to_string(), 1, HOUR, "cut".to_string(), 24), ("s1".to_string(), 1, 2 * HOUR, "new".to_string(), 32)], "{ctx}");
    assert!(st.get_session("s3")?.is_none(), "{ctx}");
    // Saved sums (no filter: read from the rows per hour): hour 0 is gone, hours 1 and 2 are exact.
    let rows = st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: HOUR }, &[Metric::InputTokens, Metric::ErrorCount])?;
    let got: Vec<(GroupKey, u64, Vec<u64>)> = rows.into_iter().map(|r| (r.key, r.count, r.sums)).collect();
    assert_eq!(got, [(GroupKey::Time(HOUR), 2, vec![24, 0]), (GroupKey::Time(2 * HOUR), 1, vec![32, 0])], "{ctx}");
    // Text and joins: no dropped span is found, and the summary of the cut trace has the number of its spans.
    assert_eq!((st.count(&words("oldroot"))?, st.count(&words("cutroot"))?, st.count(&words("atcutoff"))?), (0, 0, 1), "{ctx}");
    let with = |w: &str| -> Result<Vec<String>> {
        Ok(st.find_traces(&TraceQuery { any_span: vec![words(w)], limit: 10, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect())
    };
    assert_eq!((with("aftercutoff")?, with("cutroot")?), (vec!["cut".to_string()], vec![]), "{ctx}");
    Ok(())
}

/// A drop keeps everything made from spans exact: a trace that crosses the cutoff, session rows, scores, saved sums.
#[test]
fn drop_before_keeps_summaries_sessions_scores_and_sums_exact() -> Result<()> {
    let d = dir("drop-exact");
    let st = Store::open(&d, Options { commit_interval: None, ..Default::default() })?;
    retention_data(&st)?;
    // Not committed yet: the drop commits what was written before it.
    let report = st.drop_before(2 * HOUR - 1)?;
    assert_eq!(report, DropReport { cutoff: HOUR, spans_dropped: 4, traces_dropped: 2, traces_cut: 1, segments_removed: 0 });
    check_retention_data(&st, "after the drop")?;
    // The writer has forgotten the dropped spans (its cache of recent traces): a span written again into the cut
    // trace finds the two spans left, and a span written into the dropped trace starts that trace again.
    st.upsert(vec![span("cut", "c2", Some("r"), "model_generation", HOUR + 7, "aftercutoff")])?;
    st.write(vec![span("old", "again", None, "agent_run", 3 * HOUR, "oldagain")])?;
    st.commit()?;
    let one = |id: &str| -> Result<(u64, i64)> {
        let l = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some(id.into()), ..Default::default() }, limit: 1, ..Default::default() })?;
        Ok((l.traces[0].span_count, l.traces[0].started_at))
    };
    assert_eq!((one("cut")?, one("old")?), ((2, HOUR), (1, 3 * HOUR)));
    assert!(st.get_scores("old")?.is_empty());
    st.close()?;
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    assert!(matches!(ro.drop_before(0), Err(Error::ReadOnly)));
    assert_eq!((ro.span_count(), ro.trace_count()), (4, 3));
    drop(ro);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The child half of `crash_between_the_two_commits_of_a_drop`. Does nothing unless that test started it.
#[test]
fn crash_between_the_two_commits_of_a_drop_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_DROP_CHILD_DIR") else { return Ok(()) };
    let durability = match std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    let st = Store::open(&dir, Options { commit_interval: None, durability, ..Default::default() })?;
    st.write(vec![span("old", "r", None, "agent_run", 5, "oldroot")])?;
    st.commit()?;
    // Not committed when the drop comes: the drop commits these writes first (that commit is whole), then stops
    // between the two commits of its own commit.
    retention_data(&st)?;
    st.upsert(vec![span("old", "r", None, "agent_run", 5, "oldroot")])?; // `retention_data` wrote it a second time
    testing::ABORT_IN_DROP.store(true, std::sync::atomic::Ordering::Relaxed);
    st.drop_before(HOUR)?;
    unreachable!("the drop did not stop the process");
}

/// A crash after the traces index committed a drop and before the span index did: open finishes the drop. With
/// every durability the store then holds the writes before the drop and the drop, and goes on working.
#[test]
fn crash_between_the_two_commits_of_a_drop() -> Result<()> {
    for durability in ["none", "os", "disk"] {
        let d = dir(&format!("drop-between-{durability}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["crash_between_the_two_commits_of_a_drop_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_DROP_CHILD_DIR", &d)
            .env("MAGPIE_CHILD_DURABILITY", durability)
            .output()?;
        assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        // The crash left the two indexes at different commits: a read-only open does not show that state.
        testing::READ_WAIT_MS.store(200, std::sync::atomic::Ordering::Relaxed);
        assert!(Store::open(&d, Options { read_only: true, ..Default::default() }).is_err(), "{durability}: read-only opened a half-done drop");
        let opts = || Options { commit_interval: None, durability: if durability == "none" { Durability::None } else { Durability::Os }, ..Default::default() };
        let st = Store::open(&d, opts())?;
        check_retention_data(&st, &format!("{durability}: after the repair"))?;
        // The store goes on: a write after the repair gets a record number above the drop's, and survives a reopen.
        st.write(vec![span("later", "r", None, "agent_run", 3 * HOUR, "laterword")])?;
        st.commit()?;
        st.close()?;
        let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
        assert_eq!((ro.span_count(), ro.trace_count(), ro.count(&words("laterword"))?), (4, 3, 1), "{durability}");
        drop(ro);
        let st = Store::open(&d, opts())?;
        assert_eq!((st.span_count(), st.trace_count()), (4, 3), "{durability}: after a reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// `Options::retention`: the writer drops old spans when the store opens and then on a timer, and tells
/// `Options::on_retention_drop` about each drop that removed a span (a panic in it changes nothing).
#[test]
fn retention_drops_on_a_timer() -> Result<()> {
    let d = dir("retention-timer");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // With 2 h of retention the cutoff is the hour line at or before now - 2 h: later than now - 3 h.
    let (old, fresh) = (now - 3 * HOUR - 1, now);
    let st = Store::open(&d, Options { commit_interval: None, ..Default::default() })?;
    st.write(vec![span("old", "r", None, "agent_run", old, "x"), span("both", "r", None, "agent_run", old, "x"), span("both", "c", Some("r"), "tool_call", fresh, "x")])?;
    st.close()?;
    // Other tests in this process have no retention: the period is theirs to ignore.
    testing::RETENTION_PERIOD_MS.store(50, std::sync::atomic::Ordering::Relaxed);
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let tell = {
        let told = told.clone();
        OnRetentionDrop::new(move |r: &DropReport| {
            told.lock().unwrap().push(r.clone());
            panic!("a caller that panics");
        })
    };
    let st = Store::open(&d, Options { commit_interval: None, retention: Some(std::time::Duration::from_millis(2 * HOUR as u64)), on_retention_drop: Some(tell), ..Default::default() })?;
    let wait_for = |spans: u64, what: &str| {
        let t = std::time::Instant::now();
        while st.span_count() != spans {
            assert!(t.elapsed().as_secs() < 20, "{what}: {} spans, expected {spans}", st.span_count());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait_for(1, "the drop at open");
    assert_eq!((st.trace_count(), st.get_trace("both")?.len(), st.get_trace("old")?.len()), (1, 1, 0));
    // An old span that comes late goes at the next look. (It commits too: the store has no commit timer.)
    st.write(vec![span("late", "r", None, "agent_run", old, "x"), span("late2", "r", None, "agent_run", fresh, "x")])?;
    st.commit()?;
    wait_for(2, "the drop on the timer");
    assert_eq!((st.trace_count(), st.get_trace("late")?.len(), st.get_trace("late2")?.len()), (2, 0, 1));
    // Many rounds with nothing to drop, and a drop that a caller asked for (it gets the report itself): no call.
    std::thread::sleep(std::time::Duration::from_millis(300));
    st.write(vec![span("late3", "r", None, "agent_run", fresh - HOUR, "x")])?;
    assert_eq!(st.drop_before(fresh)?.spans_dropped, 1);
    st.close()?;
    let told = told.lock().unwrap();
    let seen: Vec<_> = told.iter().map(|r| (r.spans_dropped, r.traces_dropped, r.traces_cut)).collect();
    assert_eq!(seen, [(2, 1, 1), (1, 1, 0)], "{told:?}");
    assert!(told.iter().all(|r| r.cutoff % HOUR == 0 && r.cutoff > old && r.cutoff <= now - 2 * HOUR), "{told:?}");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// `Store::set_retention`: an open store gets a retention, a longer one, and none, with no close. Each value holds
/// from the call on, and the writer looks at once.
#[test]
fn the_retention_of_an_open_store_changes() -> Result<()> {
    let d = dir("retention-set");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let hours = |n: i64| std::time::Duration::from_millis((n * HOUR) as u64);
    let old = |trace: &str, age: i64| span(trace, "r", None, "agent_run", now - age * HOUR - 1, "x");
    // No timer round in this test but the look of each call: a drop here comes from `set_retention` alone.
    let st = Store::open(&d, Options { commit_interval: None, ..Default::default() })?;
    let wait_for = |spans: u64, what: &str| {
        let t = std::time::Instant::now();
        while st.span_count() != spans {
            assert!(t.elapsed().as_secs() < 20, "{what}: {} spans, expected {spans}", st.span_count());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    st.write(vec![old("h3", 3), old("h30", 30), span("new", "r", None, "agent_run", now, "x")])?;
    st.commit()?;
    assert_eq!(st.span_count(), 3, "no retention: nothing goes");
    // 24 h: only the span of 30 hours ago goes.
    st.set_retention(Some(hours(24)))?;
    wait_for(2, "24 h");
    assert_eq!((st.get_trace("h30")?.len(), st.get_trace("h3")?.len()), (0, 1));
    // 2 h: the span of 3 hours ago goes too.
    st.set_retention(Some(hours(2)))?;
    wait_for(1, "2 h");
    // None: an old span that comes now stays, also over many rounds of the timer.
    st.set_retention(None)?;
    testing::RETENTION_PERIOD_MS.store(50, std::sync::atomic::Ordering::Relaxed);
    st.write(vec![old("late", 3)])?;
    st.commit()?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!((st.span_count(), st.get_trace("late")?.len()), (2, 1), "keep everything");
    // A longer value after a shorter one: 24 h keeps the span of 3 hours ago, and drops one of 30 hours ago.
    st.set_retention(Some(hours(24)))?;
    st.write(vec![old("late30", 30)])?;
    st.commit()?;
    let t = std::time::Instant::now();
    while st.get_trace("late30")?.len() != 0 {
        assert!(t.elapsed().as_secs() < 20, "24 h again: the span of 30 hours ago stays");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!((st.span_count(), st.get_trace("late")?.len()), (2, 1));
    st.close()?;
    // Nothing of it is in the store: the next open has its own value (none here).
    let st = Store::open(&d, Options { commit_interval: None, ..Default::default() })?;
    st.write(vec![old("after", 30)])?;
    st.commit()?;
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(st.span_count(), 3);
    st.close()?;
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    assert!(ro.set_retention(Some(hours(1))).is_err(), "a read-only store drops nothing");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Drops race with writes from other threads: each call sees a store that is whole, and at the end everything made
/// from spans agrees with the spans.
#[test]
fn drops_race_with_writes() -> Result<()> {
    let d = dir("drop-race");
    let st = Store::open(&d, Options { commit_interval: Some(std::time::Duration::from_millis(5)), durability: Durability::Os, max_queued_bytes: 4096, ..Default::default() })?;
    const TRACES: i64 = 300;
    // How many write calls of each writer have returned: two for each trace, first its root ("r"), then its second span ("c").
    let returned: [std::sync::atomic::AtomicI64; 3] = Default::default();
    std::thread::scope(|sc| -> Result<()> {
        // 3 writers: trace i of writer w has a root in hour i % 6 (session of its own per hour and writer), and a
        // second span one hour later, written with `upsert` in a second call. So traces cross every hour line.
        let writers: Vec<_> = (0..3)
            .map(|w| {
                let (st, returned) = (&st, &returned[w]);
                sc.spawn(move || -> Result<()> {
                    for i in 0..TRACES {
                        let (t, h) = (format!("w{w}-{i}"), i % 6);
                        let mut root = span(&t, "r", None, "agent_run", h * HOUR + i, "raceword");
                        root.session_id = Some(format!("s{w}-{h}"));
                        root.input_tokens = 1;
                        st.write(vec![root])?;
                        returned.store(2 * i + 1, std::sync::atomic::Ordering::SeqCst);
                        st.write_scores(vec![Score::new(&t, "q", 0.5, i)])?;
                        st.upsert(vec![span(&t, "c", Some("r"), "tool_call", (h + 1) * HOUR + i, "raceword")])?;
                        returned.store(2 * i + 2, std::sync::atomic::Ordering::SeqCst);
                    }
                    Ok(())
                })
            })
            .collect();
        // Drops at rising hour lines while they write, and reads that must never see a half-done drop.
        for round in 0..40 {
            let cutoff = (1 + round % 3) * HOUR;
            let before = returned.each_ref().map(|n| n.load(std::sync::atomic::Ordering::SeqCst));
            let r = st.drop_before(cutoff + 17)?;
            assert_eq!(r.cutoff, cutoff);
            // Gone: every old span whose write returned before the drop began. An old span that was written later stays, and the
            // timer can commit it before this read.
            for s in st.search(&Filter { to: Some(cutoff), ..Default::default() }, Sort::Newest, 10_000)? {
                let (w, i) = s.trace_id[1..].split_once('-').unwrap();
                let call = 2 * i.parse::<i64>().unwrap() + if s.span_id == "r" { 1 } else { 2 };
                assert!(call > before[w.parse::<usize>().unwrap()], "the old span {} of {} right after the drop at {cutoff}", s.span_id, s.trace_id);
            }
            let rows = st.aggregate(&Filter::default(), GroupBy::All, &[])?;
            // Both from one commit each; writes go on between the two calls, so only a lower bound holds.
            assert!(rows.iter().map(|r| r.count).sum::<u64>() <= st.span_count() + 6 * TRACES as u64);
        }
        writers.into_iter().try_for_each(|w| w.join().unwrap())
    })?;
    // The last drop: everything before 3 h. What must be left is known: of each trace, the spans from hour 3 on.
    let r = st.drop_before(3 * HOUR)?;
    assert_eq!(r.cutoff, 3 * HOUR);
    let want_spans: u64 = 3 * (0..TRACES).map(|i| u64::from(i % 6 >= 3) + u64::from(i % 6 + 1 >= 3)).sum::<u64>();
    let want_traces: u64 = 3 * (0..TRACES).filter(|i| i % 6 + 1 >= 3).count() as u64;
    assert_eq!((st.span_count(), st.trace_count(), st.count(&words("raceword"))?), (want_spans, want_traces, want_spans));
    let all = st.find_traces(&TraceQuery { limit: usize::MAX, ..Default::default() })?;
    assert_eq!((all.count, all.traces.iter().map(|t| t.span_count).sum::<u64>()), (want_traces, want_spans));
    for t in &all.traces {
        let spans = st.get_trace(&t.trace_id)?;
        assert_eq!((t.span_count, t.started_at), (spans.len() as u64, spans.iter().map(|s| s.started_at).min().unwrap()), "summary of {}", t.trace_id);
        // A trace with its root from hour 3 on never lost a span: it has its score. A trace of hour 2 has it only
        // if no drop at 3 h came between its root and its second span: then it went whole, with the score, and the
        // second span started it again.
        let (hour, scores) = (t.trace_id.split('-').nth(1).unwrap().parse::<i64>().unwrap() % 6, st.get_scores(&t.trace_id)?.len());
        assert!(if hour >= 3 { scores == 1 } else { scores <= 1 }, "{scores} scores of {}", t.trace_id);
    }
    // Traces that went whole lost their scores; saved sums and session rows count the spans that are left.
    assert!(st.get_scores("w0-0")?.is_empty() && st.get_trace("w0-0")?.is_empty());
    let rows = st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: HOUR }, &[Metric::InputTokens])?;
    assert_eq!(rows.iter().map(|r| r.count).sum::<u64>(), want_spans, "{rows:?}");
    assert!(rows.iter().all(|r| matches!(r.key, GroupKey::Time(t) if t >= 3 * HOUR)), "{rows:?}");
    let sessions = st.find_sessions(&SessionQuery { limit: usize::MAX, ..Default::default() })?;
    // A trace is in a session while its root is there: the roots of hours 3, 4 and 5.
    let rooted: u64 = 3 * (0..TRACES).filter(|i| i % 6 >= 3).count() as u64;
    assert_eq!((sessions.count, sessions.sessions.iter().map(|s| s.trace_count).sum::<u64>()), (9, rooted), "{sessions:?}");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A time series per value (two keys), groups by tag and by attribute, percentiles of cost and tokens (ANU-60).
/// Every answer here was worked out by hand from the five spans.
#[test]
fn time_series_by_field_tag_and_attribute() -> Result<()> {
    use serde_json::{json, Value};
    const H: i64 = 3_600_000;
    let dir = dir("series");
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    // id, kind, model, tags, attributes, start, duration, input tokens, output tokens, cost in nano-dollars
    let mk = |id: &str, kind: &str, model: Option<&str>, tags: &[&str], attrs: Value, at: i64, dur: Option<i64>, tin: u64, tout: u64, nanos: Option<u64>| {
        let mut x = Span::new("t", id, kind, at);
        x.model = model.map(Into::into);
        x.tags = tags.iter().map(|t| t.to_string()).collect();
        x.attributes = (!attrs.is_null()).then_some(attrs);
        x.ended_at = dur.map(|d| at + d);
        (x.input_tokens, x.output_tokens, x.cost) = (tin, tout, nanos.map(|n| n as f64 / 1e9));
        x
    };
    st.write(vec![
        mk("a", "llm", Some("m1"), &["x", "y"], json!({"user": {"plan": "pro"}, "n": 1}), 10, Some(100), 10, 5, Some(1000)),
        // the tag x twice; a flat key with a dot; the whole float 1.0
        mk("b", "llm", Some("m2"), &["x", "x"], json!({"user.plan": "free", "n": 1.0, "flag": true}), H + 10, Some(300), 20, 0, Some(3000)),
        mk("c", "tool", None, &[], Value::Null, H + 20, Some(20), 0, 0, None),
        // a list of two values; the text "1" is not the number 1
        mk("d", "llm", Some("m1"), &["y"], json!({"user": {"plan": ["pro", "team"]}, "n": "1"}), 2 * H + 5, Some(200), 30, 10, Some(2000)),
        mk("e", "llm", Some("m1"), &["x"], json!({"user": {"plan": null}}), 2 * H + 6, None, 1, 1, Some(5000)),
    ])?;
    st.commit()?;
    // The answer as JSON: also the shape of the rows (`key2` only with `thenBy`).
    let ask = |q: Value| -> Result<Value> {
        let q: AggregateQuery = serde_json::from_value(q).expect("an aggregate query");
        Ok(serde_json::to_value(st.aggregate_query(&q)?).unwrap())
    };
    let hours = json!({"time": {"bucketMs": H}});

    // Cost per model per hour: from the saved sums (no filter, whole hours, model).
    let per_model = json!([
        {"key": 0, "key2": "m1", "count": 1, "sums": [1000]},
        {"key": H, "key2": null, "count": 1, "sums": [0]},
        {"key": H, "key2": "m2", "count": 1, "sums": [3000]},
        {"key": 2 * H, "key2": "m1", "count": 2, "sums": [7000]},
    ]);
    assert_eq!(ask(json!({"groupBy": hours, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}))?, per_model);
    // ... and from the spans (a condition that the saved sums cannot answer): the same rows.
    assert_eq!(ask(json!({"filter": {"hasError": false}, "groupBy": hours, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}))?, per_model);
    // A time range that cuts the first and the last hour: hour 1 from the saved rows, the two ends from the spans.
    // Span a (at 10) and span e (at 2 H + 6) are out.
    let cut = json!({"from": 11, "to": 2 * H + 6});
    let want = json!([
        {"key": H, "key2": null, "count": 1, "sums": [0]},
        {"key": H, "key2": "m2", "count": 1, "sums": [3000]},
        {"key": 2 * H, "key2": "m1", "count": 1, "sums": [2000]},
    ]);
    assert_eq!(ask(json!({"filter": cut, "groupBy": hours, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}))?, want);
    // Per kind too.
    assert_eq!(
        ask(json!({"groupBy": {"time": {"bucketMs": 2 * H}}, "thenBy": {"field": "kind"}, "metrics": ["errorCount", "totalTokens"]}))?,
        json!([
            {"key": 0, "key2": "llm", "count": 2, "sums": [0, 35]},
            {"key": 0, "key2": "tool", "count": 1, "sums": [0, 0]},
            {"key": 2 * H, "key2": "llm", "count": 2, "sums": [0, 42]},
        ])
    );

    // sort and limit are about the series. Cost over all hours: m1 8000, m2 3000, no model 0.
    let series = |sort: Value, limit: u64| ask(json!({"groupBy": hours, "thenBy": {"field": "model"}, "metrics": ["costNanos"], "sort": sort, "limit": limit}));
    // The top 1 is m1, with all its hours: not the row with the highest cost of each hour (in hour 1 that is m2).
    assert_eq!(series(json!({"by": {"sum": 0}}), 1)?, json!([{"key": 0, "key2": "m1", "count": 1, "sums": [1000]}, {"key": 2 * H, "key2": "m1", "count": 2, "sums": [7000]}]));
    // All 3 series by cost: m1, m2, no model. Inside hour 1 the rows are in that order (by key, no model comes first).
    assert_eq!(
        series(json!({"by": {"sum": 0}}), 3)?,
        json!([
            {"key": 0, "key2": "m1", "count": 1, "sums": [1000]},
            {"key": H, "key2": "m2", "count": 1, "sums": [3000]},
            {"key": H, "key2": null, "count": 1, "sums": [0]},
            {"key": 2 * H, "key2": "m1", "count": 2, "sums": [7000]},
        ])
    );
    // Ascending, 2 series: no model (0), then m2 (3000).
    assert_eq!(series(json!({"by": {"sum": 0}, "order": "asc"}), 2)?, json!([{"key": H, "key2": null, "count": 1, "sums": [0]}, {"key": H, "key2": "m2", "count": 1, "sums": [3000]}]));
    // By count: m1 3, then a tie of 1 and 1: the smaller key first (no model before m2).
    assert_eq!(
        series(json!({"by": "count"}), 2)?,
        json!([{"key": 0, "key2": "m1", "count": 1, "sums": [1000]}, {"key": H, "key2": null, "count": 1, "sums": [0]}, {"key": 2 * H, "key2": "m1", "count": 2, "sums": [7000]}])
    );
    // No sort: the first series by key. limit 0: no series.
    assert_eq!(ask(json!({"groupBy": hours, "thenBy": {"field": "model"}, "limit": 1}))?, json!([{"key": H, "key2": null, "count": 1, "sums": []}]));
    assert_eq!(ask(json!({"groupBy": hours, "thenBy": {"field": "model"}, "limit": 0}))?, json!([]));
    // The series in the order of a percentile over all their spans: p100 of the cost is 5000 for m1, 3000 for m2,
    // and the series with no model has no cost at all (last in both orders).
    let p100 = json!([{"p": 100, "of": "costNanos"}]);
    assert_eq!(
        ask(json!({"groupBy": hours, "thenBy": {"field": "model"}, "percentiles": p100, "sort": {"by": {"percentile": 0}, "order": "asc"}, "limit": 2}))?,
        json!([
            {"key": 0, "key2": "m1", "count": 1, "sums": [], "percentiles": [1000]},
            {"key": H, "key2": "m2", "count": 1, "sums": [], "percentiles": [3000]},
            {"key": 2 * H, "key2": "m1", "count": 2, "sums": [], "percentiles": [5000]},
        ])
    );

    // By tag: a span with two tags is in two groups (a: x and y), a tag given twice counts once (b), a span with
    // no tag has no value (c). The counts add up to 6 for 5 spans.
    assert_eq!(
        ask(json!({"groupBy": {"field": "tag"}, "metrics": ["totalTokens"]}))?,
        json!([{"key": null, "count": 1, "sums": [0]}, {"key": "x", "count": 3, "sums": [37]}, {"key": "y", "count": 2, "sums": [55]}])
    );
    assert_eq!(
        ask(json!({"groupBy": hours, "thenBy": {"field": "tag"}}))?,
        json!([
            {"key": 0, "key2": "x", "count": 1, "sums": []},
            {"key": 0, "key2": "y", "count": 1, "sums": []},
            {"key": H, "key2": null, "count": 1, "sums": []},
            {"key": H, "key2": "x", "count": 1, "sums": []},
            {"key": 2 * H, "key2": "x", "count": 1, "sums": []},
            {"key": 2 * H, "key2": "y", "count": 1, "sums": []},
        ])
    );

    // By attribute. user.plan: a pro; b free (the flat key); c has no attributes; d pro and team; e null.
    assert_eq!(
        ask(json!({"groupBy": {"attribute": "user.plan"}, "metrics": ["costNanos"]}))?,
        json!([
            {"key": null, "count": 2, "sums": [5000]},
            {"key": "free", "count": 1, "sums": [3000]},
            {"key": "pro", "count": 2, "sums": [3000]},
            {"key": "team", "count": 1, "sums": [2000]},
        ])
    );
    // The key keeps its type: the text "1" (d), the number 1 (a, and b's 1.0), true. Text comes before numbers.
    assert_eq!(ask(json!({"groupBy": {"attribute": "n"}}))?, json!([{"key": null, "count": 2, "sums": []}, {"key": "1", "count": 1, "sums": []}, {"key": 1, "count": 2, "sums": []}]));
    assert_eq!(ask(json!({"groupBy": {"attribute": "flag"}}))?, json!([{"key": null, "count": 4, "sums": []}, {"key": true, "count": 1, "sums": []}]));
    // A path that is an object, and a path that no span has: no value.
    assert_eq!(ask(json!({"groupBy": {"attribute": "user"}}))?, json!([{"key": null, "count": 5, "sums": []}]));
    assert_eq!(ask(json!({"groupBy": {"attribute": "nope.x"}, "filter": {"kind": "llm"}}))?, json!([{"key": null, "count": 4, "sums": []}]));
    // With a filter, and as the second key.
    assert_eq!(
        ask(json!({"filter": {"model": "m1"}, "groupBy": hours, "thenBy": {"attribute": "user.plan"}}))?,
        json!([
            {"key": 0, "key2": "pro", "count": 1, "sums": []},
            {"key": 2 * H, "key2": null, "count": 1, "sums": []},
            {"key": 2 * H, "key2": "pro", "count": 1, "sums": []},
            {"key": 2 * H, "key2": "team", "count": 1, "sums": []},
        ])
    );

    // Percentiles of cost and tokens, next to sums and a duration percentile. llm: costs 1000 2000 3000 5000, total
    // tokens 2 15 20 40, durations 100 200 300 (e has not ended). tool: no cost, tokens 0, duration 20.
    assert_eq!(
        ask(json!({"groupBy": {"field": "kind"}, "metrics": ["costNanos"],
                   "percentiles": [{"p": 50, "of": "costNanos"}, {"p": 100, "of": "costNanos"}, {"p": 50, "of": "totalTokens"}, {"p": 50}, {"p": 50, "of": "durationMs"}, {"p": 75, "of": "inputTokens"}, {"p": 100, "of": "outputTokens"}]}))?,
        json!([
            {"key": "llm", "count": 4, "sums": [11000], "percentiles": [2000, 5000, 15, 200, 200, 20, 10]},
            {"key": "tool", "count": 1, "sums": [0], "percentiles": [null, null, 0, 20, 20, 0, 0]},
        ])
    );
    // approx: p0 and p100 are exact, the others at most 1% off (2000 is the value at rank 2 of 4).
    let rows = st.aggregate_query(&serde_json::from_value(json!({"filter": {"kind": "llm"}, "percentiles": [{"p": 0, "of": "costNanos", "approx": true}, {"p": 50, "of": "costNanos", "approx": true}, {"p": 100, "of": "totalTokens", "approx": true}]})).unwrap())?;
    let p = &rows[0].percentiles;
    assert_eq!((p[0], p[2]), (Some(1000), Some(40)));
    assert!(p[1].is_some_and(|v| v.abs_diff(2000) <= 20), "{p:?}");

    // Refused, with the field named.
    let bad = |q: Value, want: &str| {
        let e = match serde_json::from_value::<AggregateQuery>(q) {
            Ok(q) => st.aggregate_query(&q).expect_err("must be refused").to_string(),
            Err(e) => e.to_string(),
        };
        assert!(e.contains(want), "{e}");
    };
    bad(json!({"groupBy": {"field": "model"}, "thenBy": {"field": "kind"}}), "thenBy needs a time bucket in groupBy");
    bad(json!({"thenBy": {"field": "kind"}}), "thenBy needs a time bucket in groupBy");
    bad(json!({"groupBy": hours, "thenBy": "all"}), "thenBy must be a field or an attribute");
    bad(json!({"groupBy": hours, "thenBy": {"time": {"bucketMs": 1000}}}), "thenBy must be a field or an attribute");
    bad(json!({"groupBy": {"time": {"bucketMs": 0}}, "thenBy": {"field": "kind"}}), "bucket_ms must be > 0");
    bad(json!({"percentiles": [{"p": 50, "of": "errorCount"}]}), "percentile of errorCount");
    bad(json!({"percentiles": [{"p": 50, "of": "cost"}]}), "unknown variant `cost`");
    bad(json!({"groupBy": {"field": "tags"}}), "unknown variant `tags`");
    bad(json!({"groupBy": {"attribute": 5}}), "invalid type: integer `5`");
    bad(json!({"groupBy": hours, "thenBy": {"fields": "kind"}}), "unknown variant `fields`");
    bad(json!({"groupBy": hours, "then": {"field": "kind"}}), "unknown field `then`");
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The bytes of the `.store` files of the span index.
fn stored_span_bytes(d: &std::path::Path) -> u64 {
    std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().map(|e| e.unwrap()).filter(|e| e.file_name().to_string_lossy().ends_with(".store")).map(|e| e.metadata().unwrap().len()).sum()
}

/// `Options::docstore_block_bytes` and `Options::compression` change the size of the stored spans and no answer. A
/// store opens with other values: its old files stay readable, and the new values are in force for new files.
#[test]
fn doc_store_settings_change_the_size_and_no_answer() -> Result<()> {
    // 400 spans of about 3 KB that share most of their text, as the model calls of one agent do.
    let prompt: String = (0..400).map(|i| format!("rule{} of the system prompt says w{} ", i % 97, i * 7919 % 1009)).collect();
    let batch = |from: usize| -> Vec<Span> { (from..from + 200).map(|i| span(&format!("t{}", i / 10), &format!("s{i}"), None, "model_generation", i as i64, &format!("{prompt} turn{i}"))).collect() };
    let o = |compression, docstore_block_bytes| Options { durability: Durability::None, commit_interval: None, compression, docstore_block_bytes, ..Default::default() };
    let answers = |st: &Store| -> Result<(u64, u64, Vec<String>, String)> {
        let page = st.search(&words("rule5 turn7"), Sort::Newest, 10)?;
        // Whole spans from the doc store: one from the first block of the first file, one from the middle.
        let spans = [st.get_span("t0", "s0")?, st.get_span("t13", "s137")?, st.get_span("t39", "s399")?];
        Ok((st.count(&words("rule5"))?, st.count(&words("turn399"))?, page.iter().map(|s| s.span_id.clone()).collect(), serde_json::to_string(&spans).unwrap()))
    };
    let (small, big) = (dir("blocks-16k"), dir("blocks-1m"));
    let (a, b) = (Store::open(&small, o(Compression::Zstd(3), 16_384))?, Store::open(&big, o(Compression::Zstd(3), 1 << 20))?);
    for st in [&a, &b] {
        st.write(batch(0))?;
        st.commit()?;
    }
    assert_eq!(answers(&a)?, answers(&b)?);
    a.close()?;
    b.close()?;
    // One block of 1 MB holds every copy of the prompt; a 16 KB block holds 5 spans.
    let (small_bytes, big_bytes) = (stored_span_bytes(&small), stored_span_bytes(&big));
    assert!(big_bytes * 3 < small_bytes, "1 MB blocks: {big_bytes} bytes, 16 KB blocks: {small_bytes} bytes");

    // Open each with the other's block size and another compression, and write more.
    let (a, b) = (Store::open(&small, o(Compression::Lz4, 1 << 20))?, Store::open(&big, o(Compression::Zstd(9), 4096))?);
    assert_eq!(answers(&a)?, answers(&b)?);
    for st in [&a, &b] {
        st.write(batch(200))?;
        st.commit()?;
    }
    let both = answers(&a)?;
    assert_eq!(both, answers(&b)?);
    assert_eq!((both.0, both.1), (400, 1));
    a.close()?;
    b.close()?;
    // The new settings are the store's settings now (Tantivy keeps them in meta.json).
    for (d, compression, block) in [(&small, "lz4", 1 << 20), (&big, "zstd(compression_level=9)", 4096)] {
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(magpiedb::testing::live(&d).join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["index_settings"], serde_json::json!({"docstore_compression": compression, "docstore_blocksize": block}));
    }
    // And a third open with the defaults reads files of all three settings.
    for d in [&small, &big] {
        let st = Store::open(d, Options { read_only: true, ..Default::default() })?;
        assert_eq!(answers(&st)?, both);
    }
    std::fs::remove_dir_all(small).ok();
    std::fs::remove_dir_all(big).ok();
    Ok(())
}
