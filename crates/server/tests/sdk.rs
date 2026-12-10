//! The real SDKs against the real binary (ANU-97, ANU-98): `tests/sdk/run.py` sends traces as a user's app does, to
//! a fake OpenAI endpoint in its own process (no key, no network), and this test finds the prompt by a search.
//!
//! - The OpenTelemetry GenAI instrumentation of OpenAI puts the text in LOG events: 2.3b0 with `true` (the events of
//!   semantic conventions 1.30), 2.4b0 with `event_only` (one `gen_ai.client.inference.operation.details`). Before
//!   ANU-97 the search found nothing: the server answered the logs as rejected. With `span_only` the text is on the
//!   span (that worked before).
//! - The Langfuse SDK v5 (5.3.0) as it is: `Basic` auth, the path `/api/public/otel/v1/traces`, the `langfuse.*`
//!   names. Before ANU-98: 401 with keys, 404 without (the path), and no input, tokens or model.
//!
//! Needs a Python with the pinned SDKs: `crates/server/tests/sdk/setup.sh` makes it, then
//! `MAGPIE_SDK_PYTHON=crates/server/tests/sdk/.venv/bin/python`, and for 2.3b0
//! `MAGPIE_SDK_PYTHON_OLD=crates/server/tests/sdk/old/.venv/bin/python`. Without them a test or a case prints
//! SKIPPED (that is not a pass: the run did not happen).

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn python() -> Option<PathBuf> {
    python_of("MAGPIE_SDK_PYTHON")
}

fn python_of(var: &str) -> Option<PathBuf> {
    let p = std::env::var_os(var).map(PathBuf::from)?;
    // Relative to the repo root, as the docs write it; cargo runs a test in the crate folder.
    let p = if p.is_relative() { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(p) } else { p };
    Some(p)
}

fn skipped(test: &str) -> bool {
    if python().is_none() {
        eprintln!("SKIPPED {test}: MAGPIE_SDK_PYTHON is not set (crates/server/tests/sdk/setup.sh makes the venv)");
        return true;
    }
    false
}

/// A new word that no other test writes.
fn word(prefix: &str) -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{prefix}{:x}", (n ^ u128::from(std::process::id()) << 40) & 0xffff_ffff_ffff)
}

fn http(port: u16, method: &str, path: &str, auth: Option<&str>, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let auth = auth.map_or(String::new(), |a| format!("authorization: {a}\r\n"));
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n", body.len());
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let status = String::from_utf8_lossy(&out[..end]).split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_slice(&out[end + 4..]).unwrap_or(Value::Null))
}

/// The spans that a search for `w` finds, read whole, waiting up to 30 s for the commit of the server.
fn find(port: u16, auth: Option<&str>, w: &str) -> Vec<Value> {
    let t = Instant::now();
    loop {
        let (status, r) = http(port, "POST", "/v1/search", auth, &json!({"filter": {"text": {"words": w}}, "limit": 20}).to_string());
        assert_eq!(status, 200, "{r}");
        let hits = r["spans"].as_array().unwrap().clone();
        if !hits.is_empty() || t.elapsed() > Duration::from_secs(30) {
            return hits.iter().map(|h| http(port, "GET", &format!("/v1/traces/{}/spans/{}", h["traceId"].as_str().unwrap(), h["spanId"].as_str().unwrap()), auth, "").1).collect();
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Every span of a trace, whole.
fn trace(port: u16, auth: Option<&str>, id: &str) -> Vec<Value> {
    let (status, r) = http(port, "GET", &format!("/v1/traces/{id}"), auth, "");
    assert_eq!(status, 200, "{r}");
    r["spans"].as_array().unwrap().clone()
}

/// Runs `run.py <case>` with `env` (and nothing of this process's OTEL_ or LANGFUSE_ variables). Its trace id.
fn run(case: &str, env: &[(&str, String)]) -> Option<String> {
    run_with(python().unwrap(), case, env)
}

fn run_with(py: PathBuf, case: &str, env: &[(&str, String)]) -> Option<String> {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sdk/run.py");
    let mut cmd = Command::new(py);
    cmd.arg(&script).arg(case).env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).stdin(Stdio::null());
    if let Some(home) = std::env::var_os("HOME") {
        cmd.env("HOME", home);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{case}: {}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let line: Value = serde_json::from_slice(out.stdout.trim_ascii()).unwrap_or_else(|e| panic!("{case}: {e}: {}", String::from_utf8_lossy(&out.stdout)));
    line["traceId"].as_str().map(str::to_owned)
}

fn server(dir: &std::path::Path, extra: &[&str]) -> common::Started {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--no-ui"]).args(extra);
    common::start(cmd)
}

fn stop(mut s: common::Started) -> String {
    let _ = Command::new("kill").args(["-INT", &s.child.id().to_string()]).status();
    let t = Instant::now();
    while matches!(s.child.try_wait(), Ok(None)) && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = s.child.kill();
    let _ = s.child.wait();
    s.err.join().unwrap()
}

/// ANU-97: the OpenAI instrumentation with content on events (both conventions) and on the span. The prompt and
/// the answer are found; the model call keeps its model and tokens, and the text is in the call's trace, under it.
#[test]
fn otel_genai_prompts_are_found() {
    if skipped("otel_genai_prompts_are_found") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = server(dir.path(), &[]);
    let endpoint = format!("http://127.0.0.1:{}", s.http);
    for (case, settings) in [
        // `opentelemetry-instrumentation-openai-v2` 2.3b0 (MAGPIE_SDK_PYTHON_OLD).
        ("otel-events", vec![("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT", "true")]),
        // 2.4b0.
        ("otel-latest-events", vec![("OTEL_SEMCONV_STABILITY_OPT_IN", "gen_ai_latest_experimental"), ("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT", "event_only")]),
        ("otel-span-only", vec![("OTEL_SEMCONV_STABILITY_OPT_IN", "gen_ai_latest_experimental"), ("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT", "span_only")]),
    ] {
        let (prompt, answer) = (word("prompt"), word("answer"));
        let mut env: Vec<(&str, String)> = settings.iter().map(|(k, v)| (*k, v.to_string())).collect();
        env.extend([("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.clone()), ("OTEL_SERVICE_NAME", "sdk-test".into()), ("PROMPT", format!("where is parcel {prompt}")), ("ANSWER", format!("parcel {answer} left the depot"))]);
        if case == "otel-events" {
            let Some(old) = python_of("MAGPIE_SDK_PYTHON_OLD") else {
                eprintln!("SKIPPED otel_genai_prompts_are_found, case otel-events: MAGPIE_SDK_PYTHON_OLD is not set");
                continue;
            };
            run_with(old, case, &env);
        } else {
            run(case, &env);
        }
        let hits = find(s.http, None, &prompt);
        assert_eq!(hits.len(), 1, "{case}: the prompt must be found once: {hits:?}");
        let hit = &hits[0];
        let spans = trace(s.http, None, hit["traceId"].as_str().unwrap());
        let call = spans.iter().find(|x| x["kind"] == "model_generation").unwrap_or_else(|| panic!("{case}: no model call in {spans:?}"));
        assert_eq!((call["model"].as_str(), call["inputTokens"].as_u64(), call["outputTokens"].as_u64()), (Some("gpt-4o-mini"), Some(11), Some(7)), "{case}: {call}");
        if case == "otel-span-only" {
            assert_eq!(hit["spanId"], call["spanId"], "{case}: the text is on the call");
        } else {
            assert_eq!((hit["kind"].as_str(), hit["parentSpanId"].as_str()), (Some("gen_ai.events"), call["spanId"].as_str()), "{case}: {hit}");
        }
        assert!(hit["input"].as_str().unwrap().contains(&format!("where is parcel {prompt}")), "{case}: {hit}");
        assert!(hit["input"].as_str().unwrap().contains("Answer in one line."), "{case}: the system message: {hit}");
        assert!(hit["output"].as_str().unwrap().contains(&format!("parcel {answer} left the depot")), "{case}: {hit}");
        assert_eq!(find(s.http, None, &answer).len(), 1, "{case}: the answer is found too");
    }
    let err = stop(s);
    assert!(!err.contains("panicked"), "{err}");
}

/// ANU-97: a `gen_ai.evaluation.result` event of the GenAI conventions becomes a score on its span.
#[test]
fn otel_evaluation_events_are_scores() {
    if skipped("otel_evaluation_events_are_scores") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = server(dir.path(), &[]);
    let answer = word("why");
    let id = run("otel-eval", &[("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://127.0.0.1:{}", s.http)), ("PROMPT", word("p")), ("ANSWER", answer.clone())]).unwrap();
    let t = Instant::now();
    let scores = loop {
        let (status, r) = http(s.http, "GET", &format!("/v1/traces/{id}/scores"), None, "");
        if (status == 200 && !r["scores"].as_array().is_none_or(Vec::is_empty)) || t.elapsed() > Duration::from_secs(30) {
            break r;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let sc = &scores["scores"][0];
    assert_eq!((sc["name"].as_str(), sc["value"].as_f64(), sc["label"].as_str(), sc["comment"].as_str()), (Some("Relevance"), Some(0.75), Some("relevant"), Some(answer.as_str())), "{scores}");
    assert_eq!(sc["authorId"], "magpie.test.eval");
    stop(s);
}

/// ANU-98: the Langfuse SDK as it is, against a server with keys: its `Basic` header with the Magpie key as the
/// secret key, its path, its names. The prompt is found, with the model, the tokens, the user, the session, the
/// tags; the manual observations keep their kinds, cost and the error of the tool.
#[test]
fn the_langfuse_sdk_works_as_it_is() {
    if skipped("the_langfuse_sdk_works_as_it_is") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let keygen = |rights: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(["keygen", "--rights", rights]).output().unwrap();
        (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap().to_owned())
    };
    let (wl, w) = keygen("write");
    let (rl, r) = keygen("read");
    std::fs::write(dir.path().join("keys.jsonl"), format!("{wl}{rl}")).unwrap();
    let s = server(dir.path(), &["--auth", "keys", "--keys-file", dir.path().join("keys.jsonl").to_str().unwrap()]);
    let read = format!("Bearer {r}");
    let lf = |secret: &str| vec![("LANGFUSE_BASE_URL", format!("http://127.0.0.1:{}", s.http)), ("LANGFUSE_PUBLIC_KEY", "magpie".to_string()), ("LANGFUSE_SECRET_KEY", secret.to_string())];

    let (prompt, answer) = (word("lfprompt"), word("lfanswer"));
    let mut env = lf(&w);
    env.extend([("PROMPT", format!("where is parcel {prompt}")), ("ANSWER", format!("parcel {answer} is late"))]);
    let id = run("langfuse-openai", &env).unwrap();
    let hits = find(s.http, Some(&read), &prompt);
    assert_eq!(hits.len(), 1, "{hits:?}");
    let g = &hits[0];
    assert_eq!(g["traceId"], id.as_str());
    assert_eq!((g["kind"].as_str(), g["model"].as_str(), g["inputTokens"].as_u64(), g["outputTokens"].as_u64()), (Some("model_generation"), Some("gpt-4o-mini"), Some(11), Some(7)), "{g}");
    assert_eq!((g["userId"].as_str(), g["sessionId"].as_str()), (Some("user-lf-1"), Some("session-lf-1")), "{g}");
    assert!(g["tags"].as_array().unwrap().contains(&json!("switch-test")), "{g}");
    assert!(g["output"].as_str().unwrap().contains(&format!("parcel {answer} is late")), "{g}");
    assert_eq!(find(s.http, Some(&read), &answer).len(), 1);

    let (prompt, answer) = (word("lfmanual"), word("lfmanualanswer"));
    let mut env = lf(&w);
    env.extend([("PROMPT", format!("refund for {prompt}")), ("ANSWER", format!("refund {answer} approved"))]);
    let id = run("langfuse-manual", &env).unwrap();
    find(s.http, Some(&read), &prompt);
    let spans = trace(s.http, Some(&read), &id);
    let by = |name: &str| spans.iter().find(|x| x["name"] == name).unwrap_or_else(|| panic!("no {name} in {spans:?}")).clone();
    let (agent, gen, tool) = (by("support-agent"), by("llm-call"), by("lookup"));
    assert_eq!(agent["kind"], "agent_run");
    assert!(agent["input"].as_str().unwrap().contains(&prompt) && agent["output"].as_str().unwrap().contains(&answer), "{agent}");
    assert_eq!((gen["kind"].as_str(), gen["model"].as_str(), gen["inputTokens"].as_u64(), gen["outputTokens"].as_u64()), (Some("model_generation"), Some("gpt-4o-mini"), Some(11), Some(7)), "{gen}");
    assert!((gen["cost"].as_f64().unwrap() - 0.0018).abs() < 1e-9, "{gen}");
    assert_eq!((gen["userId"].as_str(), gen["sessionId"].as_str()), (Some("user-lf-2"), Some("session-lf-2")));
    assert_eq!((tool["kind"].as_str(), tool["status"].as_str(), tool["error"].as_str()), (Some("tool_call"), Some("error"), Some("order not found")), "{tool}");
    assert!(gen["tags"].as_array().unwrap().contains(&json!("manual")), "{gen}");

    // A read key as the secret key: the spans are refused (the SDK logs the 403), nothing is stored.
    let lost = word("lfread");
    let mut env = lf(&r);
    env.extend([("PROMPT", lost.clone()), ("ANSWER", "x".into())]);
    run("langfuse-openai", &env);
    std::thread::sleep(Duration::from_secs(2));
    assert!(find(s.http, Some(&read), &lost).is_empty());
    let err = stop(s);
    assert!(!err.contains(&w) && !err.contains(&r), "a key in the server log");
}

/// ANU-98: the Langfuse SDK against a server with no keys (`magpie-server --dir`, the quick start): its path works,
/// its Basic header is not looked at.
#[test]
fn the_langfuse_sdk_works_without_keys() {
    if skipped("the_langfuse_sdk_works_without_keys") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = server(dir.path(), &[]);
    let prompt = word("lfnokey");
    run(
        "langfuse-openai",
        &[("LANGFUSE_BASE_URL", format!("http://127.0.0.1:{}", s.http)), ("LANGFUSE_PUBLIC_KEY", "pk-lf-x".into()), ("LANGFUSE_SECRET_KEY", "sk-lf-x".into()), ("PROMPT", prompt.clone()), ("ANSWER", "y".into())],
    );
    assert_eq!(find(s.http, None, &prompt).len(), 1);
    stop(s);
}

/// ANU-98: the two ways to send to two stores in the SDK of `guides/send-to-two-stores`: the app's TracerProvider
/// with one more OTLP exporter, given to `Langfuse(tracer_provider=...)`; and two OTLP exporters on one
/// TracerProvider. Both stores get the prompt (here two Magpie servers: one in the place of Langfuse or of the first
/// store, one as the second exporter).
#[test]
fn sdks_send_to_two_stores() {
    if skipped("sdks_send_to_two_stores") {
        return;
    }
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (sa, sb) = (server(a.path(), &[]), server(b.path(), &[]));
    let prompt = word("lfboth");
    run(
        "langfuse-both",
        &[
            ("LANGFUSE_BASE_URL", format!("http://127.0.0.1:{}", sa.http)),
            ("LANGFUSE_PUBLIC_KEY", "pk-lf-x".into()),
            ("LANGFUSE_SECRET_KEY", "sk-lf-x".into()),
            ("SECOND_ENDPOINT", format!("http://127.0.0.1:{}/v1/traces", sb.http)),
            ("PROMPT", prompt.clone()),
            ("ANSWER", "y".into()),
        ],
    );
    for (name, s) in [("the Langfuse exporter", &sa), ("the second exporter", &sb)] {
        let hits = find(s.http, None, &prompt);
        assert_eq!(hits.len(), 1, "{name}: {hits:?}");
    }
    // The same with the OpenTelemetry SDK alone: two exporters on one TracerProvider.
    let prompt = word("otelboth");
    run(
        "otel-both",
        &[
            ("OTEL_SEMCONV_STABILITY_OPT_IN", "gen_ai_latest_experimental".into()),
            ("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT", "span_only".into()),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://127.0.0.1:{}", sa.http)),
            ("SECOND_ENDPOINT", format!("http://127.0.0.1:{}/v1/traces", sb.http)),
            ("PROMPT", prompt.clone()),
            ("ANSWER", "y".into()),
        ],
    );
    for (name, s) in [("the first exporter", &sa), ("the second exporter", &sb)] {
        let hits = find(s.http, None, &prompt);
        assert_eq!(hits.len(), 1, "{name}: {hits:?}");
    }
    stop(sa);
    stop(sb);
}
