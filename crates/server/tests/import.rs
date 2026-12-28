//! Import (ANU-32): files in any order in, a store in time order out. The library call (`import::import`) and
//! the command (`magpie-server import`).
//!
//! Two files in `tests/samples/` are samples from public sources, as they are there:
//! - `otlp-trace.json`: `examples/trace.json` of github.com/open-telemetry/opentelemetry-proto (commit c56093a,
//!   2024-01-09; Apache-2.0), fetched 2026-11-30.
//! - `langsmith-run.json`: the "example of a JSON representation of a run" of
//!   https://docs.langchain.com/langsmith/run-data-format, fetched 2026-11-30.
//!
//! `otlp-langchain.json` and `langsmith-langchain.jsonl` are what the SDKs of LangChain sent on 2026-12-13, with fake
//! models (F171).
//!
//! Every other input here is made by the test and is not a sample of any product.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use magpie_server::import::{self, Format, Input, Report, SLOT_MS};
use magpie_server::Server;
use magpiedb::{Durability, ExportQuery, Filter, Options, Score, ScoreExportQuery, ScoreType, SessionQuery, Span, Status, Store, Text, TraceQuery};
use serde_json::{json, Value};
use tower::ServiceExt;

/// An empty folder for one test: the stores and the temporary folder of the import go into it.
fn work(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-import-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn open(dir: &Path) -> Store {
    Store::open(dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap()
}

/// A made-up price table, in dollars per million tokens.
const PRICES: &str = r#"{"perMillionTokens": {"model-0": {"input": 3, "output": 15, "cacheRead": 0.3}, "made-up-chat": {"input": 3, "output": 15}}}"#;

/// A store that computes the cost of a span with tokens and no cost, as a server with `--prices` does.
fn open_priced(dir: &Path) -> Store {
    let prices = Some(serde_json::from_str(PRICES).unwrap());
    Store::open(dir, Options { durability: Durability::None, commit_interval: None, prices, ..Options::default() }).unwrap()
}

fn input(name: &str, text: impl Into<Vec<u8>>) -> Input {
    Input { name: name.into(), reader: Box::new(Cursor::new(text.into())), bytes: None }
}

/// An import of one text with a memory limit of 1 MB.
fn run(store: &Store, work: &Path, format: Format, text: impl Into<Vec<u8>>) -> Result<Report, import::Error> {
    let opts = import::Options::new(format, 1 << 20, work.join("tmp"));
    let res = import::import(store, vec![input("in.ndjson", text)], &opts, &mut |_| {});
    assert!(!work.join("tmp").exists(), "the temporary folder is removed, also after an error");
    res
}

/// The export of a store: its span lines and its score lines, each sorted. Equal lines are equal spans.
fn export(store: &Store) -> (Vec<String>, Vec<String>) {
    let lines = |chunks: magpiedb::Export| {
        let mut v: Vec<String> = chunks.flat_map(|c| c.unwrap().lines().map(str::to_owned).collect::<Vec<_>>()).collect();
        v.sort();
        v
    };
    (lines(store.export(&ExportQuery::default()).unwrap()), lines(store.export_scores(&ScoreExportQuery::default()).unwrap()))
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i as u64 + 1) as usize);
        }
    }
}

const DAY: i64 = 86_400_000;
const T0: i64 = 1_764_000_000_000;
const WORDS: &[&str] = &["refund", "parcel", "invoice", "delay", "warehouse", "lisbon", "order", "policy", "damaged", "late"];

/// Made-up traces over 10 days, in no time order: 400 short ones, one whose spans are 3 days apart, one span of
/// 30 KB, and scores (on a trace, on a span, of a trace that has no span).
fn data() -> (Vec<Span>, Vec<Score>) {
    let mut r = Rng(0x9E3779B97F4A7C15);
    let (mut spans, mut scores) = (Vec::new(), Vec::new());
    for t in 0..400u64 {
        let start = T0 + r.below(10 * DAY as u64) as i64;
        let trace = format!("trace-{t:03}");
        let n = 3 + r.below(10);
        for i in 0..n {
            let mut s = Span::new(&trace, format!("s{i}"), ["agent_run", "model_generation", "tool_call"][(i.min(2)) as usize], start + i as i64 * 700);
            s.parent_span_id = (i > 0).then(|| "s0".into());
            s.name = format!("step {}", i % 4);
            s.ended_at = (r.below(10) > 0).then(|| s.started_at + r.below(5000) as i64);
            s.user_id = Some(format!("user-{}", t % 17));
            s.session_id = (t % 3 > 0).then(|| format!("session-{}", t % 40));
            s.input = (0..5 + r.below(30)).map(|_| WORDS[r.below(WORDS.len() as u64) as usize]).collect::<Vec<_>>().join(" ");
            s.output = format!("answer {} line\u{2028}two \"q\" é 日本語", r.below(1000));
            if s.kind == "model_generation" {
                (s.model, s.input_tokens, s.output_tokens) = (Some(format!("model-{}", t % 3)), 100 + r.below(900), r.below(300));
                // The usage fields (ANU-43): parts of the token counts, the time to first token, and the cost in
                // three ways: none (model-0 is in the price table of store A, so A computes it), a total, two parts.
                (s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens) = (r.below(60), r.below(40), r.below(s.output_tokens + 1));
                s.time_to_first_token_ms = (r.below(4) > 0).then(|| r.below(900));
                match t % 3 {
                    0 => {}
                    1 => s.cost = Some(r.below(1_000_000) as f64 / 1e7),
                    _ => (s.input_cost, s.output_cost) = (Some(r.below(1000) as f64 / 1e6), Some(r.below(1000) as f64 / 1e6)),
                }
            }
            if r.below(15) == 0 {
                (s.status, s.error) = (Status::Error, Some("timeout".into()));
            }
            if i == 0 {
                s.tags = vec!["prod".into(), format!("team-{}", t % 4)];
                let plan = ["free", "pro"][(t % 2) as usize];
                s.attributes = Some(json!({"user": {"plan": plan}, "n": t, "ratio": 0.25}));
                s.events = Some(json!([{"name": "started", "time": start}]));
            }
            spans.push(s);
        }
        if t % 5 == 0 {
            scores.push(Score::new(&trace, "quality", (t % 10) as f64 / 10.0, start + 60_000));
        }
        if t % 7 == 0 {
            let mut sc = Score::new(&trace, "helpful", 1.0, start + 3 * DAY);
            (sc.span_id, sc.label, sc.source, sc.comment) = (Some("s1".into()), Some("yes".into()), Some("human".into()), Some("a late score".into()));
            scores.push(sc);
        }
    }
    for i in 0..40 {
        let mut s = Span::new("long", format!("step-{i:02}"), "tool_call", T0 + DAY + i * 2 * 3600_000); // 3.25 days
        (s.parent_span_id, s.input, s.ended_at) = ((i > 0).then(|| "step-00".into()), format!("long step {i}"), Some(T0 + DAY + i * 2 * 3600_000 + 5));
        spans.push(s);
    }
    let mut big = Span::new("big", "one", "model_generation", T0 + 5 * DAY);
    big.input = "needle ".repeat(30_000 / 7);
    spans.push(big);
    scores.push(Score::new("ghost", "quality", 0.5, T0)); // a trace with no span
    // The kinds of ANU-45: a yes/no score on a session, by an author and of one run of an eval; a category with a
    // label and no value (the store keeps the value 0 and the type).
    scores.push(Score {
        score_type: Some(ScoreType::Boolean),
        author_id: Some("ann".into()),
        eval_id: Some("run-1".into()),
        comment: Some("solved".into()),
        ..Score::on_session("a-session", "resolved", 1.0, T0 + 5)
    });
    scores.push(Score { label: Some("polite".into()), eval_id: Some("run-2".into()), ..Score::new("ghost", "tone", f64::NAN, T0 + 6) });
    (spans, scores)
}

/// Answers that read summaries, session rows, saved sums and text: equal in two stores with the same spans.
fn answers(store: &Store) -> Value {
    let traces = store.find_traces(&serde_json::from_value::<TraceQuery>(json!({"sort": "oldest", "limit": 10000, "previewChars": 40})).unwrap()).unwrap();
    let sessions = store.find_sessions(&serde_json::from_value::<SessionQuery>(json!({"limit": 10000})).unwrap()).unwrap();
    let agg = |q: Value| serde_json::to_value(store.aggregate_query(&serde_json::from_value(q).unwrap()).unwrap()).unwrap();
    json!({
        "spans": store.span_count(),
        "traces": traces,
        "sessions": sessions,
        "byModel": agg(json!({"groupBy": {"field": "model"}, "metrics": ["totalTokens", "costNanos", "errorCount"]})),
        "byDayAndKind": agg(json!({"groupBy": {"time": {"bucketMs": DAY}}, "thenBy": {"field": "kind"}, "metrics": ["durationMs"], "percentiles": [{"p": 95}]})),
        "refund": store.count(&Filter { text: Some(Text::words("refund parcel")), ..Default::default() }).unwrap(),
        "needle": store.count(&Filter { text: Some(Text::phrase("needle needle")), ..Default::default() }).unwrap(),
        "scored": store.find_traces(&serde_json::from_value::<TraceQuery>(json!({"anyScore": [{"name": "quality", "min": 0.5}], "limit": 0})).unwrap()).unwrap().count,
        "ghost": store.get_scores("ghost").unwrap(),
        "onSession": store.get_session_scores("a-session").unwrap(),
        "tone": store.aggregate_scores(&serde_json::from_value(json!({"score": {"name": "tone", "evalId": "run-2"}})).unwrap()).unwrap(),
    })
}

/// The span files of a store do not share time, but for one step of the import's order: file by file, oldest
/// first, each starts no earlier than one step before the end of the one before. Returns how many there are.
fn files_follow_time(store: &Store) -> usize {
    let mut segs: Vec<(i64, i64)> = store.segments().unwrap().iter().filter(|s| s.index == "spans").filter_map(|s| Some((s.from?, s.to?))).collect();
    segs.sort();
    for w in segs.windows(2) {
        assert!(w[1].0 > w[0].1 - SLOT_MS, "two files cover the same time: {} to {} and {} to {}", import::iso(w[0].0), import::iso(w[0].1), import::iso(w[1].0), import::iso(w[1].1));
    }
    segs.len()
}

#[test]
fn a_shuffled_export_comes_back_the_same_and_in_time_order() {
    let work = work("round-trip");
    let (spans, scores) = data();
    // Store A: a direct load, as `bench/magpie ingest` does it, with a price table.
    let a = open_priced(&work.join("a"));
    for chunk in spans.chunks(500) {
        a.write(chunk.to_vec()).unwrap();
    }
    a.write_scores(scores.clone()).unwrap();
    a.commit().unwrap();
    let (a_spans, a_scores) = export(&a);
    assert_eq!((a_spans.len(), a_scores.len()), (spans.len(), scores.len()));
    // The lines hold the usage fields, and costs that store A computed: store B has no price table and must
    // keep them as they are.
    for field in ["cacheReadTokens", "cacheWriteTokens", "reasoningTokens", "timeToFirstTokenMs", "inputCost", "outputCost", "\"costComputed\":true"] {
        assert!(a_spans.iter().filter(|l| l.contains(field)).count() > 50, "{field}");
    }

    // The export of A, spans and scores in one file, in a random order of lines.
    let mut lines: Vec<String> = a_spans.iter().chain(&a_scores).cloned().collect();
    Rng(7).shuffle(&mut lines);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();

    // Import into B with 16 KB of memory for the sort: more temporary files than one merge takes, and a commit
    // every 150 KB.
    let b = open(&work.join("b"));
    let mut opts = import::Options::new(Format::Magpie, 32 << 10, work.join("tmp"));
    opts.commit_bytes = 150 << 10;
    let mut seen: Vec<(u8, Option<i64>, u64)> = Vec::new();
    let report = import::import(&b, vec![input("export.ndjson", text.clone())], &opts, &mut |p| seen.push((p.pass, p.written_before, p.spans + p.scores))).unwrap();
    assert_eq!((report.spans, report.scores, report.skipped_lines, report.refused), (spans.len() as u64, scores.len() as u64, 0, 0), "{report:?}");
    assert_eq!((report.lines, report.bytes), (lines.len() as u64, text.len() as u64));
    assert!(report.runs > 64, "{} temporary files: the test must need more than one merge", report.runs);
    assert!(report.temp_bytes > text.len() as u64 && report.temp_bytes < 2 * text.len() as u64, "{report:?}");
    assert!(report.commits >= 8, "{report:?}");
    assert_eq!((report.from, report.to), (spans.iter().map(|s| s.started_at).min(), spans.iter().map(|s| s.started_at).max()));
    assert!(!work.join("tmp").exists(), "the temporary folder is removed");

    // Pass 2 writes in time order: the time up to which everything is written never goes back.
    let written: Vec<i64> = seen.iter().filter(|s| s.0 == 2).filter_map(|s| s.1).collect();
    assert!(written.len() > 8 && written.windows(2).all(|w| w[0] <= w[1]), "{written:?}");
    let (from, to) = (report.from.unwrap(), report.to.unwrap());
    assert!(written[0] >= from - SLOT_MS && written[0] < from + DAY && *written.last().unwrap() == to + 1, "oldest first: {written:?}");
    assert_eq!(seen.last().map(|s| s.2), Some((spans.len() + scores.len()) as u64));

    // Every span and every score is equal, and so are the answers.
    assert_eq!(export(&b), (a_spans, a_scores));
    assert_eq!(answers(&b), answers(&a));
    assert_eq!(b.get_trace("long").unwrap().len(), 40, "a trace over 3 days is one trace");
    // The fields of ANU-45 came through the export and the import.
    let on_session = serde_json::to_value(b.get_session_scores("a-session").unwrap()).unwrap();
    assert_eq!(on_session, json!([{"spanId": null, "sessionId": "a-session", "name": "resolved", "value": 1.0, "label": null, "source": null, "comment": "solved", "type": "boolean", "authorId": "ann", "evalId": "run-1", "at": T0 + 5}]));
    assert_eq!(answers(&b)["tone"], json!([{"key": null, "count": 1, "avg": null, "labels": {"polite": 1}}]));

    // The files of B follow time. The same lines written in the order of the shuffled file do not.
    b.commit().unwrap();
    assert!(files_follow_time(&b) >= 3, "the check needs some files");
    let c = open(&work.join("c"));
    for chunk in lines.chunks(400) {
        c.upsert(chunk.iter().filter_map(|l| serde_json::from_str::<Span>(l).ok())).unwrap();
        c.commit().unwrap();
    }
    let unsorted: Vec<(i64, i64)> = c.segments().unwrap().iter().filter(|s| s.index == "spans").filter_map(|s| Some((s.from?, s.to?))).collect();
    assert!(unsorted.len() >= 2 && unsorted.iter().all(|s| s.1 - s.0 > 5 * DAY), "without the import every file covers most of the 10 days: {unsorted:?}");

    for s in [a, b, c] {
        s.close().unwrap();
    }
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn the_same_span_twice_and_the_same_file_twice() {
    let work = work("twice");
    let store = open(&work.join("s"));
    let line = |span: &str, at: i64, out: &str| json!({"traceId": "t", "spanId": span, "kind": "tool_call", "startedAt": at, "output": out}).to_string();
    // x: two copies with one start: the later line stays. y: the copy with the later start stays, wherever it is.
    let text = [line("x", 1000, "first"), line("y", 5000, "later start"), line("x", 1000, "second"), line("y", 4000, "earlier start")].join("\n");
    for round in 0..2 {
        let report = run(&store, &work, Format::Magpie, text.clone()).unwrap();
        assert_eq!(report.spans, 4, "round {round}: every line is written; a later copy replaces the one before");
        let spans = store.get_trace("t").unwrap();
        let got: Vec<(&str, i64, &str)> = spans.iter().map(|s| (s.span_id.as_str(), s.started_at, s.output.as_str())).collect();
        assert_eq!(got, [("x", 1000, "second"), ("y", 5000, "later start")], "round {round}");
        assert_eq!(store.span_count(), 2);
    }
    store.close().unwrap();
    std::fs::remove_dir_all(work).unwrap();
}

/// A store that takes the import as a bulk load (whole segments side by side, ANU-131) is the store of an import
/// without one: the same report, the same spans (also of those that are in the file three times, far apart), the same
/// scores and answers, and files that follow time.
#[test]
fn a_bulk_load_gives_the_same_store() {
    use magpiedb::testing::{bulk_counts, BulkLimits, BULK};
    let work = work("bulk");
    let (spans, scores) = data();
    let mut lines: Vec<String> = scores.iter().map(|s| serde_json::to_string(s).unwrap()).collect();
    for (i, s) in spans.iter().enumerate() {
        lines.push(serde_json::to_string(s).unwrap());
        if i % 4 == 0 {
            // A copy that starts up to 2 minutes earlier loses, one that starts later wins; with the same start the
            // place in the file decides.
            for later in [-((i % 120_000) as i64), (i % 3) as i64 * 40_000] {
                let copy = Span { started_at: s.started_at + later, ended_at: None, output: format!("copy {i} {later}"), ..s.clone() };
                lines.push(serde_json::to_string(&copy).unwrap());
            }
        }
    }
    Rng(11).shuffle(&mut lines);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let mut made = Vec::new();
    for groups in [false, true] {
        BULK.set(groups.then_some(BulkLimits { workers: 4, text_bytes: 24 << 10, held_bytes: 1 << 20, heap_bytes: 16 << 20, start_bytes: 4 << 10, commit_text: 200 << 10, commit_facts: 1 << 30, pieces_bytes: 0, commit_log: 1 << 30, max_wait_ms: 10_000, slow_ms: 2, fail_group: 0 }));
        let opts = Options { durability: Durability::None, commit_interval: None, load_memory_bytes: Some(0), ..Options::default() };
        let store = Store::open(work.join(format!("{groups}")), opts).unwrap();
        BULK.set(None);
        let mut opts = import::Options::new(Format::Magpie, 1 << 20, work.join("tmp"));
        opts.commit_bytes = 150 << 10;
        let mut report = import::import(&store, vec![input("in.ndjson", text.clone())], &opts, &mut |_| {}).unwrap();
        let [segments, _, taken_out, waited, ..] = bulk_counts(&store);
        assert!(if groups { segments > 10 && taken_out + waited > 100 && report.commits < 4 } else { segments == 0 && report.commits > 4 }, "{:?} {report:?}", bulk_counts(&store));
        report.commits = 0;
        store.commit().unwrap();
        assert!(files_follow_time(&store) >= 1);
        assert_eq!(store.span_count() as usize, spans.len(), "every span once");
        made.push((report, export(&store), answers(&store)));
        store.close().unwrap();
    }
    assert!(made[0] == made[1], "the two stores differ");
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn bad_lines_are_skipped_counted_and_named() {
    let work = work("bad");
    let good = |id: &str| json!({"traceId": "t", "spanId": id, "kind": "tool_call", "startedAt": T0}).to_string();
    let mut text: Vec<u8> = Vec::new();
    let lines: Vec<Vec<u8>> = vec![
        good("a").into(),                                                                                  // 1
        br#"{"traceId": "t", "spanId": "cut", "kind": "tool_"#.to_vec(),                                    // 2: a broken line
        b"   ".to_vec(),                                                                                   // 3: empty: not counted
        br#"{"resourceSpans": []}"#.to_vec(),                                                               // 4: another format
        br#"{"traceId": "t", "spanId": "no-time", "kind": "tool_call"}"#.to_vec(),                         // 5: a span with no time
        json!({"traceId": "t", "spanId": "back", "kind": "k", "startedAt": 10, "endedAt": 5}).to_string().into(), // 6: the store refuses it
        b"[1, 2, 3]".to_vec(),                                                                             // 7
        json!({"traceId": "t", "name": "quality", "value": 1.0, "at": T0}).to_string().into(),             // 8: a good score
        json!({"traceId": "t", "name": "", "value": 1.0, "at": T0}).to_string().into(),                    // 9: a score the store refuses
        vec![b'{', 0xff, 0xfe, b'}'],                                                                      // 10: not UTF-8
        br#"{"id": "r1", "run_type": "llm", "start_time": "2024-04-29T00:49:12"}"#.to_vec(),               // 11: another format
        good("b").into(),                                                                                  // 12
        json!({"traceId": "t", "spanId": "c", "kind": "k", "startedAt": 1, "colour": "red"}).to_string().into(), // 13: an unknown field
        // 14: attributes 65 levels deep (the rule of the store: 64)
        format!(r#"{{"traceId": "t", "spanId": "deep", "kind": "k", "startedAt": 1, "attributes": {{"k": {}0{}}}}}"#, "[".repeat(64), "]".repeat(64)).into(),
    ];
    for l in &lines {
        text.extend_from_slice(l);
        text.extend_from_slice(b"\r\n"); // a file from Windows
    }
    let store = open(&work.join("s"));
    let report = run(&store, &work, Format::Magpie, text.clone()).unwrap();
    assert_eq!((report.lines, report.spans, report.scores, report.skipped_lines, report.refused), (13, 2, 1, 9, 1), "{report:?}");
    let got: Vec<(u64, &str)> = report.first_problems.iter().map(|p| (p.line, p.reason.as_str())).collect();
    let want = [
        (2, "not JSON"),
        (4, "an OTLP line"),
        (5, "missing field `startedAt`"),
        (6, "ended_at is before started_at"),
        (7, "not a JSON object"),
        (10, "not UTF-8"),
        (11, "a LangSmith run"),
        (13, "not a span: an unknown field, expected one of `traceId`"), // the field is not named (D262)
        (14, "attributes is nested deeper than 64 levels"),
        (9, "name must not be empty"), // found in pass 2, when the store refuses it
    ];
    assert_eq!(got.len(), want.len(), "{got:?}");
    for ((line, reason), (want_line, want_reason)) in got.iter().zip(want) {
        assert!(*line == want_line && reason.contains(want_reason), "line {line}: {reason}; expected line {want_line}: {want_reason}");
    }
    assert!(report.first_problems.iter().all(|p| p.file == "in.ndjson"));
    assert_eq!(store.get_trace("t").unwrap().iter().map(|s| s.span_id.clone()).collect::<Vec<_>>(), ["a", "b"], "the lines after a bad line are loaded");
    assert_eq!(store.get_scores("t").unwrap().len(), 1);
    store.close().unwrap();

    // strict: the first bad line ends the import, and the store has nothing.
    let store = open(&work.join("strict"));
    let mut opts = import::Options::new(Format::Magpie, 1 << 20, work.join("tmp"));
    opts.strict = true;
    match import::import(&store, vec![input("in.ndjson", text.clone())], &opts, &mut |_| {}) {
        Err(import::Error::BadLine(p)) => assert!(p.line == 2 && p.file == "in.ndjson" && p.reason.contains("not JSON"), "{p:?}"),
        other => panic!("{other:?}"),
    }
    store.commit().unwrap();
    assert_eq!(store.span_count(), 0);
    assert!(!work.join("tmp").exists());

    // Two files: a line number is the line of its file. More than 10 bad lines: all counted, 10 named.
    let many = "nonsense\n".repeat(25);
    let report = import::import(&store, vec![input("one", good("a")), input("two", format!("{}\n{many}", good("b")))], &import::Options::new(Format::Magpie, 1 << 20, work.join("tmp")), &mut |_| {}).unwrap();
    assert_eq!((report.files, report.spans, report.skipped_lines, report.first_problems.len()), (2, 2, 25, 10));
    assert_eq!((report.first_problems[0].file.as_str(), report.first_problems[0].line), ("two", 2));

    // A score whose key is too long for the index is skipped alone, and named.
    let score = |name: String| json!({"traceId": "long-key", "name": name, "value": 1.0, "at": T0}).to_string();
    let report = run(&store, &work, Format::Magpie, [score("n".repeat(65_531)), score("fits".into())].join("\n")).unwrap();
    assert_eq!((report.scores, report.refused, report.first_problems.len()), (1, 1, 1), "{report:?}");
    let p = &report.first_problems[0];
    assert!(p.line == 1 && p.reason.contains("longer than 65530 bytes together") && !p.reason.contains("nnnn"), "{p:?}");
    assert_eq!(store.get_scores("long-key").unwrap().len(), 1);

    // An empty file, and a file with only scores.
    let before = store.span_count();
    let report = run(&store, &work, Format::Magpie, "").unwrap();
    assert_eq!((report.lines, report.spans, report.scores, report.commits, report.runs, report.from), (0, 0, 0, 0, 0, None));
    let report = run(&store, &work, Format::Magpie, json!({"traceId": "no-spans", "name": "quality", "value": 0.25, "at": 5}).to_string()).unwrap();
    assert_eq!((report.spans, report.scores, report.from), (0, 1, None));
    assert_eq!(store.get_scores("no-spans").unwrap()[0].value, 0.25, "a score of a trace with no span is kept");
    assert_eq!(store.span_count(), before);

    // OTLP: a span with no start time is refused alone; a line of another format is skipped.
    let otlp = [
        json!({"resourceSpans": [{"scopeSpans": [{"spans": [
            {"traceId": "0102030405060708090a0b0c0d0e0f10", "spanId": "0102030405060708", "name": "ok", "startTimeUnixNano": "1764000000000000000"},
            {"traceId": "0102030405060708090a0b0c0d0e0f10", "spanId": "0102030405060709", "name": "no time"}]}]}]})
        .to_string(),
        good("a"),
        "{}".into(),
        json!({"resourceSpans": []}).to_string(), // an empty request is not an error
    ]
    .join("\n");
    let report = run(&store, &work, Format::Otlp, otlp).unwrap();
    assert_eq!((report.lines, report.spans, report.skipped_lines, report.refused), (4, 1, 2, 1), "{report:?}");
    let reasons: Vec<&str> = report.first_problems.iter().map(|p| p.reason.as_str()).collect();
    assert!(reasons[0].contains("startTimeUnixNano is not set") && reasons[1].contains("no resourceSpans") && reasons[2].contains("no resourceSpans"), "{reasons:?}");

    // A stop that is asked for, and a temporary folder that is not ours.
    let mut opts = import::Options::new(Format::Magpie, 1 << 20, work.join("tmp"));
    opts.stop = Some(Arc::new(AtomicBool::new(true)));
    assert!(matches!(import::import(&store, vec![input("in", good("z"))], &opts, &mut |_| {}), Err(import::Error::Stopped)));
    assert!(!work.join("tmp").exists());
    std::fs::create_dir_all(work.join("tmp")).unwrap();
    std::fs::write(work.join("tmp/run-000001"), "left by a killed import").unwrap();
    opts.stop = None;
    assert_eq!(import::import(&store, vec![input("in", good("z"))], &opts, &mut |_| {}).unwrap().spans, 1, "what a killed import left is removed");
    std::fs::create_dir_all(work.join("tmp")).unwrap();
    std::fs::write(work.join("tmp/notes.txt"), "not ours").unwrap();
    let err = import::import(&store, vec![input("in", good("z"))], &opts, &mut |_| {}).unwrap_err().to_string();
    assert!(err.contains("not a folder of an import") && work.join("tmp/notes.txt").exists(), "{err}");

    store.close().unwrap();
    std::fs::remove_dir_all(work).unwrap();
}

/// An OTLP line reads an odd value as live ingest does (user review F1): before, a text cut inside an emoji, a
/// `"NaN"` double or an id that is not hex made the WHOLE line a skipped line. Now the cut text is U+FFFD (and the
/// report counts it), the NaN is stored as over protobuf, and the span with the bad id is refused alone.
#[test]
fn an_odd_value_in_an_otlp_line_touches_only_its_span() {
    let work = work("odd-otlp");
    let store = open(&work.join("store"));
    let span = |trace: &str, id: u8, attr: &str| {
        format!(r#"{{"traceId":"{trace}","spanId":"{id:016x}","name":"chat m","startTimeUnixNano":"1764000000000000000","attributes":[{{"key":"gen_ai.completion","value":{{"stringValue":"oddline {id}"}}}},{attr}]}}"#)
    };
    let t = "0102030405060708090a0b0c0d0e0f10";
    let line = format!(
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{},{},{}]}}]}}]}}"#,
        span(t, 1, r#"{"key":"gen_ai.prompt","value":{"stringValue":"Your parcel is on its way now \ud83d"}}"#),
        span(t, 2, r#"{"key":"ratio","value":{"doubleValue":"NaN"}}"#),
        span("zz", 3, r#"{"key":"k","value":{"stringValue":"v"}}"#),
    );
    let report = run(&store, &work, Format::Otlp, line).unwrap();
    assert_eq!((report.lines, report.spans, report.skipped_lines, report.refused, report.replaced_characters), (1, 2, 0, 1, 1), "{report:?}");
    assert!(report.first_problems[0].reason.starts_with("span 2: traceId") && !report.first_problems[0].reason.contains("zz"), "{report:?}");
    let spans = store.get_trace(t).unwrap();
    assert_eq!(spans[0].input, "Your parcel is on its way now \u{FFFD}");
    assert_eq!(spans[1].attributes.as_ref().unwrap()["ratio"], "NaN");
    store.close().unwrap();
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn an_import_into_a_store_with_data_replaces_and_adds() {
    let work = work("has-data");
    let span = |trace: &str, id: &str, at: i64, out: &str| {
        let mut s = Span::new(trace, id, "tool_call", at);
        (s.output, s.ended_at, s.parent_span_id) = (out.into(), Some(at + 10), (id != "root").then(|| "root".into()));
        s
    };
    let live = vec![span("t1", "root", T0, "live"), span("t1", "s2", T0 + 1000, "live"), span("t2", "root", T0 + DAY, "live")];
    let file = vec![span("t1", "s2", T0 + 1000, "from the file"), span("t1", "s3", T0 + 2000, "from the file"), span("t0", "root", T0 - 30 * DAY, "older than all")];
    let store = open(&work.join("s"));
    store.upsert(live.clone()).unwrap();
    store.commit().unwrap();
    let text: String = file.iter().map(|s| serde_json::to_string(s).unwrap() + "\n").collect();
    assert_eq!(run(&store, &work, Format::Magpie, text).unwrap().spans, 3);
    // The same as one store with the last version of every span.
    let want = open(&work.join("want"));
    want.upsert(vec![live[0].clone(), live[2].clone()].into_iter().chain(file)).unwrap();
    want.commit().unwrap();
    assert_eq!(export(&store), export(&want));
    assert_eq!(answers(&store), answers(&want));
    for s in [store, want] {
        s.close().unwrap();
    }
    std::fs::remove_dir_all(work).unwrap();
}

/// `examples/trace.json` of opentelemetry-proto as one line, the way the Collector's file exporter writes a request.
fn otel_example() -> String {
    serde_json::from_str::<Value>(include_str!("samples/otlp-trace.json")).unwrap().to_string()
}

/// A fake agent run as OTLP/JSON, with the attribute names of live traffic: the request of `tests/server.rs`
/// (`agent_run`), written as the OTLP/JSON rules ask (hex ids, 64-bit numbers as text, enum numbers).
fn agent_run_line(trace: u8, at_ms: u64) -> String {
    let hex = |b: u8, n: usize| format!("{b:02x}").repeat(n);
    let ns = |ms: u64| (1_764_000_000_000_000_000u64 + (at_ms + ms) * 1_000_000).to_string();
    let s = |k: &str, v: &str| json!({"key": k, "value": {"stringValue": v}});
    let i = |k: &str, v: i64| json!({"key": k, "value": {"intValue": v.to_string()}});
    let msg = |role: &str, text: &str| json!([{"role": role, "parts": [{"type": "text", "content": text}]}]).to_string();
    let chat = |id: u8, at: u64, prompt: &str, answer: &str| {
        json!({"traceId": hex(trace, 16), "spanId": hex(id, 8), "parentSpanId": hex(1, 8), "name": "chat made-up-chat", "kind": 3,
            "startTimeUnixNano": ns(at), "endTimeUnixNano": ns(at + 100),
            "attributes": [s("gen_ai.operation.name", "chat"), s("gen_ai.request.model", "made-up-chat"), i("gen_ai.usage.input_tokens", 100), i("gen_ai.usage.output_tokens", 20),
                s("gen_ai.input.messages", &msg("user", prompt)), s("gen_ai.output.messages", &msg("assistant", answer)), json!({"key": "temperature", "value": {"doubleValue": 0.2}}),
                i("gen_ai.usage.cache_read.input_tokens", 40), i("gen_ai.usage.reasoning.output_tokens", 5), json!({"key": "gen_ai.response.time_to_first_chunk", "value": {"doubleValue": 0.05}})]})
    };
    json!({"resourceSpans": [{
        "resource": {"attributes": [s("service.name", "support-bot"), s("deployment.environment.name", "test"), s("host.name", "box-1")]},
        "scopeSpans": [{"scope": {"name": "manual", "version": "1.2"}, "spans": [
            {"traceId": hex(trace, 16), "spanId": hex(1, 8), "name": "invoke_agent support", "kind": 1, "startTimeUnixNano": ns(0), "endTimeUnixNano": ns(5000),
             "attributes": [s("gen_ai.operation.name", "invoke_agent"), i("gen_ai.usage.input_tokens", 999), s("user.id", "u-42"), s("gen_ai.conversation.id", "conv-1")]},
            chat(2, 100, "What is your refund policy for damaged parcels?", "Full refund within 30 days."),
            chat(3, 200, "Summarize the shipping delay\nfor order A-17", "It is two days late."),
            {"traceId": hex(trace, 16), "spanId": hex(4, 8), "parentSpanId": hex(1, 8), "name": "execute_tool lookup_order", "kind": 3, "startTimeUnixNano": ns(300), "endTimeUnixNano": ns(400),
             "attributes": [s("gen_ai.operation.name", "execute_tool"), s("gen_ai.tool.call.arguments", r#"{"order_id":"A-17"}"#)],
             "status": {"code": 2},
             "events": [{"timeUnixNano": ns(350), "name": "exception", "attributes": [s("exception.type", "TimeoutError"), s("exception.message", "orders API timed out")]}]},
            {"traceId": "abcd", "spanId": hex(6, 8), "name": "bad ids", "startTimeUnixNano": "1"}
        ]}]
    }]})
    .to_string()
}

#[tokio::test]
async fn an_otlp_file_gives_the_spans_of_live_ingest() {
    let work = work("otlp");
    // Requests at different times, in a file in no time order, and the example of the OpenTelemetry project.
    let lines = [agent_run_line(0x33, 7 * 86_400_000), otel_example(), agent_run_line(0x11, 0), agent_run_line(0x22, 3_600_000)];

    // Live: each request to POST /v1/traces. Both stores have the price table of a server with `--prices` (a made-up
    // model: a model of the table in the box would get its price from the server first, pricing.rs).
    let live = Arc::new(open_priced(&work.join("live")));
    let app = Server::new(live.clone(), 16 << 20).http();
    for line in &lines {
        let req = Request::post("/v1/traces").header("content-type", "application/json").body(Body::from(line.clone())).unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::OK);
    }
    live.commit().unwrap();

    // The same requests as a file.
    let file = open_priced(&work.join("file"));
    let report = run(&file, &work, Format::Otlp, lines.join("\n")).unwrap();
    assert_eq!((report.lines, report.spans, report.skipped_lines, report.refused), (4, 13, 0, 3), "{report:?}");
    // A refused span is named by its number in the request, not by its name "bad ids" (D262).
    assert!(report.first_problems.iter().all(|p| p.reason.starts_with("span 4: traceId must be 16 bytes") && !p.reason.contains("bad ids")), "{report:?}");
    assert_eq!(report.first_problems.iter().map(|p| p.line).collect::<Vec<_>>(), [1, 3, 4]);
    file.commit().unwrap();

    let (spans, _) = export(&file);
    assert_eq!(spans.len(), 13);
    assert_eq!(spans, export(&live).0, "a span from a file is the span of live ingest");
    assert_eq!(answers(&file), answers(&live));
    // The usage fields of a model call (ANU-43), and its cost from the price table: 100 input tokens at 3 and
    // 20 output tokens at 15 dollars per million.
    let chat = &file.get_trace(&"11".repeat(16)).unwrap()[1];
    assert_eq!((chat.input_tokens, chat.cache_read_tokens, chat.output_tokens, chat.reasoning_tokens, chat.time_to_first_token_ms), (100, 40, 20, 5, Some(50)));
    assert_eq!((chat.input_cost, chat.output_cost, chat.cost, chat.cost_computed), (Some(0.0003), Some(0.0003), Some(0.0006), true));

    // The example of the OpenTelemetry project: upper-case hex ids, 64-bit numbers as text, an enum number.
    let s = &file.get_trace("5b8efff798038103d269b633813fc60c").unwrap()[0];
    assert_eq!((s.span_id.as_str(), s.parent_span_id.as_deref(), s.name.as_str(), s.kind.as_str()), ("eee19b7ec3c1b174", Some("eee19b7ec3c1b173"), "I'm a server span", "server"));
    assert_eq!((s.started_at, s.ended_at, s.service.as_deref()), (1_544_712_660_000, Some(1_544_712_661_000), Some("my.service")));
    let a = s.attributes.as_ref().unwrap();
    assert_eq!((&a["my.span.attr"], &a["otel.scope.name"], &a["otel.scope.version"]), (&json!("some value"), &json!("my.library"), &json!("1.0.0")));

    drop(app);
    Arc::try_unwrap(live).ok().unwrap().close().unwrap();
    file.close().unwrap();
    std::fs::remove_dir_all(work).unwrap();
}

/// A run of LangSmith with a key that `serde_json` reads in its own way in this build, in a JSON value of the line
/// (`events`): the import stores the values of the line. (The JSON TEXT columns: the unit test of `langsmith.rs`.)
#[test]
fn a_langsmith_run_with_a_reserved_key() {
    let work = work("langsmith-key");
    let store = open(&work.join("s"));
    let line = r#"{"id":"run-1","trace_id":"trace-1","name":"n","run_type":"tool","start_time":"2026-01-01T00:00:00Z","events":[{"$serde_json::private::RawValue":"1"},{"name":"x"}]}"#;
    let report = run(&store, &work, Format::Langsmith, line).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (1, 0), "{report:?}");
    let spans = store.get_trace("trace-1").unwrap();
    assert_eq!(serde_json::to_string(&spans[0].events).unwrap(), r#"[{"$serde_json::private::RawValue":"1"},{"name":"x"}]"#, "the events of the run changed on the way into the store");
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// The inputs and outputs of a tool run are data (F171): every key stays, also when they look like a message. In
/// another run a message is a message, and the span says that its random id is not in the text.
#[test]
fn a_langsmith_tool_run_keeps_every_key() {
    let work = work("langsmith-tool");
    let store = open(&work.join("s"));
    let run_of = |id: &str, of: &str, inputs: Value, outputs: Value| json!({"id": id, "trace_id": "t", "name": "n", "run_type": of, "start_time": "2026-01-01T00:00:00Z", "inputs": inputs, "outputs": outputs}).to_string();
    let tool = run_of("r1", "tool", json!({"id": "orchard", "value": "Mumbai"}), json!({"id": "orchard", "role": "user", "content": "hi"}));
    let model = run_of("r2", "llm", json!({"messages": [{"role": "user", "content": "hi"}]}), json!({"id": "msg-1", "role": "assistant", "content": "hello"}));
    let report = run(&store, &work, Format::Langsmith, [tool, model].join("\n")).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (2, 0), "{report:?}");
    let spans = store.get_trace("t").unwrap();
    let of = |id: &str| spans.iter().find(|s| s.span_id == id).map(|s| (s.input.as_str(), s.output.as_str(), s.attributes.as_ref().unwrap().get("magpie.left_out"))).unwrap();
    assert_eq!(of("r1"), ("id: orchard\nvalue: Mumbai", "content: hi\nid: orchard\nrole: user", None));
    assert_eq!(of("r2"), ("user: hi", "assistant: hello", Some(&json!(["id"]))));
    store.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// F171, the third review: a chat of LangChain with no tool is not found by `tool` (its messages have `tool_calls: []`),
/// in an OTLP file of LangSmith's exporter and in the runs of LangSmith. The runs of the two samples: `genai.rs`.
#[test]
fn a_chat_of_langchain_is_not_found_by_its_envelope() {
    for (name, format, sample, sdks) in [
        ("langchain-otlp", Format::Otlp, include_str!("samples/otlp-langchain.json"), 1),
        ("langchain-runs", Format::Langsmith, include_str!("samples/langsmith-langchain.jsonl"), 2),
    ] {
        let work = work(name);
        let store = open(&work.join("s"));
        let opts = import::Options::new(format, 64 << 20, work.join("tmp"));
        let report = import::import(&store, vec![input("in.ndjson", sample)], &opts, &mut |_| {}).unwrap();
        assert!(report.spans > 20 && report.skipped_lines == 0, "{report:?}");
        let found = |text: &str| store.count(&Filter { text: Some(Text::words(text)), ..Default::default() }).unwrap();
        // `weather`, and the model call that got its result. The result itself is data, with the keys that LangChain gives it.
        assert_eq!((found("tool"), found("weather")), (2 * sdks, 3 * sdks), "{name}");
        assert!(found("kwargs") <= sdks && found("constructor") < sdks && found("null") + found("generations") == 0, "{name}");
        assert!(found("Mumbai") > 10, "{name}");
        store.close().unwrap();
        std::fs::remove_dir_all(work).unwrap();
    }
}

#[test]
fn a_langsmith_run() {
    let work = work("langsmith");
    let store = open(&work.join("s"));
    // The example of LangSmith's docs, as one line.
    let sample = serde_json::from_str::<Value>(include_str!("samples/langsmith-run.json")).unwrap().to_string();
    let report = run(&store, &work, Format::Langsmith, sample).unwrap();
    assert_eq!((report.spans, report.scores, report.skipped_lines), (1, 1, 0), "{report:?}");
    let spans = store.get_trace("df570c03-5a03-4cea-8df0-c162d05127ac").unwrap();
    let s = &spans[0];
    assert_eq!((s.span_id.as_str(), s.parent_span_id.as_deref()), ("497f6eca-6276-4993-bfeb-53cbbbba6f08", Some("f8faf8c1-9778-49a4-9004-628cdb0047e5")));
    assert_eq!((s.name.as_str(), s.kind.as_str()), ("string", "model_generation"));
    assert_eq!((s.started_at, s.ended_at), (1_714_351_752_090, Some(1_714_351_752_459)), "2024-04-29T00:49:12.090000 and .459000, UTC");
    assert_eq!((s.input_tokens, s.output_tokens, s.cost, s.input_cost, s.output_cost, s.time_to_first_token_ms), (0, 0, Some(0.0), Some(0.0), Some(0.0), None));
    assert_eq!((s.status, s.error.as_deref(), s.tags.as_slice()), (Status::Error, Some("string"), &["foo".to_string()][..]));
    assert_eq!((s.input.as_str(), s.output.as_str(), s.model.as_deref(), s.session_id.as_deref()), ("", "", None, None));
    let a = s.attributes.as_ref().unwrap();
    // The run's session_id is its project: an attribute, not the session of the trace.
    assert_eq!((&a["langsmith"]["session_id"], &a["langsmith"]["reference_example_id"]), (&json!("1ffd059c-17ea-40a8-8aef-70fd0307db82"), &json!("9fb06aaa-105f-4c87-845f-47d62ffd7ee6")));
    assert_eq!((&a["magpie.mapping"], s.events.as_ref()), (&json!("langsmith-2"), Some(&json!([{}]))));
    let scores = store.get_scores("df570c03-5a03-4cea-8df0-c162d05127ac").unwrap();
    assert_eq!(scores.len(), 1);
    let sc = &scores[0];
    assert_eq!((sc.name.as_str(), sc.value, sc.span_id.as_deref(), sc.source.as_deref(), sc.at), ("correctness", 1.0, Some("497f6eca-6276-4993-bfeb-53cbbbba6f08"), Some("langsmith"), 1_714_351_752_459));

    // NOT a sample of LangSmith: runs made by this test with the field names of that page, for what the example
    // leaves empty. A root chain run with the totals of its trace, and a model call under it whose JSON fields
    // are text, as a Parquet export keeps them.
    let root = json!({"id": "r1", "trace_id": "tr", "parent_run_id": null, "name": "agent", "run_type": "chain", "start_time": "2026-11-01T10:00:00Z", "end_time": "2026-11-01T10:00:02.5Z",
        "status": "success", "error": null, "inputs": {"question": "Where is my parcel?"}, "outputs": {"answer": "On its way."},
        "prompt_tokens": 12, "completion_tokens": 4, "total_tokens": 16, "total_cost": "0.0004", "tags": ["prod"],
        "extra": {"metadata": {"thread_id": "thread-9", "user_id": "u-7"}, "runtime": {"sdk": "x"}}, "feedback_stats": {"helpful": {"n": 3, "avg": 0.5}, "note": {"n": 1}}});
    let call = json!({"id": "r2", "trace_id": "tr", "parent_run_id": "r1", "name": "ChatModel", "run_type": "llm", "start_time": "2026-11-01 10:00:00.250000", "end_time": "2026-11-01 10:00:01.250000",
        "status": "success", "inputs": r#"{"messages": [{"role": "user", "content": "Where is my parcel?"}]}"#, "outputs": r#"{"messages": [{"role": "assistant", "content": "On its way."}]}"#,
        "prompt_tokens": 12, "completion_tokens": 4, "total_cost": 0.0004, "prompt_cost": 0.0003, "completion_cost": 0.0001, "first_token_time": "2026-11-01 10:00:00.650000",
        "extra": r#"{"metadata": {"ls_model_name": "gpt-x", "ls_provider": "openai", "session_id": "thread-9"}}"#, "events": "[]"});
    let bad = [json!({"id": "r3", "trace_id": "tr", "start_time": "yesterday"}), json!({"trace_id": "tr", "start_time": "2026-11-01T10:00:00Z"}), json!({"id": "r5", "trace_id": "tr"})];
    let text = [call.to_string(), root.to_string()].into_iter().chain(bad.iter().map(Value::to_string)).collect::<Vec<_>>().join("\n");
    let report = run(&store, &work, Format::Langsmith, text).unwrap();
    assert_eq!((report.spans, report.scores, report.skipped_lines), (2, 1, 3), "{report:?}");
    let reasons: Vec<&str> = report.first_problems.iter().map(|p| p.reason.as_str()).collect();
    assert!(reasons[0].contains("is not a time") && reasons[1].contains("no id") && reasons[2].contains("no start_time"), "{reasons:?}");
    let spans = store.get_trace("tr").unwrap();
    let (root, call) = (&spans[0], &spans[1]);
    assert_eq!((root.span_id.as_str(), root.kind.as_str(), root.started_at, root.ended_at), ("r1", "chain", 1_793_527_200_000, Some(1_793_527_202_500)));
    assert_eq!((root.input_tokens, root.cost, root.status), (0, None, Status::Ok), "the totals of the trace are on its root: not counted again");
    assert_eq!((root.session_id.as_deref(), root.user_id.as_deref()), (Some("thread-9"), Some("u-7")));
    assert_eq!((root.input.as_str(), root.output.as_str()), ("question: Where is my parcel?", "answer: On its way."));
    let a = root.attributes.as_ref().unwrap();
    assert_eq!((&a["metadata"]["thread_id"], &a["langsmith"]["total_tokens"], &a["langsmith"]["total_cost"], &a["langsmith"]["extra"]["runtime"]["sdk"]), (&json!("thread-9"), &json!(16), &json!("0.0004"), &json!("x")));
    assert_eq!((call.kind.as_str(), call.model.as_deref(), call.input_tokens, call.output_tokens, call.cost), ("model_generation", Some("gpt-x"), 12, 4, Some(0.0004)));
    assert_eq!((call.input_cost, call.output_cost, call.time_to_first_token_ms, call.cost_computed), (Some(0.0003), Some(0.0001), Some(400), false));
    assert_eq!((call.input.as_str(), call.output.as_str(), call.session_id.as_deref(), call.started_at), ("user: Where is my parcel?", "assistant: On its way.", Some("thread-9"), 1_793_527_200_250));
    assert_eq!(call.events, None);
    let scores = store.get_scores("tr").unwrap();
    assert_eq!(scores.len(), 1, "a feedback key with no average gives no score");
    assert_eq!((scores[0].name.as_str(), scores[0].value, scores[0].span_id.as_deref(), scores[0].comment.as_deref()), ("helpful", 0.5, None, Some("the average of 3 feedback values")));
    let traces = store.find_traces(&TraceQuery { limit: 10, ..Default::default() }).unwrap();
    let t = traces.traces.iter().find(|t| t.trace_id == "tr").unwrap();
    assert_eq!((t.input_tokens, t.output_tokens, t.cost_nanos, t.session_id.as_deref()), (12, 4, 400_000, Some("thread-9")));

    store.close().unwrap();
    std::fs::remove_dir_all(work).unwrap();
}

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// 1 KB spans in a made-up order, as lines.
fn kb_spans(n: u64) -> (Vec<String>, String) {
    let mut r = Rng(42);
    let mut lines: Vec<String> = (0..n)
        .map(|i| {
            let mut s = Span::new(format!("t{:05}", i / 8), format!("s{}", i % 8), "tool_call", T0 + (i / 8) as i64 * 30_000 + (i % 8) as i64 * 900);
            s.input = (0..140).map(|_| WORDS[r.below(WORDS.len() as u64) as usize]).collect::<Vec<_>>().join(" ");
            serde_json::to_string(&s).unwrap()
        })
        .collect();
    r.shuffle(&mut lines);
    let text = lines.iter().map(|l| format!("{l}\n")).collect();
    lines.sort();
    (lines, text)
}

/// The command is killed in pass 2 (it aborts itself after 20,000 of 30,000 spans went to the store, some of
/// them in a commit and some not). Then it is run again: every span is there once.
#[test]
fn a_killed_import_is_run_again() {
    for durability in ["none", "os"] {
        let work = work(&format!("killed-{durability}"));
        let (lines, text) = kb_spans(30_000);
        std::fs::write(work.join("spans.ndjson"), &text).unwrap();
        let (store, tmp) = (work.join("store"), work.join("store.import-tmp"));
        let import = |abort: Option<&str>| {
            let mut c = server();
            c.args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie", "--memory-mb", "64", "--durability", durability, work.join("spans.ndjson").to_str().unwrap()]);
            c.env_remove("MAGPIE_IMPORT_ABORT_AFTER_SPANS");
            if let Some(n) = abort {
                c.env("MAGPIE_IMPORT_ABORT_AFTER_SPANS", n);
            }
            c.output().unwrap()
        };
        let killed = import(Some("20000"));
        assert!(!killed.status.success() && killed.status.code().is_none(), "{durability}: killed by a signal: {:?}", killed.status);
        assert!(killed.stdout.is_empty() && String::from_utf8_lossy(&killed.stderr).contains("pass 2"), "{}", String::from_utf8_lossy(&killed.stderr));
        assert!(tmp.exists(), "a killed import leaves its temporary files");
        // In the middle: the commits before the kill are in the store, the rest is not (with a write log: it is
        // in the log, and comes back when the store opens).
        let ro = Store::open(&store, Options { read_only: true, ..Options::default() }).unwrap();
        let before = ro.span_count();
        drop(ro);
        assert!(before > 0 && before < 30_000, "{durability}: {before} spans committed at the kill");

        let again = import(None);
        assert!(again.status.success(), "{durability}: {}", String::from_utf8_lossy(&again.stderr));
        let report: Value = serde_json::from_slice(&again.stdout).unwrap();
        assert_eq!((&report["spans"], &report["spansInStore"], &report["tracesInStore"], &report["skippedLines"]), (&json!(30_000), &json!(30_000), &json!(3750), &json!(0)), "{report}");
        assert!(!tmp.exists(), "the temporary folder of the killed import and of this one are gone");
        let ro = Store::open(&store, Options { read_only: true, ..Options::default() }).unwrap();
        assert_eq!(ro.span_count(), 30_000, "{durability}: no span twice, none missing");
        assert_eq!(export(&ro).0, lines, "{durability}: every span as in the file");
        assert!(files_follow_time(&ro) >= 1);
        drop(ro);
        std::fs::remove_dir_all(work).unwrap();
    }
}

/// SIGINT while the command reads: it ends with exit code 130, removes its temporary folder and closes the store.
#[cfg(unix)]
#[test]
fn the_command_stops_on_a_signal() {
    use std::io::{BufRead, BufReader, Read};
    let work = work("signal");
    let (_, text) = kb_spans(3_000);
    let store = work.join("store");
    let mut child = server()
        .args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie", "--memory-mb", "64", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    stdin.flush().unwrap();
    assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
    // The command says that it stops; only then does its input end.
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut seen = String::new();
    while !seen.contains("stopping") {
        assert!(err.read_line(&mut seen).unwrap() > 0, "the command ended before it said that it stops: {seen}");
    }
    drop(stdin);
    let status = child.wait().unwrap();
    err.read_to_string(&mut seen).unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(status.code(), Some(130), "{seen}");
    assert!(out.is_empty() && seen.contains("run the import again"), "{seen}");
    assert!(!work.join("store.import-tmp").exists(), "the temporary folder is removed");
    // The store was closed: it opens, and the same command without a signal finishes the import.
    let done = server().args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    done.stdin.as_ref().unwrap().write_all(text.as_bytes()).unwrap();
    let done = done.wait_with_output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&done.stdout).unwrap()["spansInStore"], 3000);
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn the_command() {
    let work = work("command");
    let (lines, text) = kb_spans(2_000);
    let run = |args: &[&str], stdin: Option<&[u8]>| {
        let mut child = server().arg("import").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.unwrap_or_default()).unwrap();
        let out = child.wait_with_output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    // A tenant's store, from a gzip file and from the standard input.
    let gz = work.join("half.ndjson.gz");
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::fast());
    let half = text.len() / 2 + text[text.len() / 2..].find('\n').unwrap() + 1;
    e.write_all(text[..half].as_bytes()).unwrap();
    e.finish().unwrap();
    let tenants = work.join("tenants");
    let (code, out, err) = run(&["--tenants-dir", tenants.to_str().unwrap(), "--tenant", "acme", "--format=magpie", "--memory-mb", "64", gz.to_str().unwrap(), "-"], Some(text[half..].as_bytes()));
    assert_eq!(code, Some(0), "{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((&report["spans"], &report["files"], &report["spansInStore"], &report["format"]), (&json!(2000), &json!(2), &json!(2000), &json!("magpie")), "{report}");
    assert!(report["from"].as_i64() < report["to"].as_i64() && report["seconds"].is_number());
    assert!(err.contains("pass 1 (read)") && err.contains("pass 2 (write): 2,000 of 2,000 spans and scores written"), "{err}");
    // For a person (D592): the last line says what came in and what the store holds; a size has the unit that fits.
    let last = err.lines().last().unwrap();
    let traces = report["tracesInStore"].as_u64().unwrap();
    assert!(last.starts_with("magpie-server import: imported 2,000 spans from 2 files in ") && last.ends_with(&format!(" s. The store now has 2,000 spans in {traces} traces.")), "{err}");
    let read = err.lines().filter(|l| l.contains("pass 1 (read)")).last().unwrap();
    assert!(read.contains(",000 lines, ") && (read.contains(" KB, ") || read.contains(" MB, ")) && !err.contains(" GB"), "{err}");
    assert_eq!(std::fs::read_dir(&tenants).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>(), ["acme"], "only the tenant's store is left in the folder");
    let ro = Store::open(tenants.join("acme"), Options { read_only: true, ..Options::default() }).unwrap();
    assert_eq!(export(&ro).0, lines);
    drop(ro);

    // The wrong format: nothing is imported, and the command says so with exit code 1.
    std::fs::write(work.join("spans.ndjson"), &text).unwrap();
    let store = work.join("store");
    let (code, out, err) = run(&["--dir", store.to_str().unwrap(), "--format", "otlp", work.join("spans.ndjson").to_str().unwrap()], None);
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["skippedLines"], 2000);
    assert!(err.contains("nothing was imported") && err.contains("no resourceSpans") && !err.contains("The store now has"), "{err}");
    // --strict: exit code 1 at the first bad line, no summary.
    let (code, out, err) = run(&["--dir", store.to_str().unwrap(), "--format", "otlp", "--strict", work.join("spans.ndjson").to_str().unwrap()], None);
    assert!(code == Some(1) && out.is_empty() && err.contains("spans.ndjson line 1: no resourceSpans"), "{code:?} {err}");

    // --prices: an OTLP span with tokens and no cost gets the cost of the table, as in a server with --prices.
    std::fs::write(work.join("prices.json"), PRICES).unwrap();
    std::fs::write(work.join("otlp.json"), agent_run_line(0x44, 0)).unwrap();
    let priced = work.join("priced");
    let (code, _, err) = run(&["--dir", priced.to_str().unwrap(), "--format", "otlp", "--prices", work.join("prices.json").to_str().unwrap(), work.join("otlp.json").to_str().unwrap()], None);
    assert_eq!(code, Some(0), "{err}");
    let ro = Store::open(&priced, Options { read_only: true, ..Options::default() }).unwrap();
    let chat = &ro.get_trace(&"44".repeat(16)).unwrap()[1];
    assert_eq!((chat.cost, chat.cost_computed, chat.cache_read_tokens), (Some(0.0006), true, 40));
    drop(ro);
    let (code, _, err) = run(&["--dir", priced.to_str().unwrap(), "--format", "otlp", "--prices", "/no/such/prices.json", work.join("otlp.json").to_str().unwrap()], None);
    assert!(code == Some(1) && err.contains("price table"), "{code:?} {err}");

    // Wrong use: exit code 2, the reason and a hint (not the whole usage).
    for args in [
        &["--dir", "x", "--format", "magpie"][..],                                    // no file
        &["--dir", "x", "file"],                                                      // no format
        &["--format", "magpie", "file"],                                              // no store
        &["--tenants-dir", "x", "--format", "magpie", "file"],                        // no tenant
        &["--tenants-dir", "x", "--tenant", "Acme", "--format", "magpie", "file"],    // a bad tenant id
        &["--dir", "x", "--format", "csv", "file"],
        &["--dir", "x", "--format", "magpie", "--memory-mb", "8", "file"],
        &["--dir", "x", "--format", "magpie", "--fast", "yes", "file"],
    ] {
        let (code, _, err) = run(args, None);
        assert!(code == Some(2) && err.contains("magpie-server --help") && !err.contains("usage:"), "{args:?}: {code:?} {err}");
    }
    // A file that is not there: exit code 1 before the store is made.
    let (code, _, err) = run(&["--dir", work.join("never").to_str().unwrap(), "--format", "magpie", "/no/such/file"], None);
    assert!(code == Some(1) && err.contains("cannot open /no/such/file") && !work.join("never").exists(), "{err}");
    std::fs::remove_dir_all(work).unwrap();
}
