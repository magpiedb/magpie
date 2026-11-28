use magpie_core::*;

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
        GroupRow { key: GroupKey::Missing, count: 3, sums: vec![0, 0] },
        GroupRow { key: GroupKey::Str("gpt".into()), count: 1, sums: vec![15, 1200] },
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
    std::fs::create_dir_all(copy.join("wal"))?;
    std::fs::create_dir_all(copy.join("traces"))?;
    for sub in ["", "wal", "traces"] {
        for e in std::fs::read_dir(dir.join(sub))? {
            let p = e?.path();
            if p.is_file() && !p.file_name().unwrap().to_string_lossy().contains("lock") {
                // A file the open store deletes during the copy (a temporary file) is not part of the "crash".
                match std::fs::copy(&p, copy.join(sub).join(p.file_name().unwrap())) {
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
    std::fs::create_dir_all(copy.join("wal"))?;
    std::fs::create_dir_all(copy.join("traces"))?;
    for sub in ["", "wal", "traces"] {
        for e in std::fs::read_dir(dir.join(sub))? {
            let p = e?.path();
            if p.is_file() && !p.file_name().unwrap().to_string_lossy().contains("lock") {
                // A file the open store deletes during the copy (a temporary file) is not part of the "crash".
                match std::fs::copy(&p, copy.join(sub).join(p.file_name().unwrap())) {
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
    st.write(vec![span("a", "r", None, "agent_run", 1, "first"), span("a", "x", Some("r"), "tool_call", 2, "second")])?;
    st.write(vec![span("gone", "r", None, "agent_run", 3, "doomed")])?;
    st.write_scores(vec![Score::new("a", "quality", 0.5, 4)])?;
    st.commit()?;
    // The commit that stops half way: one more span, a replaced span, a new trace, a new score value, a delete.
    st.write(vec![span("a", "y", Some("r"), "model_generation", 5, "third")])?;
    st.upsert(vec![span("a", "x", Some("r"), "tool_call", 2, "second replaced")])?;
    st.write(vec![span("new", "r", None, "agent_run", 6, "fresh")])?;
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
        // A text join reads trace numbers: a summary and its spans must agree on the number after the repair.
        let with = |w: &str| -> Result<Vec<String>> {
            let q = TraceQuery { any_span: vec![words(w)], limit: 10, ..Default::default() };
            Ok(st.find_traces(&q)?.traces.into_iter().map(|t| t.trace_id).collect())
        };
        assert_eq!(with("first")?, ["a"], "{durability}");
        assert_eq!(with("doomed")?.len(), usize::from(durability == "none"), "{durability}");
        assert_eq!(with("fresh")?.len(), usize::from(durability != "none"), "{durability}");
        // Saved sums (no filter: whole hours, read from rows) must count the same spans as the store holds.
        let rows = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Kind), &[Metric::TotalTokens])?;
        assert_eq!(rows.iter().map(|r| r.count).sum::<u64>(), st.span_count(), "{durability}: {rows:?}");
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
        std::fs::write(dir.join(f), b"left by a crash")?;
    }
    std::fs::write(dir.join("notes.txt"), b"not a segment file")?;
    let st = Store::open(&dir, Options { commit_interval: None, ..Default::default() })?;
    for f in left {
        assert!(!dir.join(f).exists(), "{f} should be gone");
    }
    assert!(dir.join("notes.txt").exists());
    assert_eq!(st.count(&words("kept"))?, 1);
    st.write(vec![span("t", "b", None, "agent_run", 2, "more")])?;
    st.commit()?;
    assert_eq!(st.span_count(), 2);
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
