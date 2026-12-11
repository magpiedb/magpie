//! `magpie-server demo` (ANU-95): sample agent runs in a store of their own, made here in code, so a new user sees
//! the viewer full in the first minute. Also the default store folders of the server (D374).
//!
//! The text of every sample is made up for this file: no line of a real data set (root `AGENTS.md`). The samples
//! are the same in every run (no randomness but a fixed seed), with times that end now: the trace ids, the span
//! ids, the text, the tokens and the costs do not change, so a second run REPLACES the samples (`Store::upsert`, and
//! scores with the same target and name), and never adds copies.
//!
//! The runs: a support bot in conversations (sessions) with a tool, a retry loop of a tool that times out, a model
//! call refused by a rate limit, a coding agent that fails a test and fixes it, a coding agent that gives up, a
//! research agent with retrieval and embeddings, and scores (a judge, a person, a session).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use magpiedb::{Score, ScoreType, Span, Status, Store};
use serde_json::json;

/// The folder of Magpie's data for this user: the data folder of the system.
/// - macOS: `~/Library/Application Support/magpie`
/// - Windows: `%LOCALAPPDATA%\magpie`
/// - Linux and others: `$XDG_DATA_HOME/magpie`, else `~/.local/share/magpie` (the XDG Base Directory spec)
///
/// None: no home folder is known (a service with no `HOME`): the server then needs `--dir`.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_of(std::env::consts::OS, |k| std::env::var_os(k))
}

/// As `data_dir`, for a system and its environment (the tests give both).
pub fn data_dir_of(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // Only an absolute path counts: a relative one would put the store wherever the server starts.
    let var = |k: &str| env(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = match os {
        "macos" => var("HOME")?.join("Library").join("Application Support"),
        "windows" => var("LOCALAPPDATA")?,
        _ => var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local").join("share")))?,
    };
    Some(base.join("magpie"))
}

/// Makes the data folder of a default store (its parent, `magpie`) when it is not there yet, for this user alone
/// (mode 700 on Unix): traces hold prompts and answers, and on Linux a home folder is often readable by others. A
/// folder that is there already keeps its mode (its owner chose it).
pub fn make_data_dir(store: &Path) -> std::io::Result<()> {
    let Some(data) = store.parent() else { return Ok(()) };
    if data.exists() {
        return Ok(());
    }
    if let Some(up) = data.parent() {
        std::fs::create_dir_all(up)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    match b.create(data) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        r => r,
    }
}

/// The store of `magpie-server` with no `--dir`.
pub fn default_store() -> Option<PathBuf> {
    data_dir().map(|d| d.join("traces"))
}

/// The store of `magpie-server demo` with no `--dir`: a folder of its own, so the samples never mix with real traces.
pub fn demo_store() -> Option<PathBuf> {
    data_dir().map(|d| d.join("demo"))
}

/// The environment of every sample span: how `prepare` tells samples from real traces.
const DEMO_ENV: &str = "demo";

/// The trace id of sample run `num` (from 1): the same in every version, so `prepare` knows a demo store.
fn sample_trace(num: usize) -> String {
    format!("5a3ede30{num:024x}")
}

/// What `write` wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    pub traces: usize,
    pub spans: usize,
    pub scores: usize,
}

/// The samples, with times that end at `now` (Unix ms).
pub struct Samples {
    pub spans: Vec<Span>,
    pub scores: Vec<Score>,
    pub traces: usize,
}

/// Writes the samples into an open store and commits. A second call replaces them (same ids).
pub fn write(store: &Store, now: i64) -> magpiedb::Result<Written> {
    let s = samples(now);
    let w = Written { traces: s.traces, spans: s.spans.len(), scores: s.scores.len() };
    store.upsert(s.spans)?;
    store.write_scores(s.scores)?;
    store.commit()?;
    Ok(w)
}

/// Opens the store in `dir` with `opts`, writes the samples and closes it again (the server then opens it as
/// usual). The error is a line for the user.
pub fn prepare(dir: &Path, opts: magpiedb::Options, now: i64) -> Result<Written, String> {
    let store = Store::open(dir, opts).map_err(|e| {
        let e = e.to_string();
        if e.contains("another writer has this store open") {
            format!("demo: the store {} is open in another magpie-server (a demo that runs already?). Open the viewer of that server, or stop it first", dir.display())
        } else {
            format!("demo: cannot open the store {}: {e}", dir.display())
        }
    })?;
    // A store with real traces that never had the samples (`--dir` of a real store): the made-up runs would mix with
    // them, and with their sums of cost and tokens. Every sample has the environment `demo`. A store that has the
    // samples already is a demo store: traces the user sent to it (its banner says how) or the test span of
    // `doctor` stay, and the samples are replaced.
    let real = magpiedb::Filter { not: Some(Box::new(magpiedb::Filter { environment: Some(DEMO_ENV.into()), ..Default::default() })), ..Default::default() };
    let sample = magpiedb::Filter { trace_id: Some(sample_trace(1)), ..Default::default() };
    let (real, demo) = match store.count(&real).and_then(|r| Ok((r, store.count(&sample)?))) {
        Ok(n) => n,
        Err(e) => {
            let _ = store.close();
            return Err(format!("demo: cannot read the store {}: {e}", dir.display()));
        }
    };
    if real > 0 && demo == 0 {
        let _ = store.close();
        let (s, are) = if real == 1 { ("", "is") } else { ("s", "are") };
        return Err(format!(
            "demo: {} has {real} span{s} that {are} not a demo sample. The demo writes made-up agent runs and does not mix \
             them with real traces: leave out --dir (the demo has its own folder), or give an empty folder",
            dir.display()
        ));
    }
    let w = write(&store, now).map_err(|e| format!("demo: cannot write the samples into {}: {e}", dir.display()));
    let closed = store.close().map_err(|e| format!("demo: cannot close the store {}: {e}", dir.display()));
    let w = w?;
    closed?;
    Ok(w)
}

/// The lines the demo prints before the start line of the server: the viewer address first.
pub fn banner(viewer: &str, otlp: &str, dir: &Path, w: Written) -> String {
    format!(
        "\n  Magpie demo: open {viewer} in your browser.\n\n  \
         {traces} sample agent runs ({spans} spans, {scores} scores; made-up text) are in {dir}.\n  \
         Try the search box: refund policy, then is:error. Click a run to see its steps.\n  \
         Send your own app's traces here: export OTEL_EXPORTER_OTLP_ENDPOINT={otlp}\n  \
         Ctrl-C stops the server; the samples stay. For your real traces, start `magpie-server` with no flags (its own store).\n",
        traces = w.traces,
        spans = w.spans,
        scores = w.scores,
        dir = dir.display()
    )
}

// ------------------------------------------------------------------------------------------------------------------
// The samples.

/// Dollars per million tokens (input, output) of the sample models. Made-up prices for the samples only.
fn price(model: &str) -> (f64, f64) {
    match model {
        "gpt-4o-mini" => (0.15, 0.60),
        "claude-sonnet-4-5" => (3.0, 15.0),
        "gpt-4.1" => (2.0, 8.0),
        "text-embedding-3-small" => (0.02, 0.0),
        _ => (1.0, 1.0),
    }
}

/// xorshift64*: the same numbers in every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n.max(1)
    }

    /// A whole number in `lo..=hi`.
    fn int(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
}

/// One agent run (a trace) under construction. Time goes on with each step.
struct Run {
    trace: String,
    num: usize,
    spans: Vec<Span>,
    service: &'static str,
    user: Option<String>,
    session: Option<String>,
    /// The time of the next step.
    t: i64,
}

impl Run {
    fn id(&self) -> String {
        self.trace.clone()
    }

    /// A step: a child of `parent` (None: the root), `ms` long, from the current time on.
    fn step(&mut self, parent: Option<&str>, kind: &str, name: &str, ms: i64) -> &mut Span {
        let id = format!("{:08x}{:08x}", 0x5a3e_0000u32 + self.num as u32, self.spans.len() as u32 + 1);
        let mut s = Span::new(self.trace.clone(), id, kind, self.t);
        s.parent_span_id = parent.map(str::to_owned);
        s.name = name.to_owned();
        s.ended_at = Some(self.t + ms);
        s.service = Some(self.service.to_owned());
        s.environment = Some(DEMO_ENV.into());
        s.user_id = self.user.clone();
        s.session_id = self.session.clone();
        s.status = Status::Ok;
        self.t += ms;
        self.spans.push(s);
        self.spans.last_mut().expect("pushed")
    }

    /// A model call with its messages as `role: text` lines (as the GenAI mapping writes them), tokens and cost.
    #[allow(clippy::too_many_arguments)]
    fn model(&mut self, parent: &str, model: &str, input: &str, output: &str, tokens: (u64, u64), ms: i64, ttft: u64) -> String {
        let s = self.step(Some(parent), "model_generation", &format!("chat {model}"), ms);
        s.model = Some(model.to_owned());
        s.input = input.to_owned();
        s.output = output.to_owned();
        (s.input_tokens, s.output_tokens) = tokens;
        let (pi, po) = price(model);
        let (ci, co) = (tokens.0 as f64 * pi / 1e6, tokens.1 as f64 * po / 1e6);
        // Whole nano-dollars, as the store keeps them.
        let nano = |d: f64| (d * 1e9).round() / 1e9;
        (s.input_cost, s.output_cost, s.cost) = (Some(nano(ci)), Some(nano(co)), Some(nano(nano(ci) + nano(co))));
        s.time_to_first_token_ms = Some(ttft);
        s.attributes = Some(json!({"gen_ai": {"system": if model.starts_with("claude") { "anthropic" } else { "openai" }, "request": {"temperature": 0.2}}}));
        s.span_id.clone()
    }

    /// A tool call: its arguments (JSON) as input, its result as output, or its error.
    fn tool(&mut self, parent: &str, name: &str, args: serde_json::Value, result: Result<&str, &str>, ms: i64) -> String {
        let s = self.step(Some(parent), "tool_call", &format!("execute_tool {name}"), ms);
        s.input = args.to_string();
        s.attributes = Some(json!({"gen_ai": {"tool": {"name": name}}}));
        match result {
            Ok(out) => s.output = out.to_owned(),
            Err(e) => {
                s.status = Status::Error;
                s.error = Some(e.to_owned());
            }
        }
        s.span_id.clone()
    }
}

struct Gen {
    now: i64,
    rng: Rng,
    runs: Vec<Run>,
    scores: Vec<Score>,
}

impl Gen {
    /// A new run that starts `ago_min` minutes before now.
    fn run(&mut self, service: &'static str, ago_min: i64, user: Option<&str>, session: Option<&str>) -> Run {
        let num = self.runs.len() + 1;
        let jitter = self.rng.int(0, 50_000);
        Run {
            trace: sample_trace(num),
            num,
            spans: Vec::new(),
            service,
            user: user.map(str::to_owned),
            session: session.map(str::to_owned),
            t: self.now - ago_min * 60_000 - jitter,
        }
    }

    fn score(&mut self, trace: &str, name: &str, value: f64, source: &str, comment: Option<&str>, kind: Option<ScoreType>, label: Option<&str>) {
        let mut s = Score::new(trace, name, value, self.now - 60_000);
        s.source = Some(source.into());
        s.comment = comment.map(str::to_owned);
        s.score_type = kind;
        s.label = label.map(str::to_owned);
        self.scores.push(s);
    }
}

/// One turn of the support bot: the question, a tool, the answer.
struct Turn {
    question: &'static str,
    tool: &'static str,
    args: fn(u64) -> serde_json::Value,
    result: &'static str,
    answer: &'static str,
}

const SYSTEM: &str = "system: You are the support assistant of Northwind Outfitters, a made-up shop. Be brief and friendly. Use the tools to look up orders and the help center.";

const TURNS: [Turn; 6] = [
    Turn {
        question: "Where is my order? It was supposed to arrive on Monday.",
        tool: "lookup_order",
        args: |n| json!({"order_id": format!("NW-{n}")}),
        result: "status: in transit\ncarrier: Parcelways\neta: tomorrow before 18:00",
        answer: "Your order is with the courier (Parcelways) and should arrive tomorrow before 18:00. I'm sorry it is late.",
    },
    Turn {
        question: "What is your refund policy for opened items?",
        tool: "search_help_center",
        args: |_| json!({"query": "refund policy opened items"}),
        result: "Refund policy: unopened items get a full refund within 30 days. Opened items can be returned within 30 days for store credit.",
        answer: "Under our refund policy you can return opened items within 30 days for store credit. Unopened items get a full refund.",
    },
    Turn {
        question: "Can I change the shipping address of my order to my office?",
        tool: "update_shipping_address",
        args: |n| json!({"order_id": format!("NW-{n}"), "address": "4 Harbor Lane, Suite 200"}),
        result: "updated: true",
        answer: "Done: your order now goes to 4 Harbor Lane, Suite 200.",
    },
    Turn {
        question: "My discount code SPRING-TEN does not work at checkout.",
        tool: "validate_coupon",
        args: |_| json!({"code": "SPRING-TEN"}),
        result: "valid: false\nreason: expired on the last day of May",
        answer: "That code expired at the end of May. I added a 10% code to your account instead: WELCOME-BACK.",
    },
    Turn {
        question: "How do I reset my password? The email never came.",
        tool: "search_help_center",
        args: |_| json!({"query": "password reset email not received"}),
        result: "Password reset: check the spam folder; a new link can be sent after 5 minutes.",
        answer: "Please check your spam folder first. If it is not there, ask for a new link: it can be sent again after 5 minutes.",
    },
    Turn {
        question: "Do you ship to Canada, and how long does it take?",
        tool: "search_help_center",
        args: |_| json!({"query": "shipping Canada delivery time"}),
        result: "Shipping: Canada in 5 to 8 business days, duties included.",
        answer: "Yes, we ship to Canada: 5 to 8 business days, with duties included in the price.",
    },
];

/// A normal support turn.
fn support_turn(g: &mut Gen, ago: i64, user: &str, session: &str, turn: &Turn, order: u64) -> String {
    let mut r = g.run("support-bot", ago, Some(user), Some(session));
    let think = (g.rng.below(200) + 380, g.rng.int(700, 1600));
    let answer_t = (g.rng.below(300) + 520, g.rng.int(900, 2400));
    let root = r.step(None, "agent_run", "invoke_agent support-bot", 0);
    root.input = turn.question.to_owned();
    root.output = turn.answer.to_owned();
    root.tags = vec!["support".into()];
    let root = root.span_id.clone();
    let user_line = format!("user: {}", turn.question);
    r.model(&root, "gpt-4o-mini", &format!("{SYSTEM}\n{user_line}"), &format!("assistant: (calls {})", turn.tool), (think.0, 24), think.1, 280);
    let tool_ms = g.rng.int(80, 600);
    let result = turn.result;
    r.tool(&root, turn.tool, (turn.args)(order), Ok(result), tool_ms);
    r.model(&root, "gpt-4o-mini", &format!("{SYSTEM}\n{user_line}\ntool: {result}"), &format!("assistant: {}", turn.answer), (answer_t.0, 48 + g.rng.below(40)), answer_t.1, 310);
    r.spans[0].ended_at = Some(r.t);
    let id = r.id();
    g.runs.push(r);
    id
}

/// Every sample, for times that end at `now`.
pub fn samples(now: i64) -> Samples {
    let mut g = Gen { now, rng: Rng(0x6d61_6770_6965_2121), runs: Vec::new(), scores: Vec::new() };

    // 1. Support conversations: 6 sessions of 2 or 3 turns, over the last day.
    let users = ["user-1021", "user-1187", "user-2040", "user-2213", "user-3307", "user-3390"];
    let mut ago = 23 * 60; // minutes before now; each session ends at most 227 minutes earlier
    for (i, user) in users.iter().enumerate() {
        let session = format!("chat-{}", 4100 + i);
        let turns = 2 + i % 2;
        for k in 0..turns {
            let turn = &TURNS[(i + k * 2) % TURNS.len()];
            let id = support_turn(&mut g, ago, user, &session, turn, 58_000 + (i * 10 + k) as u64);
            let helpful = 0.6 + g.rng.below(40) as f64 / 100.0;
            g.score(&id, "helpfulness", (helpful * 100.0).round() / 100.0, "llm-judge", Some("The answer uses the tool result and answers the question."), None, None);
            ago -= g.rng.int(3, 9);
        }
        ago -= g.rng.int(120, 200);
        // A person rated every second conversation.
        if i % 2 == 0 {
            let mut s = Score::on_session(&session, "csat", (5 - i % 4 / 2) as f64, now - 30_000);
            s.source = Some("human".into());
            s.comment = Some("Rated by the customer at the end of the chat.".into());
            g.scores.push(s);
        }
    }

    // 2. A retry loop: the order service times out twice, the third call works.
    {
        let mut r = g.run("support-bot", 95, Some("user-4410"), Some("chat-4200"));
        let q = "My package says delivered but it is not here. Order NW-61207.";
        let a = "The courier marked it delivered at 14:02 at the side door. If it is not there, I can open a claim for you right now.";
        let root = r.step(None, "agent_run", "invoke_agent support-bot", 0);
        (root.input, root.output) = (q.into(), a.into());
        root.tags = vec!["support".into(), "retry".into()];
        let root = root.span_id.clone();
        r.model(&root, "gpt-4o-mini", &format!("{SYSTEM}\nuser: {q}"), "assistant: (calls lookup_order)", (412, 22), 820, 260);
        for attempt in 1..=2 {
            r.tool(&root, "lookup_order", json!({"order_id": "NW-61207", "attempt": attempt}), Err("order service timeout after 5000 ms"), 5000);
            r.t += 500 * attempt;
        }
        r.tool(&root, "lookup_order", json!({"order_id": "NW-61207", "attempt": 3}), Ok("status: delivered\ntime: 14:02\nnote: left at the side door"), 340);
        r.model(&root, "gpt-4o-mini", &format!("{SYSTEM}\nuser: {q}\ntool: status: delivered, left at the side door"), &format!("assistant: {a}"), (530, 41), 1340, 300);
        r.spans[0].ended_at = Some(r.t);
        let id = r.id();
        g.runs.push(r);
        g.score(&id, "helpfulness", 0.7, "llm-judge", Some("Right answer, but the user waited 11 seconds for the retries."), None, None);
    }

    // 3. A model call refused by a rate limit: the whole run fails.
    {
        let mut r = g.run("support-bot", 64, Some("user-5012"), Some("chat-4201"));
        let q = "I was charged twice for the same order. Can you fix it?";
        let root = r.step(None, "agent_run", "invoke_agent support-bot", 0);
        root.input = q.into();
        root.tags = vec!["support".into()];
        let root = root.span_id.clone();
        let m = r.step(Some(&root), "model_generation", "chat gpt-4o-mini", 210);
        m.model = Some("gpt-4o-mini".into());
        m.input = format!("{SYSTEM}\nuser: {q}");
        m.status = Status::Error;
        m.error = Some("429 Too Many Requests: rate limit of the model reached (requests per minute). Retry after 20 s.".into());
        let root_span = &mut r.spans[0];
        root_span.status = Status::Error;
        root_span.error = Some("the assistant could not answer: the model call failed (rate limit)".into());
        root_span.output = "Sorry, something went wrong on our side. Please try again in a minute.".into();
        r.spans[0].ended_at = Some(r.t);
        g.runs.push(r);
    }

    // 4. A coding agent: a test fails after the first edit, the second edit fixes it.
    {
        let mut r = g.run("code-agent", 180, Some("dev-ana"), Some("task-77"));
        let task = "Fix the failing test in src/parser.rs: parsing an empty input panics.";
        let root = r.step(None, "agent_run", "invoke_agent code-agent", 0);
        (root.input, root.output) = (task.into(), "Fixed: parse() returns Err(Empty) for an empty input, and the test passes.".into());
        root.tags = vec!["coding".into()];
        let root = root.span_id.clone();
        let sys = "system: You are a coding agent. Use the tools to read files, edit them and run the tests. Stop when the tests pass.";
        r.model(&root, "claude-sonnet-4-5", &format!("{sys}\nuser: {task}"), "assistant: I will read src/parser.rs first.", (2210, 64), 2100, 690);
        r.tool(&root, "read_file", json!({"path": "src/parser.rs"}), Ok("pub fn parse(input: &str) -> Result<Doc, Error> {\n    let first = input.chars().next().unwrap();\n    ..."), 40);
        r.model(&root, "claude-sonnet-4-5", &format!("{sys}\nuser: {task}\ntool: (src/parser.rs)"), "assistant: The unwrap on the first character panics on an empty input. I will return early.", (3180, 210), 3900, 720);
        r.tool(&root, "edit_file", json!({"path": "src/parser.rs", "replace": "input.chars().next().unwrap()", "with": "input.chars().next().unwrap_or(' ')"}), Ok("1 change"), 30);
        r.tool(&root, "run_tests", json!({"filter": "parser"}), Err("test parser::empty_input ... FAILED: expected Err(Empty), got Ok(Doc { items: [] })"), 6100);
        r.model(&root, "claude-sonnet-4-5", &format!("{sys}\nuser: {task}\ntool: test parser::empty_input FAILED"), "assistant: The test wants an error, not an empty document. I will return Err(Error::Empty).", (3620, 180), 3300, 650);
        r.tool(&root, "edit_file", json!({"path": "src/parser.rs", "replace": "input.chars().next().unwrap_or(' ')", "with": "input.chars().next().ok_or(Error::Empty)?"}), Ok("1 change"), 30);
        r.tool(&root, "run_tests", json!({"filter": "parser"}), Ok("test result: ok. 14 passed; 0 failed"), 5800);
        r.model(&root, "claude-sonnet-4-5", &format!("{sys}\nuser: {task}\ntool: 14 passed"), "assistant: Fixed: parse() returns Err(Empty) for an empty input, and the test passes.", (3810, 52), 1500, 610);
        r.spans[0].ended_at = Some(r.t);
        let id = r.id();
        g.runs.push(r);
        g.score(&id, "task_success", 1.0, "code", Some("The tests passed at the end."), Some(ScoreType::Boolean), None);
    }

    // 5. A coding agent that gives up after its step limit.
    {
        let mut r = g.run("code-agent", 140, Some("dev-ana"), Some("task-78"));
        let task = "Make the build pass on the old compiler: the CI job build-legacy fails.";
        let root = r.step(None, "agent_run", "invoke_agent code-agent", 0);
        root.input = task.into();
        root.tags = vec!["coding".into()];
        let root = root.span_id.clone();
        let sys = "system: You are a coding agent. You may take at most 6 steps.";
        for step in 1..=3 {
            r.model(&root, "claude-sonnet-4-5", &format!("{sys}\nuser: {task}\nassistant: step {step}"), "assistant: I will run the legacy build to see the error.", (2400 + step * 700, 90), 2600, 700);
            r.tool(&root, "run_command", json!({"cmd": "make build-legacy"}), Err("error: the feature `let_chains` is not stable on this compiler (src/config.rs:41)"), 9000);
        }
        let root_span = &mut r.spans[0];
        root_span.status = Status::Error;
        root_span.error = Some("stopped: step limit reached (6 steps) and the build still fails".into());
        root_span.output = "I could not make the legacy build pass. src/config.rs:41 uses let chains; this needs a change by hand.".into();
        r.spans[0].ended_at = Some(r.t);
        let id = r.id();
        g.runs.push(r);
        g.score(&id, "task_success", 0.0, "code", Some("The build still fails."), Some(ScoreType::Boolean), None);
    }

    // 6. Research agents: search, retrieval, embeddings and a long report.
    let topics = [
        ("Compare heat pumps and gas boilers for an old house in a cold climate.", "heat pump cold climate old house"),
        ("Summarize what is known about the sleep of octopuses.", "octopus sleep stages"),
        ("What changed in the rules for small drones in the last two years?", "small drone rules changes"),
    ];
    for (i, (question, query)) in topics.iter().enumerate() {
        let mut r = g.run("research-agent", 300 - i as i64 * 70, Some("user-7001"), None);
        let root = r.step(None, "agent_run", "invoke_agent research-agent", 0);
        root.input = (*question).into();
        root.tags = vec!["research".into()];
        let root = root.span_id.clone();
        let e = r.step(Some(&root), "embeddings", "embeddings text-embedding-3-small", 120);
        e.model = Some("text-embedding-3-small".into());
        e.input = (*query).into();
        e.input_tokens = 9;
        e.cost = Some(0.00000018);
        let ret = r.step(Some(&root), "retrieval", "retrieve notes", 60);
        ret.input = (*query).into();
        ret.output = format!("3 notes found for \"{query}\": note-12 (score 0.82), note-40 (score 0.77), note-41 (score 0.71)");
        for k in 0..2 {
            r.tool(&root, "web_search", json!({"query": format!("{query} {}", ["review", "study"][k])}), Ok("5 results: a review article, a government page, two news pieces and a forum thread."), g.rng.int(700, 1900));
        }
        let report = format!(
            "assistant: Short answer: it depends on the details, and here is what the sources agree on.\n\n1. The main facts about {query}, from the review article.\n2. Where the sources disagree, and why.\n3. What to check next.\n\nSources: note-12, note-40 and two web pages."
        );
        let tokens = (6000 + g.rng.below(3000), 700 + g.rng.below(400));
        r.model(&root, "gpt-4.1", &format!("system: Write a short, sourced report.\nuser: {question}\ntool: (notes and search results)"), &report, tokens, g.rng.int(9000, 16_000), 900);
        let out = report.trim_start_matches("assistant: ").to_owned();
        r.spans[0].output = out;
        r.spans[0].ended_at = Some(r.t);
        let id = r.id();
        g.runs.push(r);
        g.score(&id, "quality", 0.0, "human", Some("Good sources; a bit long."), Some(ScoreType::Category), Some(["good", "good", "needs work"][i]));
    }

    let traces = g.runs.len();
    let mut spans: Vec<Span> = g.runs.into_iter().flat_map(|r| r.spans).collect();
    // In time order, as an app would send them.
    spans.sort_by(|a, b| a.started_at.cmp(&b.started_at).then(a.span_id.cmp(&b.span_id)));
    Samples { spans, scores: g.scores, traces }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_of_each_system() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v));
        assert_eq!(data_dir_of("macos", env(&[("HOME", "/Users/ann")])), Some(PathBuf::from("/Users/ann/Library/Application Support/magpie")));
        assert_eq!(data_dir_of("linux", env(&[("HOME", "/home/ann")])), Some(PathBuf::from("/home/ann/.local/share/magpie")));
        assert_eq!(data_dir_of("linux", env(&[("HOME", "/home/ann"), ("XDG_DATA_HOME", "/data/ann")])), Some(PathBuf::from("/data/ann/magpie")));
        // A relative XDG_DATA_HOME is not valid (the spec): the home folder's default.
        assert_eq!(data_dir_of("linux", env(&[("HOME", "/home/ann"), ("XDG_DATA_HOME", "rel")])), Some(PathBuf::from("/home/ann/.local/share/magpie")));
        // No home: no default (the server asks for --dir).
        assert_eq!(data_dir_of("linux", env(&[])), None);
        assert_eq!(data_dir_of("macos", env(&[("HOME", "")])), None);
    }

    #[test]
    fn the_samples_are_the_same_in_every_run_but_the_times() {
        let (a, b) = (samples(1_800_000_000_000), samples(1_800_000_500_000));
        assert_eq!(a.traces, b.traces);
        assert_eq!(a.spans.len(), b.spans.len());
        for (x, y) in a.spans.iter().zip(&b.spans) {
            assert_eq!((&x.trace_id, &x.span_id, &x.input, &x.output, x.input_tokens, x.cost), (&y.trace_id, &y.span_id, &y.input, &y.output, y.input_tokens, y.cost));
            assert_eq!(y.started_at - x.started_at, 500_000);
        }
        // Every span ends by now, every child is in its trace, ids are unique.
        let now = 1_800_000_000_000;
        let mut ids = std::collections::HashSet::new();
        for s in &a.spans {
            assert!(s.ended_at.unwrap() <= now && s.started_at <= s.ended_at.unwrap(), "{}", s.name);
            assert!(ids.insert((s.trace_id.clone(), s.span_id.clone())));
            if let Some(p) = &s.parent_span_id {
                assert!(a.spans.iter().any(|q| &q.trace_id == &s.trace_id && &q.span_id == p));
            }
        }
        assert!(a.traces >= 20, "{}", a.traces);
    }
}
