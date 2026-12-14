//! `magpie-server setup`: looks at the files of a project folder (`package.json`, `pyproject.toml`,
//! `requirements.txt`, `Cargo.toml`), finds the language and the agent framework, and PRINTS how the app sends its
//! traces to Magpie: the install line, the environment variables and the code. It never writes a file and never
//! connects to anything.
//!
//! Every setup is copied from the docs, with what the docs say about its test: `crates/server/docs/reference.md`, "From an
//! agent framework", `docs/guide/opentelemetry.md`, "Point your app at Magpie", and for an app that calls the OpenAI
//! or Anthropic SDK itself `docs-site/agent-setup.mdx` (ANU-96; run by `crates/server/e2e/sdk/run.mjs`).
//! `every_setup_is_in_the_docs` checks that each is still there word for word: change a setup in the docs first
//! (after a run of it), then here.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::doctor::DEFAULT_URL;

// Where the user reads the same setup. A user of `magpie-server setup` has the program, not this repo: pages of the docs
// site, not files. The test below reads the file of the repo behind each one.
const README: &str = "https://docs.magpiedb.com/guides/opentelemetry#set-up-your-framework"; // crates/server/docs/reference.md, "From an agent framework"
const GUIDE: &str = "https://docs.magpiedb.com/guides/opentelemetry"; // docs/guide/opentelemetry.md, "Point your app at Magpie"
const AGENT_SETUP: &str = "https://docs.magpiedb.com/guides/openai-anthropic"; // docs-site/agent-setup.mdx, "Step 8: Add the setup"

/// One setup of the docs.
struct Recipe {
    id: &'static str,
    title: &'static str,
    language: &'static str,
    tested: bool,
    /// What the docs say about its test, word for word.
    tested_note: &'static str,
    install: Option<&'static str>,
    /// On one `export` line, as in the docs.
    env: &'static [(&'static str, &'static str)],
    /// The language of the code block, and the code.
    code: Option<(&'static str, &'static str)>,
    notes: &'static [&'static str],
    source: &'static str,
    /// The project's own page about it.
    docs: Option<&'static str>,
}

const OPENAI_AGENTS: Recipe = Recipe {
    id: "openai-agents",
    title: "OpenAI Agents SDK (Python)",
    language: "python",
    tested: true,
    tested_note: "Tested on 2026-12-07 with `openai-agents` 0.26.2 and `openinference-instrumentation-openai-agents` 2.9.0, against a local mock of the OpenAI API: the run is found by a word of its prompt, with the model and the tokens on the model span (`model_generation`); the agent spans are `agent_run`.",
    install: Some("pip install openai-agents openinference-instrumentation-openai-agents opentelemetry-sdk opentelemetry-exporter-otlp"),
    env: &[],
    code: Some((
        "python",
        r#"from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from openinference.instrumentation.openai_agents import OpenAIAgentsInstrumentor

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter("http://127.0.0.1:4318/v1/traces")))
OpenAIAgentsInstrumentor().instrument(tracer_provider=provider)
# ... then run your agents as usual"#,
    )),
    notes: &[
        "It writes OpenInference attributes (`openinference.span.kind`, `input.value`, `output.value`, `llm.model_name`).",
        "Call `provider.shutdown()` before a short script ends: it sends the last spans.",
    ],
    source: README,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-openai-agents"),
};

const VERCEL_AI: Recipe = Recipe {
    id: "vercel-ai-sdk",
    title: "Vercel AI SDK",
    language: "javascript",
    tested: true,
    tested_note: "Tested with this code as it is and the SDK's `MockLanguageModelV4` (`ai` 7.0.188, `@ai-sdk/otel` 1.0.188, `@opentelemetry/sdk-node` 0.302.0): a `generateText` run is found by a word of its prompt.",
    install: Some("npm install ai @ai-sdk/otel @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto"),
    env: &[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318")],
    code: Some((
        "js",
        r#"import { NodeSDK } from '@opentelemetry/sdk-node'
import { OTLPTraceExporter } from '@opentelemetry/exporter-trace-otlp-proto'
import { registerTelemetry, generateText } from 'ai'
import { OpenTelemetry } from '@ai-sdk/otel'

const sdk = new NodeSDK({ traceExporter: new OTLPTraceExporter() })   // reads OTEL_EXPORTER_OTLP_ENDPOINT
sdk.start()
registerTelemetry(new OpenTelemetry())
// ... then generateText / streamText as usual
await sdk.shutdown()   // before a short script ends: it sends the last spans"#,
    )),
    notes: &[
        "The code is for AI SDK 7. Keep `await sdk.shutdown()` at the end of a short script, or its spans are not sent.",
        "With AI SDK 5 or 6 (`ai` before 7 has no `registerTelemetry`): leave out `@ai-sdk/otel` and the `registerTelemetry` line, and pass `experimental_telemetry: { isEnabled: true }` to each `generateText` or `streamText` call (tested with `ai` 6.0.343). Magpie reads its `ai.*` names too.",
        "Next.js: the AI SDK docs name `@vercel/otel` in `instrumentation.ts` in place of the Node SDK (not tested here).",
    ],
    source: README,
    docs: Some("https://ai-sdk.dev/docs/ai-sdk-core/telemetry"),
};

const LANGCHAIN: Recipe = Recipe {
    id: "langchain",
    title: "LangChain and LangGraph (Python)",
    language: "python",
    tested: true,
    tested_note: "Tested with the LangSmith way, this code as it is and LangChain's `FakeListChatModel` in a prompt-and-model chain inside a one-node LangGraph graph (`langsmith` 0.16.8, `langchain` 1.5.2, `langchain-core` 1.9.1, `langgraph` 1.2.25): the run is found by a word of its prompt, with its 5 spans and their input and output as text, in 3 of 3 runs.",
    install: Some(r#"pip install "langsmith[otel]" langchain"#),
    env: &[("LANGSMITH_OTEL_ENABLED", "true"), ("LANGSMITH_TRACING", "true"), ("LANGSMITH_OTEL_ONLY", "true")],
    code: Some((
        "python",
        r#"from opentelemetry import trace
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from langchain_core.tracers.langchain import wait_for_all_tracers

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter(endpoint="http://127.0.0.1:4318/v1/traces")))
trace.set_tracer_provider(provider)
# ... then run your chains and graphs as usual

# Before a short script ends: LangSmith makes the spans first, then the provider sends them.
wait_for_all_tracers()
provider.force_flush()"#,
    )),
    notes: &[
        "`LANGSMITH_OTEL_ONLY=true` sends to your endpoint only, not to LangSmith.",
        "Call `wait_for_all_tracers()` and then `provider.force_flush()` before a short script ends, in this order. LangSmith makes the spans in a thread of its own after the run: `force_flush()` and `shutdown()` without the wait stored 0 of 5 spans in 3 of 3 runs.",
    ],
    source: README,
    docs: Some("https://docs.langchain.com/langsmith/trace-with-opentelemetry"),
};

const LLAMAINDEX: Recipe = Recipe {
    id: "llamaindex",
    title: "LlamaIndex (Python)",
    language: "python",
    tested: true,
    tested_note: "Tested with this code as it is and LlamaIndex's `MockLLM` and `MockEmbedding` (`llama-index-core` 0.14.26, `openinference-instrumentation-llama-index` 4.7.12, `opentelemetry-sdk` 1.46.1): a query engine over one document and a chat are each found by a word of their prompt, with the prompt and the answer of each model call as text, in 3 of 3 runs.",
    install: Some("pip install openinference-instrumentation-llama-index opentelemetry-sdk opentelemetry-exporter-otlp"),
    env: &[],
    code: Some((
        "python",
        r#"from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from openinference.instrumentation.llama_index import LlamaIndexInstrumentor

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter("http://127.0.0.1:4318/v1/traces")))
LlamaIndexInstrumentor().instrument(tracer_provider=provider)
# ... then run your queries, chats and agents as usual"#,
    )),
    notes: &[
        "It writes OpenInference attributes (`openinference.span.kind`, `input.value`, `output.value`, `llm.model_name`).",
        "Call `provider.shutdown()` before a short script ends.",
        "LlamaIndex's own package `llama-index-observability-otel` also works (tested; its setup is in the docs), but its spans have no kind, model name or token counts.",
    ],
    source: README,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-llama-index"),
};

const MASTRA: Recipe = Recipe {
    id: "mastra",
    title: "Mastra",
    language: "javascript",
    tested: true,
    tested_note: "Tested with `@mastra/core` 1.89.0, `@mastra/observability` 1.25.1, `@mastra/otel-exporter` 1.6.5 and the AI SDK's `MockLanguageModelV4` (`ai` 7.1.5). The agent answered directly, called a tool and ran in a workflow step. No live model was tested.",
    install: Some("npm install @mastra/observability @mastra/otel-exporter @opentelemetry/exporter-trace-otlp-proto"),
    env: &[],
    code: Some((
        "ts",
        r#"import { Mastra } from '@mastra/core'
import { Observability } from '@mastra/observability'
import { OtelExporter } from '@mastra/otel-exporter'

const exporter = new OtelExporter({
  provider: {
    custom: { endpoint: 'http://127.0.0.1:4318/v1/traces', protocol: 'http/protobuf' },
  },
  signals: { logs: false },
  metadataMapping: { userId: 'user.id' },
})

export const mastra = new Mastra({
  // ... your agents and workflows
  observability: new Observability({
    configs: { default: { serviceName: 'my-agent', exporters: [exporter] } },
  }),
})"#,
    )),
    notes: &[
        "Before a short script ends, call `await mastra.observability.flush()`. Without it, all 3 runs ended before any spans arrived.",
        "Set `tracingOptions: { metadata: { userId: 'user-7', threadId: 'chat-42' } }` in the options of `agent.generate` or `run.start`. The exporter maps `threadId` to `gen_ai.conversation.id`, which Magpie reads as `sessionId`. Without `metadataMapping`, `userId` stays empty.",
        "To keep the agent in the workflow trace, call `mastra.getAgent` on the step's own `mastra`.",
        "Mastra adds a parent span of kind `model_generation` around the calls. Only the `chat` spans have the model and tokens.",
    ],
    source: README,
    docs: Some("https://mastra.ai/integrations/observability/opentelemetry"),
};

/// The environment of the zero-code Python setup (`opentelemetry-instrument`): the OTLP address, a service name, and
/// no metrics or logs (Magpie stores traces only).
const PY_SDK_ENV: &[(&str, &str)] = &[
    ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318"),
    ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
    ("OTEL_SERVICE_NAME", "my-app"),
    ("OTEL_METRICS_EXPORTER", "none"),
    ("OTEL_LOGS_EXPORTER", "none"),
];
const PY_SDK_NOTES: &[&str] = &[
    "No code change: `opentelemetry-instrument` starts the app and traces each call of the SDK. Put the start file of the app in place of `app.py`, and a name for the app in place of `my-app`.",
    "The last spans are sent when the app exits normally. A killed process loses them.",
];
const JS_SDK_NOTES: &[&str] = &[
    "Put the code in a new file `instrumentation.mjs` next to the app, and start the app with `node --import ./instrumentation.mjs app.js` (your start file in place of `app.js`). The code of the app does not change.",
    "Keep the `beforeExit` line: without it, a short script ends before its spans are sent. An app in TypeScript that runs with another loader (`tsx`, `ts-node`) or a bundler was not tested.",
];

/// An app that calls the `openai` package itself (ANU-96).
const OPENAI_PY: Recipe = Recipe {
    id: "openai-python",
    title: "OpenAI SDK",
    language: "python",
    tested: true,
    tested_note: "Tested with this setup as it is, against a local fake of the OpenAI API, not a real model (`openai` 3.66.0, `openinference-instrumentation-openai` 0.1.79, `opentelemetry-distro` 0.67b1): the prompt is found by a word of it, with the model, the tokens and the answer.",
    install: Some("pip install openinference-instrumentation-openai opentelemetry-distro opentelemetry-exporter-otlp"),
    env: PY_SDK_ENV,
    code: Some(("sh", "opentelemetry-instrument python app.py")),
    notes: PY_SDK_NOTES,
    source: AGENT_SETUP,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-openai"),
};

const ANTHROPIC_PY: Recipe = Recipe {
    id: "anthropic-python",
    title: "Anthropic SDK",
    language: "python",
    tested: true,
    tested_note: "Tested with this setup as it is, against a local fake of the Anthropic API, not a real model (`anthropic` 2.19.0, `openinference-instrumentation-anthropic` 3.4.1, `opentelemetry-distro` 0.67b1): the prompt is found by a word of it, with the model, the tokens and the answer.",
    install: Some("pip install openinference-instrumentation-anthropic opentelemetry-distro opentelemetry-exporter-otlp"),
    env: PY_SDK_ENV,
    code: Some(("sh", "opentelemetry-instrument python app.py")),
    notes: PY_SDK_NOTES,
    source: AGENT_SETUP,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-anthropic"),
};

/// An app that calls the `openai` npm package itself. The code is the file that `e2e/sdk/run.mjs` runs.
const OPENAI_JS: Recipe = Recipe {
    id: "openai-js",
    title: "OpenAI SDK",
    language: "javascript",
    tested: true,
    tested_note: "Tested with this code as it is, against a local fake of the OpenAI API, not a real model (`openai` 7.72.0, `@arizeai/openinference-instrumentation-openai` 4.7.3, `@opentelemetry/sdk-node` 0.302.0), with an app that uses `import` and one that uses `require`: the prompt is found by a word of it, with the model, the tokens and the answer.",
    install: Some("npm install @arizeai/openinference-instrumentation-openai @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto"),
    env: &[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318")],
    code: Some(("js", include_str!("../e2e/sdk/instrumentation-openai.mjs").trim_ascii_end())),
    notes: JS_SDK_NOTES,
    source: AGENT_SETUP,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/js/packages/openinference-instrumentation-openai"),
};

const ANTHROPIC_JS: Recipe = Recipe {
    id: "anthropic-js",
    title: "Anthropic SDK",
    language: "javascript",
    tested: true,
    tested_note: "Tested with this code as it is, against a local fake of the Anthropic API, not a real model (`@anthropic-ai/sdk` 1.19.0, `@arizeai/openinference-instrumentation-anthropic` 1.0.9, `@opentelemetry/sdk-node` 0.302.0), with an app that uses `import`: the prompt is found by a word of it, with the model, the tokens and the answer.",
    install: Some("npm install @arizeai/openinference-instrumentation-anthropic @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto"),
    env: &[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318")],
    code: Some(("js", include_str!("../e2e/sdk/instrumentation-anthropic.mjs").trim_ascii_end())),
    notes: JS_SDK_NOTES,
    source: AGENT_SETUP,
    docs: Some("https://github.com/Arize-ai/openinference/tree/main/js/packages/openinference-instrumentation-anthropic"),
};

const NEXT_JS_NOTE: &str = "Not tested with Next.js: the code was tested in a plain Node.js app started with `node --import`.";

/// The model SDKs: a setup for an app with no agent framework. With a framework of its language, the framework's
/// setup traces the model calls already, and these are left out.
const SDKS: [&Recipe; 4] = [&OPENAI_PY, &ANTHROPIC_PY, &OPENAI_JS, &ANTHROPIC_JS];

/// Any app with an OpenTelemetry SDK: only the environment.
const PLAIN: Recipe = Recipe {
    id: "opentelemetry",
    title: "OpenTelemetry SDK",
    language: "any",
    tested: true,
    // Not the words of the docs: two facts of the guide, which `every_setup_is_in_the_docs` checks there.
    tested_note: "Run: a Python app started with opentelemetry-instrument (https://docs.magpiedb.com/guides/opentelemetry, the tab \"Python, no framework\"), and the OpenTelemetry JS exporters (protobuf, JSON and gRPC) are tested with the key and CA variables (crates/server/e2e/).",
    install: None,
    env: &[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318"), ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf")],
    code: None,
    notes: &["Most OpenTelemetry SDKs read these environment variables. They are enough only for an app that makes spans already: an OpenTelemetry SDK with an OTLP exporter, and spans of its model calls (an instrumentation, or spans by hand). An app that only calls a model's SDK makes none: see the setups of the OpenAI and Anthropic SDKs: https://docs.magpiedb.com/guides/openai-anthropic"],
    source: GUIDE,
    docs: Some("https://opentelemetry.io/docs/languages/sdk-configuration/otlp-exporter/"),
};

/// Every setup, in the order of the README, then the model SDKs.
const RECIPES: [&Recipe; 10] = [&OPENAI_AGENTS, &VERCEL_AI, &LANGCHAIN, &LLAMAINDEX, &MASTRA, &PLAIN, &OPENAI_PY, &ANTHROPIC_PY, &OPENAI_JS, &ANTHROPIC_JS];

/// With `--auth keys`: the key in a header. With an https address: the CA of the server's certificate.
const KEY_ENV: (&str, &str) = ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer%20mgp_...");
const CA_ENV: (&str, &str) = ("OTEL_EXPORTER_OTLP_CERTIFICATE", "ca.pem");
const KEY_NOTE: &str = "With API keys, add the header to each exporter (`authorization: Bearer mgp_...`), or set `OTEL_EXPORTER_OTLP_HEADERS=\"authorization=Bearer%20mgp_...\"`. mgp_...: a key with the write right (make one where the server runs: magpie-server keygen --rights write --keys-file keys.jsonl). The check line runs the doctor, which also reads its test span back: its MAGPIE_KEY needs read,write (keygen --rights read,write), or give a key with read in MAGPIE_READ_KEY.";
const CA_NOTE: &str = "OTEL_EXPORTER_OTLP_CERTIFICATE: the CA that signed the server's certificate; not needed for a certificate of a public CA.";

pub struct Options {
    pub dir: std::path::PathBuf,
    /// The OTLP/HTTP address of the server, as `doctor::url` makes it.
    pub url: String,
    /// The server has `--auth keys`.
    pub keys: bool,
}

/// A file of the folder that names a language.
#[derive(Debug, Serialize)]
pub struct FileFound {
    pub file: &'static str,
    pub language: &'static str,
    /// The file could not be read as it should: why. The setup goes on without its packages.
    pub problem: Option<String>,
}

/// A package of the project that names a framework.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameworkFound {
    pub framework: &'static str,
    pub package: String,
    /// What the file asks for (`^7.0.0`, `>=1.0`), as written. Empty: no version.
    pub version_spec: String,
    pub file: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Env {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub id: &'static str,
    pub title: &'static str,
    pub language: &'static str,
    pub tested: bool,
    pub tested_note: &'static str,
    pub install: Option<String>,
    pub env: Vec<Env>,
    pub code: Option<String>,
    pub code_language: Option<&'static str>,
    pub notes: Vec<String>,
    pub source: &'static str,
    pub docs: Option<&'static str>,
}

/// The answer of the command; `--json` prints it as it is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub dir: String,
    pub url: String,
    pub files: Vec<FileFound>,
    pub frameworks: Vec<FrameworkFound>,
    pub setups: Vec<Setup>,
    pub notes: Vec<String>,
    /// The command that checks the server after the setup.
    pub check: String,
}

/// A package name as PEP 503 compares them: lower case, and each run of `-`, `_` and `.` is one `-`.
fn normalize(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// The package name at the start of a requirement (`langchain[openai]>=1.0` -> `langchain`, `[openai]>=1.0`).
fn requirement(s: &str) -> Option<(String, String)> {
    let s = s.trim();
    let end = s.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))).unwrap_or(s.len());
    let name = &s[..end];
    name.starts_with(|c: char| c.is_ascii_alphanumeric()).then(|| (normalize(name), s[end..].trim().to_owned()))
}

/// `requirements.txt`: the name at the start of each line (no comments, no option lines such as `-r`).
fn requirements_txt(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| requirement(l.split('#').next().unwrap_or(""))).collect()
}

/// `pyproject.toml`, without a TOML reader: each quoted string (`"langchain>=1.0"` in `[project] dependencies`) and
/// each key of a `key = value` line (`langchain = "^1.0"` in `[tool.poetry.dependencies]`) as a requirement. Only
/// the names of known frameworks are looked at, so the other strings do no harm; the line `name = ...` is the
/// project's own name and is left out.
fn pyproject_toml(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('[') && !line.contains('"') && !line.contains('\'') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().trim_matches(['"', '\'']);
            if key == "name" {
                continue;
            }
            if key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !key.is_empty() {
                out.push((normalize(key), value.trim().to_owned()));
            }
        }
        for (i, part) in line.split(['"', '\'']).enumerate() {
            if i % 2 == 1 {
                out.extend(requirement(part));
            }
        }
    }
    out
}

/// The framework of a Python package.
fn python_framework(name: &str) -> Option<&'static Recipe> {
    match name {
        "openai-agents" => Some(&OPENAI_AGENTS),
        "langchain" | "langgraph" | "langsmith" => Some(&LANGCHAIN),
        n if n.starts_with("langchain-") || n.starts_with("langgraph-") => Some(&LANGCHAIN),
        "llama-index" => Some(&LLAMAINDEX),
        n if n.starts_with("llama-index-") => Some(&LLAMAINDEX),
        "openai" => Some(&OPENAI_PY),
        "anthropic" => Some(&ANTHROPIC_PY),
        _ => None,
    }
}

/// The framework of an npm package.
fn node_framework(name: &str) -> Option<&'static Recipe> {
    match name {
        "ai" => Some(&VERCEL_AI),
        n if n.starts_with("@mastra/") => Some(&MASTRA),
        "openai" => Some(&OPENAI_JS),
        "@anthropic-ai/sdk" => Some(&ANTHROPIC_JS),
        _ => None,
    }
}

/// `package.json`: the names in `dependencies`, `devDependencies`, `peerDependencies` and `optionalDependencies`.
fn package_json(text: &str) -> Result<Vec<(String, String)>, String> {
    let v = magpiedb::internals::plain_json(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let mut out = Vec::new();
    for field in ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"] {
        if let Some(deps) = v.get(field).and_then(Value::as_object) {
            out.extend(deps.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned())));
        }
    }
    Ok(out)
}

/// A file of the folder, if it is there. Err: it is there and cannot be read.
fn read(dir: &Path, name: &str) -> Option<Result<String, String>> {
    let path = dir.join(name);
    path.is_file().then(|| std::fs::read_to_string(&path).map_err(|e| e.to_string()))
}

/// Looks at the folder and makes the report. Err: the folder cannot be read.
pub fn run(o: &Options) -> Result<Report, String> {
    if !o.dir.is_dir() {
        return Err(format!("--dir {}: not a folder", o.dir.display()));
    }
    let dir = std::fs::canonicalize(&o.dir).map_err(|e| format!("--dir {}: {e}", o.dir.display()))?;
    let mut files = Vec::new();
    let mut frameworks: Vec<FrameworkFound> = Vec::new();
    let mut found = |file: &'static str, packages: Vec<(String, String)>, framework: fn(&str) -> Option<&'static Recipe>| {
        for (name, spec) in packages {
            if let Some(r) = framework(&name) {
                if !frameworks.iter().any(|f| f.framework == r.id && f.package == name) {
                    frameworks.push(FrameworkFound { framework: r.id, package: name, version_spec: spec, file });
                }
            }
        }
    };
    let mut languages = Vec::new();
    let mut look = |file: &'static str, language: &'static str, parse: fn(&str) -> Result<Vec<(String, String)>, String>, framework: fn(&str) -> Option<&'static Recipe>| {
        let Some(text) = read(&dir, file) else { return };
        if !languages.contains(&language) {
            languages.push(language);
        }
        match text.and_then(|t| parse(&t)) {
            Ok(packages) => {
                found(file, packages, framework);
                files.push(FileFound { file, language, problem: None });
            }
            Err(e) => files.push(FileFound { file, language, problem: Some(e) }),
        }
    };
    look("package.json", "javascript", package_json, node_framework);
    look("pyproject.toml", "python", |t| Ok(pyproject_toml(t)), python_framework);
    look("requirements.txt", "python", |t| Ok(requirements_txt(t)), python_framework);
    look("Cargo.toml", "rust", |_| Ok(Vec::new()), |_| None);

    let mut setups = Vec::new();
    let is_sdk = |id: &str| SDKS.iter().any(|r| r.id == id);
    // A Next.js app (review of ANU-96): the SDK setups of JavaScript start the app with `node --import`, which Next.js
    // does not use.
    let next_js = matches!(read(&dir, "package.json"), Some(Ok(t)) if package_json(&t).is_ok_and(|p| p.iter().any(|(n, _)| n == "next")));
    for r in RECIPES {
        if frameworks.iter().any(|f| f.framework == r.id) && !is_sdk(r.id) {
            setups.push(setup(r, r.language, o));
        }
    }
    // A model SDK (ANU-96): its setup when the language has no agent framework; else a note.
    let mut covered = Vec::new();
    let framed: Vec<&str> = setups.iter().map(|s| s.language).collect();
    for r in SDKS {
        let Some(f) = frameworks.iter().find(|f| f.framework == r.id) else { continue };
        if framed.contains(&r.language) {
            covered.push(f.package.clone());
        } else {
            let mut s = setup(r, r.language, o);
            if r.language == "javascript" && next_js {
                s.tested = false;
                s.tested_note = NEXT_JS_NOTE;
                s.notes.insert(0, "This is a Next.js app: Next.js has no start file for `node --import`. It loads OpenTelemetry through an `instrumentation.ts` file with a `register()` function (https://nextjs.org/docs/app/guides/open-telemetry): put the code below in it. Not tested with Next.js.".into());
            }
            setups.push(s);
        }
    }
    // A language with no known framework: the plain OpenTelemetry setup, once.
    let plain: Vec<&str> = languages.iter().copied().filter(|l| !setups.iter().any(|s| s.language == *l)).collect();
    if languages.is_empty() || !plain.is_empty() {
        let language = if plain.len() == 1 { plain[0] } else { "any" };
        let mut s = setup(&PLAIN, language, o);
        if plain.contains(&"python") {
            s.notes.push("A whole app in Python that sends to Magpie this way, run with every answer checked: https://docs.magpiedb.com/guides/opentelemetry (the tab \"Python, no framework\").".into());
        }
        if plain.contains(&"javascript") {
            s.notes.push("The tested JavaScript code: crates/server/e2e/run.mjs (the OpenTelemetry JS SDK, with the protobuf, JSON and gRPC exporters).".into());
        }
        if plain.contains(&"rust") {
            s.notes.push("Rust: no setup of the OpenTelemetry SDK for Rust is tested with Magpie. Or use the library magpiedb in your app, with no server: https://docs.magpiedb.com/library-quickstart".into());
        }
        setups.push(s);
    }
    let mut notes = Vec::new();
    if files.is_empty() {
        notes.push(format!("No package.json, pyproject.toml, requirements.txt or Cargo.toml in {}: the plain OpenTelemetry setup. Only this folder is read, not its sub-folders: give --dir the folder of the app.", dir.display()));
    }
    if !covered.is_empty() {
        notes.push(format!("{} found too: the setup of the agent framework traces its model calls already. Do not add a setup of the SDK as well.", covered.join(", ")));
    }
    if setups.iter().filter(|s| s.id != PLAIN.id && !is_sdk(s.id)).count() > 1 {
        notes.push("More than one framework was found: use the setup of the one that runs your agents.".into());
    }
    if o.keys {
        notes.push(KEY_NOTE.into());
    }
    if o.url.starts_with("https://") {
        notes.push(CA_NOTE.into());
    }
    let check = if o.keys { format!("MAGPIE_KEY=mgp_... magpie-server doctor --url {}", o.url) } else { format!("magpie-server doctor --url {}", o.url) };
    let check = if o.url.starts_with("https://") { format!("{check} --ca ca.pem") } else { check };
    Ok(Report { dir: dir.display().to_string(), url: o.url.clone(), files, frameworks, setups, notes, check })
}

/// A recipe for the address of `o`, with the key and CA variables it needs.
fn setup(r: &Recipe, language: &'static str, o: &Options) -> Setup {
    let at = |s: &str| s.replace(DEFAULT_URL, &o.url);
    let mut env: Vec<Env> = r.env.iter().map(|(n, v)| Env { name: (*n).into(), value: at(v) }).collect();
    if o.keys {
        env.push(Env { name: KEY_ENV.0.into(), value: KEY_ENV.1.into() });
    }
    if o.url.starts_with("https://") {
        env.push(Env { name: CA_ENV.0.into(), value: CA_ENV.1.into() });
    }
    Setup {
        id: r.id,
        title: r.title,
        language,
        tested: r.tested,
        tested_note: r.tested_note,
        install: r.install.map(str::to_owned),
        env,
        code: r.code.map(|(_, c)| at(c)),
        code_language: r.code.map(|(l, _)| l),
        notes: r.notes.iter().map(|n| (*n).to_owned()).collect(),
        source: r.source,
        docs: r.docs,
    }
}

/// `NAME=value` for a shell: the value in double quotes when it has more than letters, digits and `_./:-`.
fn assign(name: &str, value: &str) -> String {
    if value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '-')) {
        format!("{name}={value}")
    } else {
        format!("{name}=\"{value}\"")
    }
}

fn language_name(l: &str) -> &str {
    match l {
        "javascript" => "JavaScript or TypeScript",
        "python" => "Python",
        "rust" => "Rust",
        _ => "any language",
    }
}

/// The report in short lines, for a person.
pub fn human(r: &Report) -> String {
    let mut out = format!("magpie-server setup: {} (this command only prints; it changes no file)\n", r.dir);
    if r.files.is_empty() {
        out.push_str("Found: no project file.\n");
    }
    for f in &r.files {
        let problem = f.problem.as_ref().map_or(String::new(), |p| format!(" (cannot read it: {p})"));
        let named: Vec<String> = r.frameworks.iter().filter(|x| x.file == f.file).map(|x| format!("{} {}", x.package, x.version_spec).trim_end().to_owned()).collect();
        let named = if named.is_empty() { String::new() } else { format!(": {}", named.join(", ")) };
        out.push_str(&format!("Found: {} ({}){named}{problem}\n", f.file, language_name(f.language)));
    }
    for s in &r.setups {
        let tested = if s.tested { "tested" } else { "NOT tested" };
        out.push_str(&format!("\n== {} ({}; {tested}) ==\n", s.title, language_name(s.language)));
        out.push_str(&format!("{}\n", s.tested_note));
        if let Some(i) = &s.install {
            out.push_str(&format!("Install:\n  {i}\n"));
        }
        // The variables of the docs on one line, as there; the ones for keys and TLS each on a line of its own.
        let (own, extra): (Vec<&Env>, Vec<&Env>) = s.env.iter().partition(|e| e.name != KEY_ENV.0 && e.name != CA_ENV.0);
        if !s.env.is_empty() {
            out.push_str("Environment:\n");
            if !own.is_empty() {
                out.push_str(&format!("  export {}\n", own.iter().map(|e| assign(&e.name, &e.value)).collect::<Vec<_>>().join(" ")));
            }
            for e in extra {
                out.push_str(&format!("  export {}\n", assign(&e.name, &e.value)));
            }
        }
        if let (Some(code), Some(l)) = (&s.code, s.code_language) {
            out.push_str(&format!("Code ({l}):\n{code}\n"));
        }
        for n in &s.notes {
            out.push_str(&format!("Note: {n}\n"));
        }
        out.push_str(&format!("From: {}{}\n", s.source, s.docs.map_or(String::new(), |d| format!("; {d}"))));
    }
    out.push('\n');
    for n in &r.notes {
        out.push_str(&format!("Note: {n}\n"));
    }
    out.push_str(&format!("Then check the server: {}\n", r.check));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each setup is in its doc word for word: the install line, the variables as one line, the code, the words
    /// about its test and the link. A setup that is changed in the docs (after a run) must be changed here too.
    #[test]
    fn every_setup_is_in_the_docs() {
        let readme = include_str!("../docs/reference.md");
        let guide = include_str!("../../../docs/guide/opentelemetry.md");
        // The page of the docs site has its code blocks in lists and tabs too: compared with no indent.
        let flat = |t: &str| t.lines().map(str::trim_start).collect::<Vec<_>>().join("\n");
        let agent_setup = flat(include_str!("../../../docs-site/agent-setup.mdx"));
        // The two facts of the plain setup's note.
        assert!(guide.contains("opentelemetry-instrument python agent.py"));
        assert!(guide.contains("The OpenTelemetry JS exporters (protobuf, JSON and gRPC) are tested this way, with a key and TLS (`crates/server/e2e/`)."));
        for r in RECIPES {
            let doc = match r.source {
                README => readme,
                AGENT_SETUP => &agent_setup,
                _ => guide,
            };
            let mut parts: Vec<String> = if r.source != GUIDE { vec![r.tested_note.to_owned()] } else { Vec::new() };
            parts.extend(r.install.map(str::to_owned));
            parts.extend(r.code.map(|(_, c)| c.to_owned()));
            if !r.env.is_empty() {
                parts.push(r.env.iter().map(|(n, v)| assign(n, v)).collect::<Vec<_>>().join(" "));
            }
            if let Some(d) = r.docs.filter(|_| r.source != GUIDE) {
                parts.push(d.to_owned());
            }
            for p in parts {
                // The setup page has an `export` line for each setting, the README all of them on one line.
                let p = match r.source == AGENT_SETUP {
                    true if p.starts_with("OTEL_") => p.replace(" OTEL_", "\nexport OTEL_"),
                    true => flat(&p),
                    false => p,
                };
                assert!(doc.contains(&p), "{}: not in {}: {p}", r.id, r.source);
            }
        }
        for (n, v) in [KEY_ENV, CA_ENV] {
            assert!(guide.contains(&assign(n, v)), "{n}");
        }
        assert!(readme.contains(KEY_NOTE.split(" mgp_...: ").next().unwrap()), "the key note");
    }

    #[test]
    fn python_requirements_are_found_by_name() {
        let req = "# tools\nlangchain-openai>=0.3  # the model\n-r other.txt\nOpenAI_Agents==0.4\n\nrequests\n";
        let names: Vec<String> = requirements_txt(req).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["langchain-openai", "openai-agents", "requests"]);
        let pyproject = "[project]\nname = \"langchain-demo\"\ndependencies = [\n  \"langgraph>=1.0\",\n  'httpx',\n]\n[tool.poetry.dependencies]\nopenai-agents = \"^0.4\"\n";
        let names: Vec<String> = pyproject_toml(pyproject).into_iter().map(|(n, _)| n).collect();
        assert!(names.contains(&"langgraph".into()) && names.contains(&"openai-agents".into()) && names.contains(&"httpx".into()), "{names:?}");
        assert!(!names.contains(&"langchain-demo".into()), "the project's own name: {names:?}");
    }

    #[test]
    fn shell_values_are_quoted_as_in_the_docs() {
        assert_eq!(assign("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318"), "OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318");
        assert_eq!(assign(KEY_ENV.0, KEY_ENV.1), "OTEL_EXPORTER_OTLP_HEADERS=\"authorization=Bearer%20mgp_...\"");
    }
}
