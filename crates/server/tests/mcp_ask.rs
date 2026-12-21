//! "Ask your traces" through MCP (ANU-99, `src/mcp.rs`, `src/mcp_prompts.rs`, `src/mcp_configure.rs`): the tool
//! `query` on every shared example, the prompts in both eras and each prompt's plan run on planted runs
//! (`scripts/mcp-demo-runs.jsonl`), masked text never shown, `magpie-server mcp configure` in a temp HOME, and
//! `scripts/mcp-demo.sh` (needs bash, curl and jq).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, MaskPolicy, Options, Score, Span, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-mcp-ask-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn examples() -> Value {
    serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap()
}

/// The made-up runs of the demo: one span per line.
fn demo_spans() -> Vec<Span> {
    include_str!("../../../scripts/mcp-demo-runs.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// The first span of the demo runs starts in this hour (`scripts/mcp-demo-runs.jsonl`).
const T0: i64 = 1_779_998_400_000;
const HOUR: i64 = 3_600_000;

async fn post(app: &Router, path: &str, headers: &[(&str, &str)], body: Value) -> (StatusCode, Value) {
    let mut req = Request::builder().method("POST").uri(path).header("content-type", "application/json").header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = resp.status();
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null))
}

/// A 2025 request; the JSON-RPC answer.
async fn rpc(app: &Router, method: &str, params: Value) -> Value {
    let (status, v) = post(app, "/mcp", &[("mcp-protocol-version", "2025-11-25")], json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})).await;
    assert_eq!(status, StatusCode::OK, "{method}: {v}");
    v
}

/// A tool call: Ok(answer) or Err(the text of a tool error).
async fn tool(app: &Router, name: &str, args: &Value) -> Result<Value, String> {
    let v = rpc(app, "tools/call", json!({"name": name, "arguments": args})).await;
    let r = &v["result"];
    assert!(r.is_object(), "{name}: {v}");
    let text = r["content"][0]["text"].as_str().unwrap();
    if r["isError"] == true {
        Err(text.to_owned())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}

fn ids(rows: &Value, key: &str) -> Vec<String> {
    rows.as_array().unwrap_or(&vec![]).iter().map(|r| r[key].as_str().unwrap().to_owned()).collect()
}

/// The parts of a message of the library that the server keeps (the same rule as `tests/examples.rs` `served`).
fn served(want: &str) -> Vec<String> {
    let mut w = want.to_string();
    for (from, to) in [("unknown field `", "an unknown field"), ("unknown variant `", "an unknown name")] {
        while let Some(i) = w.find(from) {
            let end = w[i + from.len()..].find('`').map_or(w.len(), |j| i + from.len() + j + 1);
            w.replace_range(i..end, to);
        }
    }
    if let Some(rest) = w.strip_prefix("invalid type: ") {
        w = format!("a value of the wrong type, expected {}", rest.rsplit_once(", expected ").map_or("", |x| x.1));
    }
    if w.starts_with("invalid value: ") {
        w = "a value that is not allowed".into();
    }
    let reworded = [
        ("invalid query: sort by ", "invalid query: sort by a value that the query does not ask for"),
        ("invalid query: text \"", "invalid query: text has no searchable words"),
        ("cursor is from the list of ", "the cursor is of another list"),
    ];
    if let Some((_, server)) = reworded.iter().find(|(part, _)| w.contains(part)) {
        return vec![server.to_string()];
    }
    let cut = [", got", " got ", "\"", "{", " (this one has"].iter().filter_map(|c| w.find(c)).min().unwrap_or(w.len());
    w.truncate(cut);
    vec![w]
}

/// Takes the previews out of every row of `rows`: the MCP asks for 200 characters when the query does not say.
fn no_previews(rows: &mut Value) {
    for r in rows.as_array_mut().into_iter().flatten() {
        if let Some(o) = r.as_object_mut() {
            o.remove("inputPreview");
            o.remove("outputPreview");
        }
    }
}

/// Every example of `testdata/query-examples.json` whose call is a read query goes through the tool `query` with the
/// example's own JSON, and gets the example's answer (or its error). So every field the engine reads reaches the
/// engine through MCP: the tool passes the query through to the engine's types.
#[tokio::test]
async fn the_query_tool_answers_every_shared_example() {
    let file = examples();
    let dir = temp("examples");
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_mcp().http();
    store.write(serde_json::from_value::<Vec<Span>>(file["spans"].clone()).unwrap()).unwrap();
    store.write_scores(serde_json::from_value::<Vec<Score>>(file["scores"].clone()).unwrap()).unwrap();
    store.commit().unwrap();

    let (mut ran, mut capped) = (0, 0);
    for ex in file["examples"].as_array().unwrap() {
        let (name, call, arg) = (ex["name"].as_str().unwrap(), ex["call"].as_str().unwrap(), &ex["arg"]);
        let query = match call {
            "write" => {
                if let Ok(s) = serde_json::from_value::<Vec<Span>>(arg.clone()) {
                    if store.write(s).is_ok() {
                        store.commit().unwrap();
                    }
                }
                continue;
            }
            "writeScores" => {
                if let Ok(s) = serde_json::from_value::<Vec<Score>>(arg.clone()) {
                    if store.write_scores(s).is_ok() {
                        store.commit().unwrap();
                    }
                }
                continue;
            }
            // Reading one trace or one span is get_trace and get_span (tests/mcp.rs).
            "getTrace" | "traceSpans" | "getSpan" => continue,
            // Comparing two runs is its own tool, diff_traces, with a short answer: its first difference (without the two
            // steps it adds) and its counts are those of the example.
            "diffTraces" => {
                let out = tool(&app, "diff_traces", &arg).await;
                ran += 1;
                if let Some(want) = ex["error"].as_str() {
                    let e = out.expect_err(name);
                    assert!(e.contains(want) || served(want).iter().all(|p| e.contains(p.as_str())), "{name}: {e:?} does not hold {want:?}");
                    continue;
                }
                let mut v = out.unwrap_or_else(|e| panic!("{name}: {e}"));
                if let Some(f) = v["firstDifference"].as_object_mut() {
                    f.remove("stepA");
                    f.remove("stepB");
                }
                assert_eq!((&v["firstDifference"], &v["counts"]), (&ex["answer"]["firstDifference"], &ex["answer"]["counts"]), "{name}");
                continue;
            }
            // Two groups of runs: their own tool too, with the whole answer but what it cost.
            // A contract is its own tool. The answer is the whole report: a verdict is never cut.
            "checkContract" | "verifyContract" => {
                let tool_name = if call == "checkContract" { "check_contract" } else { "verify_contract" };
                let out = tool(&app, tool_name, &arg).await;
                ran += 1;
                match ex["error"].as_str() {
                    Some(want) => {
                        let e = out.expect_err(name);
                        assert!(e.contains(want) || served(want).iter().all(|p| e.contains(p.as_str())), "{name}: {e:?} does not hold {want:?}");
                    }
                    None => assert_eq!(out.unwrap_or_else(|e| panic!("{name}: {e}")), ex["answer"], "{name}"),
                }
                continue;
            }
            "whyTraces" => {
                let out = tool(&app, "why_traces", &arg).await;
                ran += 1;
                match ex["error"].as_str() {
                    Some(want) => {
                        let e = out.expect_err(name);
                        assert!(e.contains(want) || served(want).iter().all(|p| e.contains(p.as_str())), "{name}: {e:?} does not hold {want:?}");
                    }
                    None => assert_eq!(out.unwrap_or_else(|e| panic!("{name}: {e}")), ex["answer"], "{name}"),
                }
                continue;
            }
            "count" => json!({"filter": arg}),
            "getSession" | "getSessionScores" => json!({"sessionId": arg}),
            "getScores" => json!({"traceId": arg}),
            _ => arg.clone(),
        };
        let call = if call == "searchPage" { "search" } else { call };
        let out = tool(&app, "query", &json!({"call": call, "query": query})).await;
        // The limits of MCP (`limit`, `previewChars`) are lower than those of the engine: such an example is refused
        // by them, with an error that names the limit.
        if let Err(e) = &out {
            if e.contains(" must be at most ") {
                capped += 1;
                continue;
            }
        }
        ran += 1;
        if let Some(want) = ex["error"].as_str() {
            let e = out.expect_err(name);
            let ok = e.contains(want) || served(want).iter().all(|p| e.contains(p.as_str())) || (e == "bad arguments: query must be a JSON object" && !query.is_object());
            assert!(ok, "{name}: {e:?} does not hold {want:?} (or {:?})", served(want));
            continue;
        }
        if call == "getSession" && ex["answer"].is_null() {
            assert_eq!(out, Err("no session with this session id".into()), "{name}");
            continue;
        }
        let mut v = out.unwrap_or_else(|e| panic!("{name}: {e}"));
        let previews = !query.get("previewChars").is_none_or(Value::is_null);
        if !previews {
            for key in ["spans", "traces"] {
                if let Some(rows) = v.get_mut(key) {
                    no_previews(rows);
                }
            }
        }
        let got = match ex["call"].as_str().unwrap() {
            "search" => &v["spans"],
            "count" => &v["count"],
            "aggregate" | "aggregateScores" => &v["rows"],
            "getScores" | "getSessionScores" => &v["scores"],
            _ => &v,
        };
        assert_eq!(got, &ex["answer"], "{name}");
    }
    assert!(ran >= 200 && capped == 0, "{ran} examples ran, {capped} over a limit of MCP");
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_query_tool_refuses_what_it_does_not_take_without_quoting_it() {
    let dir = temp("refuse");
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    store.write(demo_spans()).unwrap();
    store.commit().unwrap();
    let app = &Server::new(store.clone(), 1 << 20).with_mcp().http();
    let cases = [
        (json!({"call": "qzxCall"}), "bad arguments: call must be one of search, count, findTraces"),
        (json!({}), "bad arguments: call must be one of"),
        (json!({"call": "count", "qzxField": 1}), "bad arguments: an unknown field: query takes call and query"),
        (json!({"call": "findTraces", "query": "qzx"}), "bad arguments: query must be a JSON object"),
        (json!({"call": "findTraces", "query": {"qzxField": 1}}), "bad arguments: an unknown field"),
        (json!({"call": "search", "query": {"limit": 101}}), "limit must be at most 100"),
        (json!({"call": "aggregateScores", "query": {"score": {"name": "q"}, "limit": 201}}), "limit must be at most 200"),
        (json!({"call": "getSession", "query": {"sessionId": "qzx-none"}}), "no session with this session id"),
        // A write is not a call of this tool.
        (json!({"call": "writeScores", "query": {}}), "bad arguments: call must be one of"),
    ];
    for (args, want) in cases {
        let e = tool(app, "query", &args).await.expect_err(&args.to_string());
        assert!(e.starts_with(want) && !e.contains("qzx"), "{args}: {e}");
    }
    // The answers of the calls that are not in the other tools.
    assert_eq!(tool(app, "query", &json!({"call": "count", "query": {"filter": {"kind": "tool_call", "hasError": true}}})).await.unwrap(), json!({"count": 1}));
    let v = tool(app, "query", &json!({"call": "getSession", "query": {"sessionId": "sess-loop"}})).await.unwrap();
    assert_eq!((ids(&v["traces"], "traceId"), &v["session"]["sessionId"]), (vec!["run-loop".to_string()], &json!("sess-loop")));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The text of a prompt and its plan: (tool, arguments) per step.
async fn plan(app: &Router, name: &str, args: Value) -> (String, Vec<(String, Value)>) {
    let v = rpc(app, "prompts/get", json!({"name": name, "arguments": args})).await;
    let msg = &v["result"]["messages"][0];
    assert_eq!((&msg["role"], &msg["content"]["type"]), (&json!("user"), &json!("text")), "{v}");
    let text = msg["content"]["text"].as_str().unwrap().to_owned();
    let tools = text.lines().filter_map(|l| l.strip_prefix("tool: ")).map(str::to_owned);
    let args = text.lines().filter_map(|l| l.strip_prefix("arguments: ")).map(|a| serde_json::from_str(a).unwrap());
    let steps = tools.zip(args).collect();
    (text, steps)
}

/// Puts values into the `"<...>"` places of an earlier answer: `fill` gives the value of a place by its text.
fn fill(v: &mut Value, f: &dyn Fn(&str) -> Value) {
    match v {
        Value::String(s) if s.starts_with('<') && s.ends_with('>') => *v = f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| fill(x, f)),
        Value::Object(m) => m.values_mut().for_each(|x| fill(x, f)),
        _ => {}
    }
}

/// Step `i` (from 1) of `steps`, its places filled, run.
async fn run_step(app: &Router, steps: &[(String, Value)], i: usize, f: &dyn Fn(&str) -> Value) -> Value {
    let (t, a) = &steps[i - 1];
    let mut a = a.clone();
    fill(&mut a, f);
    tool(app, t, &a).await.unwrap_or_else(|e| panic!("step {i} ({t} {a}): {e}"))
}

fn demo_store(name: &str) -> (Router, PathBuf, Arc<Store>) {
    let dir = temp(name);
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    store.write(demo_spans()).unwrap();
    store.commit().unwrap();
    (Server::new(store.clone(), 1 << 20).with_mcp().http(), dir, store)
}

#[tokio::test]
async fn prompts_are_listed_and_got_in_both_eras() {
    let (app, dir, store) = demo_store("prompts");
    let app = &app;
    let v = rpc(app, "prompts/list", json!({})).await;
    let names: Vec<&str> = v["result"]["prompts"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["why_did_this_run_fail", "find_silent_failures", "cost_spikes"]);
    for p in v["result"]["prompts"].as_array().unwrap() {
        assert!(p["description"].as_str().unwrap().len() > 50 && p["arguments"].is_array(), "{p}");
        assert!(p["arguments"].as_array().unwrap().iter().all(|a| a["required"] == false), "{p}");
    }
    // Errors: -32602 with a message that does not quote the request.
    for params in [json!({"name": "qzx_prompt"}), json!({"name": "cost_spikes", "arguments": {"from": "qzx"}}), json!({"name": "cost_spikes", "arguments": {"qzx": "1"}}), json!({"name": "cost_spikes", "arguments": [1]})] {
        let v = rpc(app, "prompts/get", params.clone()).await;
        assert_eq!(v["error"]["code"], -32602, "{params}: {v}");
        assert!(!v.to_string().contains("qzx"), "{v}");
    }

    // 2026-07-28: Mcp-Name must be the prompt's name; the list is cacheable.
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}});
    let modern = |method: &'static str, name: Option<&'static str>| {
        let mut h = vec![("mcp-protocol-version", "2026-07-28"), ("mcp-method", method)];
        if let Some(n) = name {
            h.push(("mcp-name", n));
        }
        h
    };
    let body = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let (s, v) = post(app, "/mcp", &modern("prompts/list", None), body("prompts/list", json!({"_meta": meta}))).await;
    assert_eq!((s, &v["result"]["resultType"], &v["result"]["ttlMs"], &v["result"]["cacheScope"]), (StatusCode::OK, &json!("complete"), &json!(3_600_000), &json!("private")), "{v}");
    let get = body("prompts/get", json!({"_meta": meta, "name": "cost_spikes"}));
    let (s, v) = post(app, "/mcp", &modern("prompts/get", Some("cost_spikes")), get.clone()).await;
    assert_eq!((s, &v["result"]["resultType"]), (StatusCode::OK, &json!("complete")), "{v}");
    assert!(v["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("tool: query"));
    for h in [modern("prompts/get", None), modern("prompts/get", Some("find_silent_failures"))] {
        let (s, v) = post(app, "/mcp", &h, get.clone()).await;
        assert_eq!((s, &v["error"]["code"]), (StatusCode::BAD_REQUEST, &json!(-32020)), "{h:?}: {v}");
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn why_did_this_run_fail_finds_the_failed_step() {
    let (app, dir, store) = demo_store("why");
    let app = &app;
    let (text, steps) = plan(app, "why_did_this_run_fail", json!({})).await;
    assert_eq!(steps.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["query", "get_trace", "query", "get_span", "get_span", "query", "diff_traces"], "{text}");
    let found = run_step(app, &steps, 1, &|_| unreachable!()).await;
    assert_eq!(ids(&found["traces"], "traceId"), ["run-failed"]);
    let trace = |_: &str| json!("run-failed");
    let v = run_step(app, &steps, 2, &trace).await;
    assert_eq!((&v["count"], ids(&v["spans"], "spanId")), (&json!(4), vec!["root".to_string(), "s01".into(), "s02".into(), "s03".into()]));
    let v = run_step(app, &steps, 3, &trace).await;
    assert_eq!(ids(&v["spans"], "spanId"), ["s02"]);
    let span = |id: &'static str| move |p: &str| if p == "<traceId>" { json!("run-failed") } else { json!(id) };
    let v = run_step(app, &steps, 4, &span("s02")).await;
    assert_eq!((&v["name"], v["error"].as_str().unwrap().starts_with("timeout after 30 s")), (&json!("cancel_order"), true));
    let v = run_step(app, &steps, 5, &span("s01")).await;
    assert!(v["output"].as_str().unwrap().contains("cancel_order"), "{v}");
    // A run of the same agent that worked, and the diff of the two (ANU-110): the first difference is the tool.
    let v = run_step(app, &steps, 6, &|_| json!("support-agent")).await;
    assert_eq!(ids(&v["traces"], "traceId"), ["run-ok-12"]);
    let v = run_step(app, &steps, 7, &|p| if p == "<traceId of the run that worked>" { json!("run-ok-12") } else { json!("run-failed") }).await;
    let f = &v["firstDifference"];
    assert_eq!((&f["change"], &f["stepA"]["name"], &f["stepB"]["name"], &f["stepB"]["hasError"]), (&json!("changed"), &json!("lookup_order"), &json!("cancel_order"), &json!(true)), "{v}");

    // `about` narrows the search; a traceId skips it.
    let (_, steps) = plan(app, "why_did_this_run_fail", json!({"about": "cancel order"})).await;
    assert_eq!(ids(&run_step(app, &steps, 1, &|_| unreachable!()).await["traces"], "traceId"), ["run-failed"]);
    let (_, steps) = plan(app, "why_did_this_run_fail", json!({"about": "refund"})).await;
    assert_eq!(run_step(app, &steps, 1, &|_| unreachable!()).await["count"], 0);
    let (_, steps) = plan(app, "why_did_this_run_fail", json!({"traceId": "run-failed"})).await;
    assert_eq!((steps.len(), steps[0].0.as_str(), &steps[0].1["traceId"]), (6, "get_trace", &json!("run-failed")));
    assert_eq!(steps[5].1, json!({"a": "<traceId of the run that worked>", "b": "run-failed"}));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn find_silent_failures_finds_each_planted_run_and_no_other() {
    let (app, dir, store) = demo_store("silent");
    let app = &app;
    let (text, steps) = plan(app, "find_silent_failures", json!({})).await;
    assert_eq!(steps.len(), 8, "{text}");
    let none = |_: &str| -> Value { unreachable!() };
    // 1, 2: the tool error that the agent swallowed (the failed run is not silent: it is left out).
    assert_eq!(ids(&run_step(app, &steps, 1, &none).await["traces"], "traceId"), ["run-swallowed"]);
    let v = run_step(app, &steps, 2, &|_| json!("run-swallowed")).await;
    assert_eq!(ids(&v["spans"], "spanId"), ["s02"]);
    assert!(v["spans"][0]["outputPreview"].as_str().unwrap().contains("permission denied"));
    // 3: the empty answer; 4: no run that gave up (the run that says sorry failed).
    assert_eq!(ids(&run_step(app, &steps, 3, &none).await["traces"], "traceId"), ["run-empty"]);
    assert_eq!(run_step(app, &steps, 4, &none).await["count"], 0);
    // 5 to 7: the loop.
    let v = run_step(app, &steps, 5, &none).await;
    assert_eq!((&v["rows"][0]["key"], &v["rows"][0]["count"], &v["rows"][1]["count"]), (&json!("run-loop"), &json!(12), &json!(1)));
    let v = run_step(app, &steps, 6, &|_| json!("run-loop")).await;
    assert_eq!(v["rows"][0], json!({"key": "search_docs", "count": 12, "sums": []}));
    let place = |p: &str| if p == "<tool name>" { json!("search_docs") } else { json!("run-loop") };
    let v = run_step(app, &steps, 7, &place).await;
    assert_eq!(v["spans"].as_array().unwrap().len(), 12);
    assert_eq!(run_step(app, &steps, 8, &|_| json!("run-loop")).await["count"], 15);

    // `from` (after the swallowed error, before the loop) is in every search.
    let (_, steps) = plan(app, "find_silent_failures", json!({"from": (T0 + 3 * HOUR).to_string()})).await;
    assert_eq!(run_step(app, &steps, 1, &none).await["count"], 0);
    assert_eq!(run_step(app, &steps, 3, &none).await["count"], 0);
    assert_eq!(run_step(app, &steps, 5, &none).await["rows"][0]["key"], "run-loop");
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn cost_spikes_finds_the_hour_the_model_the_user_and_the_run() {
    let (app, dir, store) = demo_store("cost");
    let app = &app;
    let (text, steps) = plan(app, "cost_spikes", json!({})).await;
    assert_eq!(steps.len(), 6, "{text}");
    let none = |_: &str| -> Value { unreachable!() };
    let top = run_step(app, &steps, 1, &none).await;
    let key = top["rows"][0]["key"].as_i64().unwrap();
    assert_eq!(key, T0 + 3 * HOUR, "{top}");
    // 7.5 dollars of the spike run and 2 ordinary runs of 0.0035.
    assert_eq!(top["rows"][0]["sums"][0], 7_500_000_000u64 + 2 * 3_500_000);
    let low = run_step(app, &steps, 2, &none).await;
    assert!(low["rows"][0]["sums"][0].as_u64().unwrap() < 20_000_000, "{low}");
    let window = move |p: &str| if p.starts_with("<that key") { json!(key + HOUR) } else { json!(key) };
    assert_eq!(run_step(app, &steps, 3, &window).await["rows"][0]["key"], "gpt-large");
    assert_eq!(run_step(app, &steps, 4, &window).await["rows"][0]["key"], "u-whale");
    assert_eq!(run_step(app, &steps, 5, &window).await["rows"][0]["key"], "run-spike");
    assert_eq!(run_step(app, &steps, 6, &|_| json!("run-spike")).await["count"], 4);
    // Another bucket width is in steps 1 and 2 and in the window.
    let (text, _) = plan(app, "cost_spikes", json!({"bucketMs": "86400000"})).await;
    assert!(text.contains("\"bucketMs\":86400000") && text.contains("<that key + 86400000>"), "{text}");
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Masking runs in the store before anything is kept (D77): every MCP answer is made from the stored, masked text.
/// No tool, query or prompt step shows a secret that was in a span or a score.
#[tokio::test]
async fn no_mcp_answer_shows_text_that_was_masked() {
    const MAIL: &str = "qzxjvwqz.owner@example.com";
    const ORDER: &str = "ORD-20261201";
    let dir = temp("mask");
    let policy: MaskPolicy = serde_json::from_value(json!({"rules": [{"builtin": "email"}, {"name": "order", "pattern": "ORD-[0-9]{8}"}]})).unwrap();
    let store = Arc::new(Store::open(dir.join("store"), Options { mask: Some(policy), ..opts() }).unwrap());
    let span = |id: &str, parent: Option<&str>, kind: &str| {
        json!({"traceId": "m1", "spanId": id, "parentSpanId": parent, "kind": kind, "name": "lookup", "sessionId": "ms1", "startedAt": 1000, "endedAt": 2000,
            "input": format!("contact {MAIL} about {ORDER}"), "output": format!("mailed {MAIL}"), "error": format!("no order {ORDER}"), "status": "error",
            "attributes": {"customer": {"email": MAIL}}, "events": [{"name": "note", "attributes": {"text": ORDER}}]})
    };
    let spans = json!([span("r", None, "agent_run"), span("t", Some("r"), "tool_call")]);
    store.write(serde_json::from_value::<Vec<Span>>(spans).unwrap()).unwrap();
    store.write_scores(serde_json::from_value::<Vec<Score>>(json!([{"traceId": "m1", "name": "q", "value": 1.0, "comment": format!("asked by {MAIL}"), "at": 3000}])).unwrap()).unwrap();
    store.commit().unwrap();
    let app = &Server::new(store.clone(), 1 << 20).with_mcp().http();

    let calls = [
        ("search_spans", json!({"filter": {"text": {"words": "contact"}}, "previewChars": 1000})),
        ("find_traces", json!({"previewChars": 1000})),
        ("get_trace", json!({"traceId": "m1", "textChars": 5000})),
        ("get_span", json!({"traceId": "m1", "spanId": "t"})),
        ("find_sessions", json!({})),
        ("query", json!({"call": "getSession", "query": {"sessionId": "ms1"}})),
        ("query", json!({"call": "getScores", "query": {"traceId": "m1"}})),
        ("query", json!({"call": "getSessionScores", "query": {"sessionId": "ms1"}})),
        ("query", json!({"call": "search", "query": {"filter": {"errorText": {"words": "order"}}, "previewChars": 1000}})),
        ("query", json!({"call": "aggregate", "query": {"groupBy": {"attribute": "customer.email"}}})),
    ];
    let mut seen = 0;
    for (name, args) in calls {
        let v = tool(app, name, &args).await.unwrap_or_else(|e| panic!("{name} {args}: {e}"));
        let text = v.to_string();
        assert!(!text.contains("qzxjvwqz") && !text.contains("ORD-2026"), "{name} {args}: {text}");
        seen += text.contains("contact") as usize + text.contains("asked by") as usize;
    }
    assert!(seen >= 5, "the answers did not hold the masked texts at all: {seen}");
    // A search for the secret finds nothing: it is not in the index either.
    for text in [json!({"contains": "qzxjvwqz"}), json!({"phrase": ORDER})] {
        assert_eq!(tool(app, "query", &json!({"call": "count", "query": {"filter": {"text": text}}})).await.unwrap(), json!({"count": 0}));
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// `magpie-server mcp configure` with `args`, in the home folder `home` (and the agents' own variables as given).
/// Its outputs go to files: a pipe of a child can be held by a child of another test thread (docs/agents/lessons.md).
fn configure(dir: &Path, home: &Path, args: &[&str], vars: &[(&str, &Path)]) -> (i32, String, String) {
    let (out, err) = (dir.join("configure.out"), dir.join("configure.err"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["mcp", "configure"]).args(args).env("HOME", home).env_remove("CLAUDE_CONFIG_DIR").env_remove("CODEX_HOME");
    for (k, v) in vars {
        cmd.env(k, v);
    }
    let status = cmd.stdout(std::fs::File::create(&out).unwrap()).stderr(std::fs::File::create(&err).unwrap()).status().unwrap();
    (status.code().unwrap_or(-1), std::fs::read_to_string(out).unwrap(), std::fs::read_to_string(err).unwrap())
}

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn mcp_configure_writes_each_agents_config_file() {
    let dir = temp("configure");
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), "model = \"gpt-5\"\n\n[mcp_servers.other]\nurl = \"http://other/mcp\"\n").unwrap();
    std::fs::write(home.join(".claude.json"), r#"{"numStartups": 2, "mcpServers": {"other": {"type": "stdio", "command": "x"}}}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.join(".claude.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    // All agents: Claude Code and Codex are there, Cursor is not (no ~/.cursor): skipped, no folder made.
    let (code, out, err) = configure(&dir, &home, &["--key-env", "MAGPIE_READ_KEY"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("Cursor: skipped") && out.contains("Set MAGPIE_READ_KEY"), "{out}");
    assert!(!home.join(".cursor").exists());
    let claude = read_json(&home.join(".claude.json"));
    assert_eq!(claude["numStartups"], 2);
    assert_eq!(claude["mcpServers"]["other"], json!({"type": "stdio", "command": "x"}));
    assert_eq!(claude["mcpServers"]["magpie"], json!({"type": "http", "url": "http://127.0.0.1:4318/mcp", "headers": {"Authorization": "Bearer ${MAGPIE_READ_KEY}"}}));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(home.join(".claude.json")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert_eq!(codex, "model = \"gpt-5\"\n\n[mcp_servers.other]\nurl = \"http://other/mcp\"\n\n[mcp_servers.magpie]\nurl = \"http://127.0.0.1:4318/mcp\"\nbearer_token_env_var = \"MAGPIE_READ_KEY\"\n");

    // Again: nothing changes.
    let (code, out, _) = configure(&dir, &home, &["--key-env", "MAGPIE_READ_KEY"], &[]);
    assert_eq!(code, 0);
    assert!(out.contains("already has this MCP server"), "{out}");
    assert_eq!(std::fs::read_to_string(home.join(".codex/config.toml")).unwrap(), codex);

    // Cursor by name: the file is made. Another URL and a tenant replace the old entry of Codex.
    let (code, out, err) = configure(&dir, &home, &["--client", "cursor", "--tenant", "acme", "--key-env", "MAGPIE_READ_KEY"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(read_json(&home.join(".cursor/mcp.json")), json!({"mcpServers": {"magpie": {"url": "http://127.0.0.1:4318/mcp", "headers": {"Authorization": "Bearer ${env:MAGPIE_READ_KEY}", "x-magpie-tenant": "acme"}}}}));
    let (code, _, _) = configure(&dir, &home, &["--client", "codex", "--url", "https://magpie.example:8443", "--tenant", "acme"], &[]);
    assert_eq!(code, 0);
    let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(codex.ends_with("[mcp_servers.magpie]\nurl = \"https://magpie.example:8443/mcp\"\nhttp_headers = { \"x-magpie-tenant\" = \"acme\" }\n") && codex.matches("mcp_servers.magpie").count() == 1, "{codex}");

    // --print writes nothing; a key is never taken; a file that is not JSON is not changed.
    let before = std::fs::read_to_string(home.join(".claude.json")).unwrap();
    let (code, out, _) = configure(&dir, &home, &["--print", "--key-env", "K"], &[]);
    assert_eq!(code, 0);
    assert!(out.contains("# Claude Code") && out.contains("bearer_token_env_var = \"K\"") && out.contains("${env:K}"), "{out}");
    assert_eq!(std::fs::read_to_string(home.join(".claude.json")).unwrap(), before);
    let (code, _, err) = configure(&dir, &home, &["--key", "secret-value"], &[]);
    assert!(code == 2 && err.contains("--key-env") && !err.contains("secret-value"), "{err}");
    std::fs::write(home.join(".cursor/mcp.json"), "{not json").unwrap();
    let (code, _, err) = configure(&dir, &home, &["--client", "cursor"], &[]);
    assert!(code == 1 && err.contains("was not changed: it is not valid JSON"), "{err}");
    assert_eq!(std::fs::read_to_string(home.join(".cursor/mcp.json")).unwrap(), "{not json");

    // CLAUDE_CONFIG_DIR and CODEX_HOME move the files of those agents.
    let (claude_dir, codex_dir) = (dir.join("claude-config"), dir.join("codex-home"));
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::create_dir_all(&codex_dir).unwrap();
    let (code, out, err) = configure(&dir, &home, &["--name", "traces"], &[("CLAUDE_CONFIG_DIR", &claude_dir), ("CODEX_HOME", &codex_dir)]);
    assert_eq!(code, 1, "{out}{err}"); // Cursor's file of the home is not JSON
    assert_eq!(read_json(&claude_dir.join(".claude.json"))["mcpServers"]["traces"]["type"], "http");
    assert!(std::fs::read_to_string(codex_dir.join("config.toml")).unwrap().starts_with("[mcp_servers.traces]\n"));

    // A server with the MCP browser login (ANU-116): no --key-env, so the entries have no header, and the answer says
    // how the agent logs in.
    let home = dir.join("home-login");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".claude.json"), "{}").unwrap();
    let (code, out, err) = configure(&dir, &home, &["--url", "https://magpie.example.com"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("log in from the browser") && out.contains("codex mcp login"), "{out}");
    assert_eq!(read_json(&home.join(".claude.json"))["mcpServers"]["magpie"], json!({"type": "http", "url": "https://magpie.example.com/mcp"}));
    assert_eq!(std::fs::read_to_string(home.join(".codex/config.toml")).unwrap(), "[mcp_servers.magpie]\nurl = \"https://magpie.example.com/mcp\"\n");
    std::fs::remove_dir_all(dir).unwrap();
}

/// `scripts/mcp-demo.sh` against the built binary: the searches find the 4 bad runs of 17, and only those are read.
#[test]
fn the_mcp_demo_finds_the_bad_runs_and_reads_only_those() {
    for tool in ["bash", "curl", "jq"] {
        let found = Command::new("sh").args(["-c", &format!("command -v {tool}")]).status().unwrap().success();
        assert!(found, "this test needs {tool}");
    }
    let dir = temp("demo");
    let (out, err) = (dir.join("demo.out"), dir.join("demo.err"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/mcp-demo.sh");
    let status = Command::new("bash")
        .arg(script)
        .arg("--no-build")
        .env("MAGPIE_BIN", env!("CARGO_BIN_EXE_magpie-server"))
        .env("TMPDIR", &dir)
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .status()
        .unwrap();
    let (out, err) = (std::fs::read_to_string(out).unwrap(), std::fs::read_to_string(err).unwrap());
    assert!(status.success(), "{out}\n{err}");
    for line in [
        "tools: find_traces, search_spans, get_trace, get_span, diff_traces, why_traces, check_contract, verify_contract, find_sessions, aggregate, query",
        "prompts: why_did_this_run_fail, find_silent_failures, cost_spikes",
        "runs in the store: 17",
        "swallowed tool errors (step 1): run-swallowed",
        "empty answers (step 3): run-empty",
        "loops (step 5): run-loop",
        "run-loop: 15 steps; tool calls: search_docs x12;",
        "run-failed: the first failed step is s02 (tool_call cancel_order): timeout after 30 s",
        "read 4 of 17 runs",
    ] {
        assert!(out.contains(line), "missing {line:?} in:\n{out}\n{err}");
    }
    // The script deleted its temp store and stopped its server.
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("magpie-mcp-demo.")).collect();
    assert!(left.is_empty(), "{left:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A config file kept in a dotfiles folder is a symlink: the file it points to gets the server, and the link stays
/// (review of ANU-99: the rename put a plain file where the link was, and the dotfiles copy did not change). The end
/// text says how each configured agent uses the prompts (Codex shows no MCP prompts).
#[cfg(unix)]
#[test]
fn mcp_configure_writes_through_a_symlink() {
    let dir = temp("configure-link");
    let (home, dots) = (dir.join("home"), dir.join("dotfiles"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(&dots).unwrap();
    std::fs::write(dots.join("codex.toml"), "model = \"gpt-5\"\n").unwrap();
    std::os::unix::fs::symlink(dots.join("codex.toml"), home.join(".codex/config.toml")).unwrap();

    let (code, out, err) = configure(&dir, &home, &["--client", "codex"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(std::fs::symlink_metadata(home.join(".codex/config.toml")).unwrap().file_type().is_symlink(), "the link was replaced");
    let text = std::fs::read_to_string(dots.join("codex.toml")).unwrap();
    assert!(text.starts_with("model = \"gpt-5\"\n") && text.contains("[mcp_servers.magpie]"), "{text}");
    assert!(out.contains("Codex: it shows no MCP prompts") && !out.contains("Claude Code:"), "{out}");

    // A link to a file that is not there: refused, nothing written, the link stays.
    std::fs::remove_file(dots.join("codex.toml")).unwrap();
    let (code, out, err) = configure(&dir, &home, &["--client", "codex"], &[]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(std::fs::symlink_metadata(home.join(".codex/config.toml")).unwrap().file_type().is_symlink());
    assert!(!dots.join("codex.toml").exists());

    // Claude Code: the prompts are slash commands.
    std::fs::write(home.join(".claude.json"), "{}").unwrap();
    let (code, out, err) = configure(&dir, &home, &["--client", "claude-code"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("/mcp__magpie__find_silent_failures"), "{out}");
    std::fs::remove_dir_all(dir).unwrap();
}
