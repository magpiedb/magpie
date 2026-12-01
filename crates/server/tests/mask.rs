//! Masking at ingest through the server (ANU-46, D77): the real binary with `--mask`, OTLP in, then the JSON API
//! cannot find the secret; the counts route; `mask-test`; `import --mask`; a wrong policy stops the start.
//! The rules and the "no file holds it" proof are in the core (`crates/core/src/mask.rs`, `tests/mask.rs`).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use magpiedb::{Durability, ExportQuery, Filter, Options, ScoreExportQuery, Store, Text};
use serde_json::{json, Value};

const POLICY: &str = r#"{
  "rules": [
    {"builtin": "email"},
    {"builtin": "secret"},
    {"builtin": "credit_card", "replace": "<card>"},
    {"name": "order", "pattern": "ORD-[0-9]{8}"}
  ],
  "dropAttributes": ["customer.address"]
}"#;

/// The secrets of these tests. Made up: the card number is a public test number.
const MAIL: &str = "qzxjvwqz.owner@example.com";
const KEY: &str = "sk-qzvwxjqzvwxj0123456789abcdef";
const CARD: &str = "4111 1111 1111 1111";
const ORDER: &str = "ORD-20261201";
const STREET: &str = "12 Qzxjvw Lane";
/// A part of each secret that no other text of the tests holds.
const PARTS: [&str; 6] = ["qzxjvwqz", "qzvwxjqzvwxj", "4111 1111", "1111 1111 1111", "ORD-2026", "Qzxjvw"];

fn work(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-mask-server-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn policy_file(work: &Path) -> String {
    let p = work.join("mask.json");
    std::fs::write(&p, POLICY).unwrap();
    p.to_string_lossy().into_owned()
}

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").expect("a free port").local_addr().expect("address").port()
}

/// One HTTP/1.1 request on a new connection: the status and the body as text.
fn http(port: u16, method: &str, path: &str, body: Option<&Value>) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(s, "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let code = raw.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((code, raw.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_owned())))
}

struct Srv {
    child: Child,
    port: u16,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Srv {
    fn start(dir: &Path, args: &[&str]) -> Srv {
        let (port, grpc) = (free_port(), free_port());
        let child = server()
            .args(["--dir", dir.to_str().unwrap(), "--durability", "os"])
            .args(["--http-addr", &format!("127.0.0.1:{port}"), "--grpc-addr", &format!("127.0.0.1:{grpc}")])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut srv = Srv { child, port };
        let end = Instant::now() + Duration::from_secs(60);
        while !http(port, "GET", "/healthz", None).is_ok_and(|r| r.0 == 200) {
            assert!(srv.child.try_wait().unwrap().is_none(), "the server ended");
            assert!(Instant::now() < end, "the server did not start in 60 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        srv
    }

    /// The body as JSON; the status must be 200.
    fn json(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (code, text) = http(self.port, method, path, body.as_ref()).unwrap();
        assert_eq!(code, 200, "{method} {path}: {text}");
        // A chunked answer has its lengths between the JSON: take the outer object.
        let (from, to) = (text.find('{').unwrap_or(0), text.rfind('}').map_or(text.len(), |i| i + 1));
        serde_json::from_str(&text[from..to]).unwrap_or_else(|e| panic!("{method} {path}: {e}: {text}"))
    }

    /// SIGINT: the server commits and closes its store. Returns what it wrote to stderr.
    fn stop(mut self) -> String {
        assert!(Command::new("kill").args(["-INT", &self.child.id().to_string()]).status().unwrap().success());
        let mut err = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        assert!(self.child.wait().unwrap().success(), "{err}");
        err
    }
}

fn attr(key: &str, value: &str) -> Value {
    json!({"key": key, "value": {"stringValue": value}})
}

/// An OTLP/JSON export: an agent span and a model call, with a secret in the prompt, the answer, a tool argument,
/// an exception event, a plain attribute and an attribute under the dropped path.
fn otlp() -> Value {
    let messages = |role: &str, text: &str| json!([{"role": role, "parts": [{"type": "text", "content": text}]}]).to_string();
    let t0 = 1_764_000_000_000_000_000u64;
    json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", "support-bot")]},
        "scopeSpans": [{"spans": [
            {
                "traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174", "name": "invoke_agent support", "kind": 1,
                "startTimeUnixNano": t0.to_string(), "endTimeUnixNano": (t0 + 900_000_000).to_string(),
                "attributes": [
                    attr("gen_ai.operation.name", "invoke_agent"),
                    attr("gen_ai.conversation.id", "conv-1"),
                    attr("customer.address.street", STREET),
                    attr("customer.tier", "gold"),
                    attr("customer.contact", MAIL),
                ],
                "events": [{"timeUnixNano": (t0 + 5).to_string(), "name": "exception", "attributes": [attr("exception.type", "AuthError"), attr("exception.message", &format!("key {KEY} was refused"))]}],
                "status": {"code": 2}
            },
            {
                "traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b175", "parentSpanId": "eee19b7ec3c1b174", "name": "chat gpt-4o", "kind": 3,
                "startTimeUnixNano": (t0 + 1_000_000).to_string(), "endTimeUnixNano": (t0 + 800_000_000).to_string(),
                "attributes": [
                    attr("gen_ai.operation.name", "chat"),
                    attr("gen_ai.request.model", "gpt-4o"),
                    attr("gen_ai.input.messages", &messages("user", &format!("My card is {CARD}.\nMail me at {MAIL} about {ORDER}"))),
                    attr("gen_ai.output.messages", &messages("assistant", &format!("I wrote to {MAIL}. Never share {KEY}."))),
                ]
            }
        ]}]
    }]})
}

fn count(srv: &Srv, filter: Value) -> u64 {
    srv.json("POST", "/v1/count", Some(json!({"filter": filter})))["count"].as_u64().unwrap()
}

#[test]
fn otlp_in_with_a_mask_then_the_api_cannot_find_the_secret() {
    let work = work("otlp");
    let (dir, policy) = (work.join("store"), policy_file(&work));
    let srv = Srv::start(&dir, &["--mask", &policy]);
    assert_eq!(srv.json("GET", "/v1/mask", None), json!({"enabled": true, "droppedAttributes": 0, "rules": [
        {"name": "email", "masked": 0}, {"name": "secret", "masked": 0}, {"name": "credit_card", "masked": 0}, {"name": "order", "masked": 0}]}));
    let (code, body) = http(srv.port, "POST", "/v1/traces", Some(&otlp())).unwrap();
    assert_eq!(code, 200, "{body}");
    let score = json!({"scores": [{"traceId": "5b8efff798038103d269b633813fc60c", "name": "quality", "value": 1, "comment": format!("the user gave {MAIL}")}]});
    assert_eq!(srv.json("POST", "/v1/scores", Some(score))["written"], 1);
    // The commit timer (0.5 s) makes the spans searchable.
    let end = Instant::now() + Duration::from_secs(30);
    while count(&srv, json!({})) < 2 {
        assert!(Instant::now() < end, "the spans did not become searchable");
        std::thread::sleep(Duration::from_millis(50));
    }
    // No search finds a secret: words, a phrase, inside a word, the start of a word, the error text, an attribute.
    for part in PARTS {
        for how in ["words", "phrase", "contains", "prefix"] {
            assert_eq!(count(&srv, json!({"text": {how: part}})), 0, "{how} {part:?}");
            assert_eq!(count(&srv, json!({"errorText": {how: part}})), 0, "errorText {how} {part:?}");
        }
    }
    assert_eq!(count(&srv, json!({"attributes": {"customer.contact": MAIL}})), 0);
    assert_eq!(count(&srv, json!({"attributes": {"customer.address.street": STREET}})), 0);
    // The replacement texts are found, and what no rule matches is as it was sent.
    assert_eq!(count(&srv, json!({"text": {"words": "EMAIL"}})), 1);
    assert_eq!(count(&srv, json!({"text": {"phrase": "never share SECRET"}})), 1);
    assert_eq!(count(&srv, json!({"text": {"phrase": "my card is card"}})), 1);
    assert_eq!(count(&srv, json!({"errorText": {"words": "SECRET refused"}})), 1);
    assert_eq!(count(&srv, json!({"attributes": {"customer.contact": "[EMAIL]"}})), 1);
    assert_eq!(count(&srv, json!({"attributes": {"customer.tier": "gold"}})), 1);
    // No read returns a secret: the trace, its light list, one span, the lists with previews, the exports, the scores.
    let id = "5b8efff798038103d269b633813fc60c";
    let mut all = String::new();
    for (method, path, body) in [
        ("GET", format!("/v1/traces/{id}"), None),
        ("GET", format!("/v1/traces/{id}/spans"), None),
        ("GET", format!("/v1/traces/{id}/spans/eee19b7ec3c1b174"), None),
        ("GET", format!("/v1/traces/{id}/spans/eee19b7ec3c1b175"), None),
        ("GET", format!("/v1/traces/{id}/scores"), None),
        ("POST", "/v1/traces/find".into(), Some(json!({"previewChars": 400}))),
        ("POST", "/v1/sessions/find".into(), Some(json!({}))),
        ("GET", "/v1/sessions/conv-1".into(), None),
        ("POST", "/v1/search".into(), Some(json!({"previewChars": 400}))),
        ("POST", "/v1/export".into(), Some(json!({}))),
        ("POST", "/v1/export/scores".into(), Some(json!({}))),
    ] {
        let (code, text) = http(srv.port, method, &path, body.as_ref()).unwrap();
        assert_eq!(code, 200, "{method} {path}: {text}");
        all.push_str(&text);
    }
    for part in PARTS {
        assert!(!all.contains(part), "a read returns {part:?}");
    }
    for want in [
        r"user: My card is <card>.\nMail me at [EMAIL] about [ORDER]",
        "I wrote to [EMAIL]. Never share [SECRET].",
        "AuthError: key [SECRET] was refused",
        r#""exception.message":"key [SECRET] was refused""#,
        r#""comment":"the user gave [EMAIL]""#,
        r#""customer.contact":"[EMAIL]""#,
        r#""customer.tier":"gold""#,
    ] {
        assert!(all.contains(want), "the reads do not hold {want}: {all}");
    }
    assert!(!all.contains("address"), "the dropped attribute path is gone");
    // The counts: 4 addresses (prompt, answer, attribute, score comment), 3 keys (answer, error text, event), 1
    // card, 1 order number, 1 dropped attribute value.
    assert_eq!(srv.json("GET", "/v1/mask", None), json!({"enabled": true, "droppedAttributes": 1, "rules": [
        {"name": "email", "masked": 4}, {"name": "secret", "masked": 3}, {"name": "credit_card", "masked": 1}, {"name": "order", "masked": 1}]}));
    let err = srv.stop();
    assert!(err.contains("mask policy: 4 rules, 1 dropped attribute paths"), "{err}");
    for part in PARTS {
        assert!(!err.contains(part), "the server's output holds {part:?}");
    }
    // The same store with no policy: what is on disk is masked. And the counts start again with each open.
    let srv = Srv::start(&dir, &[]);
    assert_eq!(count(&srv, json!({})), 2);
    for part in PARTS {
        assert_eq!(count(&srv, json!({"text": {"contains": part}})), 0, "{part:?}");
    }
    assert_eq!(srv.json("GET", "/v1/mask", None), json!({"enabled": false, "droppedAttributes": 0, "rules": []}));
    srv.stop();
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn a_wrong_policy_stops_the_start() {
    let work = work("wrong");
    let run = |policy: &str, args: &[&str]| {
        let file = work.join("bad.json");
        std::fs::write(&file, policy).unwrap();
        let out = server().args(args).args(["--mask", file.to_str().unwrap()]).stdin(Stdio::null()).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (store, tenants) = (work.join("store"), work.join("tenants"));
    let keys = work.join("keys.jsonl");
    std::fs::write(&keys, "").unwrap();
    let serve: Vec<&str> = vec!["--dir", store.to_str().unwrap(), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"];
    // With tenants a store opens only at a request: the policy is still checked at the start.
    let serve_tenants: Vec<&str> = vec!["--tenants-dir", tenants.to_str().unwrap(), "--auth", "keys", "--keys-file", keys.to_str().unwrap(), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"];
    let import: Vec<&str> = vec!["import", "--dir", store.to_str().unwrap(), "--format", "magpie", "-"];
    for (policy, why) in [
        (r#"{"rules": [{"builtin": "names_of_people"}]}"#, "no built-in rule \"names_of_people\": the built-in rules are email, credit_card, ipv4, phone, secret"),
        (r#"{"rules": [{"name": "x", "pattern": "(unclosed"}]}"#, "rule 1 (\"x\"): pattern"),
        (r#"{"rules": [{"builtin": "email", "replace": ""}]}"#, "replace must not be empty"),
        (r#"{"rules": [{"builtin": "email", "action": "hash"}]}"#, "unknown field `action`"),
        (r#"{"rules": ["email"]}"#, "mask policy"),
        ("not json", "mask policy"),
    ] {
        for (what, args, code) in [("serve", &serve, 1), ("serve tenants", &serve_tenants, 1), ("import", &import, 1), ("mask-test", &vec!["mask-test"], 2)] {
            let (status, err) = run(policy, args);
            assert_eq!(status, Some(code), "{what} with {policy}: {err}");
            assert!(err.contains("mask policy") && err.contains(why), "{what} with {policy}: {err}");
        }
    }
    assert!(!store.exists(), "a start with a wrong policy made the store folder");
    let (status, err) = run(POLICY, &["--read-only", "--s3", "s3://bucket/x", "--cache-dir", store.to_str().unwrap()]);
    assert!(status == Some(2) && err.contains("--mask is for the writer"), "{err}");
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn mask_test_prints_the_masked_text_and_the_counts() {
    let work = work("try");
    let policy = policy_file(&work);
    let run = |text: &str| {
        let mut child = server().args(["mask-test", "--mask", &policy]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };
    let (text, counts) = run(&format!("Card {CARD}, mail {MAIL} or {MAIL}.\nOrder {ORDER}, key {KEY}\n"));
    assert_eq!(text, "Card <card>, mail [EMAIL] or [EMAIL].\nOrder [ORDER], key [SECRET]\n");
    assert_eq!(
        serde_json::from_str::<Value>(&counts).unwrap(),
        json!({"droppedAttributes": 0, "rules": [{"name": "email", "masked": 2}, {"name": "secret", "masked": 1}, {"name": "credit_card", "masked": 1}, {"name": "order", "masked": 1}]})
    );
    for part in PARTS {
        assert!(!counts.contains(part), "the counts hold a value");
    }
    let (text, counts) = run("nothing private: order 4111 1111 1111 1112, v1.2.3.4567\n");
    assert_eq!(text, "nothing private: order 4111 1111 1111 1112, v1.2.3.4567\n");
    assert!(counts.contains(r#"{"name":"credit_card","masked":0}"#), "{counts}");
    assert!(std::fs::read_dir(&work).unwrap().count() == 1, "mask-test made a file");
    std::fs::remove_dir_all(work).unwrap();
}

/// The files under `root` that hold `needle` as raw bytes.
fn holding(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            out.extend(holding(&e.path(), needle));
        } else if std::fs::read(e.path()).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes())) {
            out.push(e.path());
        }
    }
    out
}

/// Old traces from a file go through the same mask: spans (the import writes them with `upsert`) and scores.
#[test]
fn import_with_a_mask() {
    let work = work("import");
    let policy = policy_file(&work);
    let mut span = magpiedb::Span::new("t1", "s1", "agent_run", 1_764_000_000_000);
    span.input = format!("Mail {MAIL} about {ORDER}");
    span.output = format!("card {CARD}");
    span.error = Some(format!("Bearer {}", &KEY[3..]));
    span.attributes = Some(json!({"customer": {"address": {"street": STREET}, "contact": MAIL}}));
    let score = json!({"traceId": "t1", "name": "quality", "value": 1, "at": 1_764_000_000_500i64, "comment": format!("from {MAIL}")});
    let file = work.join("old.ndjson");
    std::fs::write(&file, format!("{}\n{score}\n", serde_json::to_string(&span).unwrap())).unwrap();
    let run = |store: &Path, mask: bool| {
        let mut c = server();
        c.args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie", "--durability", "os", file.to_str().unwrap()]);
        if mask {
            c.args(["--mask", &policy]);
        }
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!((report["spans"].as_u64(), report["scores"].as_u64()), (Some(1), Some(1)), "{report}");
        let st = Store::open(store, Options { durability: Durability::Os, commit_interval: None, ..Options::default() }).unwrap();
        let lines: String = st.export(&ExportQuery::default()).unwrap().chain(st.export_scores(&ScoreExportQuery::default()).unwrap()).map(|c| c.unwrap()).collect();
        let found = st.count(&Filter { text: Some(Text::contains("qzxjvwqz")), ..Default::default() }).unwrap();
        st.close().unwrap();
        (lines, found)
    };
    // The control: with no policy the secrets are in the store.
    let (lines, found) = run(&work.join("plain"), false);
    assert!(PARTS.iter().all(|p| lines.contains(p)) && found == 1, "{lines}");
    let (lines, found) = run(&work.join("masked"), true);
    for part in PARTS {
        assert!(!lines.contains(part), "the import stored {part:?}: {lines}");
        // The reads are the proof here. The files too, for what it is worth: the stored spans are compressed
        // (zstd), so this search sees the write log and the columns only (the core test searches LZ4 files).
        assert_eq!(holding(&work.join("masked"), part), Vec::<PathBuf>::new(), "a file of the store holds {part:?}");
    }
    assert_eq!(found, 0);
    for want in ["Mail [EMAIL] about [ORDER]", "card <card>", r#""error":"[SECRET]""#, r#""contact":"[EMAIL]""#, r#""comment":"from [EMAIL]""#] {
        assert!(lines.contains(want), "{want}: {lines}");
    }
    assert!(!lines.contains("address"), "{lines}");
    std::fs::remove_dir_all(work).unwrap();
}
