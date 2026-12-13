//! `magpie-server setup` on small project folders: each framework of the docs is found from its project file, a
//! project with none gets the plain OpenTelemetry setup, and the folder is the same after the run (it writes no file).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

/// Runs `magpie-server setup <args>`: the exit code, stdout and stderr.
fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_magpie-server")).arg("setup").args(args).stdin(Stdio::null()).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Every file under `dir` with its bytes and its time of change.
fn snapshot(dir: &Path) -> BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            out.insert(e.path().display().to_string(), (if m.is_dir() { Vec::new() } else { std::fs::read(e.path()).unwrap() }, m.modified().unwrap()));
            if m.is_dir() {
                todo.push(e.path());
            }
        }
    }
    out
}

/// A folder with `files`, and the `--json` report of `setup --dir <it> <args>`. The folder must be the same after.
fn setup(files: &[(&str, &str)], args: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let before = snapshot(dir.path());
    let all: Vec<&str> = ["--dir", dir.path().to_str().unwrap(), "--json"].into_iter().chain(args.iter().copied()).collect();
    let (code, out, err) = run(&all);
    assert_eq!(code, Some(0), "{files:?}: {err}");
    assert_eq!(snapshot(dir.path()), before, "{files:?}: setup changed the folder");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("not JSON ({e}): {out}"))
}

fn ids(r: &Value) -> Vec<&str> {
    r["setups"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect()
}

fn env(s: &Value) -> Vec<String> {
    s["env"].as_array().unwrap().iter().map(|e| format!("{}={}", e["name"].as_str().unwrap(), e["value"].as_str().unwrap())).collect()
}

/// Each framework of the README, from the file its project names it in, with the setup of the README.
#[test]
fn each_framework_is_found_from_its_project_file() {
    let r = setup(&[("package.json", r#"{"name": "my-app", "dependencies": {"ai": "^7.0.0", "zod": "^4"}}"#)], &[]);
    assert_eq!(ids(&r), ["vercel-ai-sdk"]);
    assert_eq!(r["frameworks"][0]["package"], "ai");
    assert_eq!(r["frameworks"][0]["versionSpec"], "^7.0.0");
    assert_eq!(r["files"][0]["language"], "javascript");
    let s = &r["setups"][0];
    assert_eq!(s["tested"], true);
    assert_eq!(s["install"], "npm install ai @ai-sdk/otel @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto");
    assert_eq!(env(s), ["OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318"]);
    assert!(s["code"].as_str().unwrap().contains("registerTelemetry(new OpenTelemetry())") && s["codeLanguage"] == "js");
    assert_eq!(r["check"], "magpie-server doctor --url http://127.0.0.1:4318");

    let r = setup(&[("package.json", r#"{"devDependencies": {"@mastra/core": "1.2.0"}}"#)], &[]);
    assert_eq!(ids(&r), ["mastra"]);
    let s = &r["setups"][0];
    assert_eq!(s["tested"], true);
    assert!(s["testedNote"].as_str().unwrap().contains("@mastra/core"));
    let code = s["code"].as_str().unwrap();
    assert!(code.contains("new OtelExporter") && code.contains("http://127.0.0.1:4318/v1/traces"));
    assert!(code.contains("metadataMapping: { userId: 'user.id' }"));
    assert!(s["notes"]
        .to_string()
        .contains("await mastra.observability.flush()"));

    let r = setup(&[("requirements.txt", "# the agents\nOpenAI_Agents==0.4.1\nhttpx\n")], &[]);
    assert_eq!(ids(&r), ["openai-agents"]);
    assert_eq!(r["frameworks"][0]["package"], "openai-agents");
    assert_eq!(r["setups"][0]["tested"], true);
    assert!(r["setups"][0]["notes"].to_string().contains("provider.shutdown()"));
    assert!(r["setups"][0]["install"].as_str().unwrap().starts_with("pip install openai-agents openinference-instrumentation-openai-agents"));

    let r = setup(&[("pyproject.toml", "[project]\nname = \"support-bot\"\ndependencies = [\n  \"langgraph>=1.0\",\n  \"httpx\",\n]\n")], &[]);
    assert_eq!(ids(&r), ["langchain"]);
    let s = &r["setups"][0];
    assert_eq!(s["tested"], true);
    assert_eq!(env(s), ["LANGSMITH_OTEL_ENABLED=true", "LANGSMITH_TRACING=true", "LANGSMITH_OTEL_ONLY=true"]);
    assert!(s["code"].as_str().unwrap().contains("OTLPSpanExporter(endpoint=\"http://127.0.0.1:4318/v1/traces\")"));

    // The LangChain setup waits for LangSmith's spans before it sends them (2026-12-06: without the wait, 0 spans).
    let code = s["code"].as_str().unwrap();
    assert!(code.find("wait_for_all_tracers()\n").unwrap() < code.find("provider.force_flush()").unwrap(), "{code}");

    let r = setup(&[("requirements.txt", "llama-index-core==0.14.26\nllama-index-llms-openai\n")], &[]);
    assert_eq!(ids(&r), ["llamaindex"]);
    assert_eq!(r["setups"][0]["tested"], true);
    assert!(r["setups"][0]["code"].as_str().unwrap().contains("LlamaIndexInstrumentor().instrument(tracer_provider=provider)"));

    // Poetry's table of dependencies.
    let r = setup(&[("pyproject.toml", "[tool.poetry.dependencies]\npython = \"^3.12\"\nlangchain-openai = \"^0.3\"\n")], &[]);
    assert_eq!(ids(&r), ["langchain"]);

    // Two frameworks in one folder: both setups, and a note to pick one.
    let r = setup(&[("package.json", r#"{"dependencies": {"ai": "7.0.0"}}"#), ("requirements.txt", "langchain\n")], &[]);
    assert_eq!(ids(&r), ["vercel-ai-sdk", "langchain"]);
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("More than one framework")));
}

/// A project with no framework of the docs, a Rust project, an empty folder and a broken package.json: the plain
/// OpenTelemetry setup (the environment only), with a pointer to the tested code of its language.
#[test]
fn another_project_gets_the_plain_setup() {
    let plain = ["OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318", "OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf"];
    let r = setup(&[("requirements.txt", "requests\nhttpx\n")], &[]);
    assert_eq!(ids(&r), ["opentelemetry"]);
    let s = &r["setups"][0];
    assert_eq!((s["language"].as_str(), s["install"].is_null(), s["code"].is_null()), (Some("python"), true, true));
    assert_eq!(env(s), plain);
    assert!(s["notes"].to_string().contains("https://docs.magpiedb.com/guides/opentelemetry"));
    assert!(r["frameworks"].as_array().unwrap().is_empty());

    let r = setup(&[("Cargo.toml", "[package]\nname = \"agent\"\n")], &[]);
    assert_eq!(ids(&r), ["opentelemetry"]);
    assert_eq!(r["setups"][0]["language"], "rust");
    assert!(r["setups"][0]["notes"].to_string().contains("magpiedb"));

    let r = setup(&[], &[]);
    assert_eq!(ids(&r), ["opentelemetry"]);
    assert_eq!(r["setups"][0]["language"], "any");
    assert!(r["files"].as_array().unwrap().is_empty());
    assert!(r["notes"][0].as_str().unwrap().starts_with("No package.json, pyproject.toml, requirements.txt or Cargo.toml"));

    let r = setup(&[("package.json", "{not json")], &[]);
    assert_eq!(ids(&r), ["opentelemetry"]);
    assert!(r["files"][0]["problem"].as_str().unwrap().starts_with("not valid JSON"), "{r:#}");
}

/// An app that calls the OpenAI or Anthropic SDK itself, with no agent framework (ANU-96). Before, it got the plain
/// setup, whose note said "No code change is needed": such an app makes no span, and nothing arrived. Now: the
/// OpenInference setup of its SDK and language, as `docs-site/agent-setup.mdx` writes it.
#[test]
fn an_app_that_calls_a_model_sdk_gets_the_setup_of_its_sdk() {
    let r = setup(&[("requirements.txt", "requests\nopenai>=1.0\n")], &[]);
    assert_eq!(ids(&r), ["openai-python"]);
    assert_eq!(r["frameworks"][0]["package"], "openai");
    let s = &r["setups"][0];
    assert_eq!(s["tested"], true);
    assert_eq!(s["install"], "pip install openinference-instrumentation-openai opentelemetry-distro opentelemetry-exporter-otlp");
    assert_eq!(
        env(s),
        ["OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318", "OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf", "OTEL_SERVICE_NAME=my-app", "OTEL_METRICS_EXPORTER=none", "OTEL_LOGS_EXPORTER=none"]
    );
    assert_eq!(s["code"], "opentelemetry-instrument python app.py");
    assert!(!r.to_string().contains("No code change is needed"), "{r:#}");

    let r = setup(&[("pyproject.toml", "[project]\nname = \"bot\"\ndependencies = [\"anthropic>=0.40\"]\n")], &[]);
    assert_eq!(ids(&r), ["anthropic-python"]);
    assert!(r["setups"][0]["install"].as_str().unwrap().contains("openinference-instrumentation-anthropic"));

    let r = setup(&[("package.json", r#"{"dependencies": {"openai": "^7.0.0"}}"#)], &[]);
    assert_eq!(ids(&r), ["openai-js"]);
    let s = &r["setups"][0];
    assert!(s["code"].as_str().unwrap().contains("openai.manuallyInstrument(OpenAI)") && s["codeLanguage"] == "js", "{s:#}");
    assert_eq!(env(s), ["OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318"]);

    let r = setup(&[("package.json", r#"{"dependencies": {"@anthropic-ai/sdk": "^1.0.0"}}"#)], &[]);
    assert_eq!(ids(&r), ["anthropic-js"]);

    // A Next.js app has no start file for `node --import`: Next.js loads OpenTelemetry through `instrumentation.ts`.
    // The setup says so and is not called tested (review of ANU-96).
    let r = setup(&[("package.json", r#"{"dependencies": {"next": "16.0.0", "openai": "^7.0.0"}}"#)], &[]);
    assert_eq!(ids(&r), ["openai-js"]);
    let s = &r["setups"][0];
    assert_eq!(s["tested"], false, "{s:#}");
    assert!(s["notes"].to_string().contains("Next.js") && s["notes"].to_string().contains("instrumentation.ts"), "{s:#}");

    // Both SDKs in one app: both setups (each traces its own calls), and no note to pick one.
    let r = setup(&[("requirements.txt", "openai\nanthropic\n")], &[]);
    assert_eq!(ids(&r), ["openai-python", "anthropic-python"]);
    assert!(!r["notes"].to_string().contains("More than one framework"), "{r:#}");

    // An agent framework traces its model calls itself: its setup only (a second instrumentation of the same call
    // would store each model call twice), with a note.
    let r = setup(&[("requirements.txt", "langchain\nlangchain-openai\nopenai\n")], &[]);
    assert_eq!(ids(&r), ["langchain"]);
    assert!(r["notes"].to_string().contains("openai"), "{r:#}");
    let r = setup(&[("package.json", r#"{"dependencies": {"ai": "7.0.0", "openai": "7.0.0"}}"#)], &[]);
    assert_eq!(ids(&r), ["vercel-ai-sdk"]);
}

/// `--url` goes into the variables and the code; `--auth keys` adds the key header; an https address adds the CA.
#[test]
fn the_address_and_the_key_go_into_the_setup() {
    let r = setup(&[("requirements.txt", "langchain\n")], &["--url", "https://magpie-host:4318", "--auth", "keys"]);
    let s = &r["setups"][0];
    assert!(s["code"].as_str().unwrap().contains("OTLPSpanExporter(endpoint=\"https://magpie-host:4318/v1/traces\")") && !s["code"].as_str().unwrap().contains("127.0.0.1"));
    assert_eq!(
        env(s),
        ["LANGSMITH_OTEL_ENABLED=true", "LANGSMITH_TRACING=true", "LANGSMITH_OTEL_ONLY=true", "OTEL_EXPORTER_OTLP_HEADERS=authorization=Bearer%20mgp_...", "OTEL_EXPORTER_OTLP_CERTIFICATE=ca.pem"]
    );
    assert_eq!(r["check"], "MAGPIE_KEY=mgp_... magpie-server doctor --url https://magpie-host:4318 --ca ca.pem");
    let notes = r["notes"].to_string();
    assert!(notes.contains("keygen --rights write") && notes.contains("public CA"), "{notes}");
    // The check line runs the doctor with MAGPIE_KEY: it reads its span back, so that key needs read,write too.
    assert!(notes.contains("the doctor") && notes.contains("MAGPIE_KEY") && notes.contains("read,write"), "{notes}");

    let r = setup(&[], &["--url", "http://10.0.0.5:4318/v1/traces"]);
    assert_eq!(env(&r["setups"][0]), ["OTEL_EXPORTER_OTLP_ENDPOINT=http://10.0.0.5:4318", "OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf"]);
}

/// For a person: the setup in short lines, the variables as `export` lines a shell takes, and how to check.
#[test]
fn the_human_output_can_be_pasted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("package.json"), r#"{"dependencies": {"ai": "^7.0.0"}}"#).unwrap();
    let (code, out, err) = run(&["--dir", dir.path().to_str().unwrap(), "--auth", "keys"]);
    assert_eq!(code, Some(0), "{err}");
    for want in [
        "it changes no file",
        "Found: package.json (JavaScript or TypeScript): ai ^7.0.0",
        "== Vercel AI SDK (JavaScript or TypeScript; tested) ==",
        "Install:\n  npm install ai @ai-sdk/otel",
        "Environment:\n  export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318\n  export OTEL_EXPORTER_OTLP_HEADERS=\"authorization=Bearer%20mgp_...\"\n",
        "Code (js):\nimport { NodeSDK } from '@opentelemetry/sdk-node'",
        "Then check the server: MAGPIE_KEY=mgp_... magpie-server doctor --url http://127.0.0.1:4318",
    ] {
        assert!(out.contains(want), "{want:?} not in:\n{out}");
    }
}

#[test]
fn setup_help_and_wrong_flags() {
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("usage: magpie-server setup") && out.contains("It writes no file"), "{out}");
    for args in [&["--dir", "/no/such/folder"][..], &["--auth", "trusted-header"], &["--no-such-flag", "1"], &["--url", "magpie-host"]] {
        let (code, out, err) = run(args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
        assert!(err.starts_with("magpie-server: setup: ") && err.trim_end().ends_with("Run `magpie-server setup --help` for every flag."), "{args:?}: {err}");
    }
}

/// The Vercel AI SDK code keeps its Node SDK in a variable and shuts it down at the end: without it a short script
/// stores nothing (customer test of 0.1.0, 2026-12-06: 0 spans in 2 of 2 runs). AI SDK 5 and 6 (no
/// `registerTelemetry` in `ai`) get their own way in a note, which names no version as the project's.
#[test]
fn the_vercel_ai_sdk_code_sends_its_last_spans() {
    let r = setup(&[("package.json", r#"{"dependencies": {"ai": "^6.0.0"}}"#)], &[]);
    let s = &r["setups"][0];
    let code = s["code"].as_str().unwrap();
    assert!(code.contains("const sdk = new NodeSDK(") && code.contains("\nsdk.start()"), "{code}");
    assert!(code.trim_end().ends_with("await sdk.shutdown()   // before a short script ends: it sends the last spans"), "{code}");
    let notes = s["notes"].to_string();
    assert!(notes.contains("AI SDK 5 or 6") && notes.contains("experimental_telemetry: { isEnabled: true }"), "{notes}");
    assert!(!notes.contains("the version of `ai` in package.json"), "{notes}");
}
