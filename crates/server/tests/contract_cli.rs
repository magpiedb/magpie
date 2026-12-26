//! `magpie-server contract`: local read-only check, exit codes, and a folder that does not exist is not created.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use magpiedb::{Durability, Options, Span, Status, Store};

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-contract-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = server().args(args).stdin(Stdio::null()).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn store_with_failure(dir: &PathBuf) {
    let st = Store::open(dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let mut s = Span::new("t1", "tl1", "tool_call", 10);
    s.ended_at = Some(20);
    s.status = Status::Error;
    st.write(vec![s, Span::new("t2", "r2", "agent_run", 30)]).unwrap();
    st.commit().unwrap();
    st.close().unwrap();
}

#[test]
fn help_exits_0_and_a_bad_flag_exits_2() {
    let (code, out, _) = run(&["contract", "--help"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("usage: magpie-server contract"), "{out}");
    let (code, _, err) = run(&["contract", "check", "--dir", "x"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("--file"), "{err}");
}

#[test]
fn local_check_exits_by_the_verdict_and_creates_no_folder() {
    let dir = temp("local");
    let store = dir.join("store");
    store_with_failure(&store);
    let fail = dir.join("fail.json");
    std::fs::write(&fail, r#"{"version":1,"scope":{},"mode":"forbid","predicate":{"steps":[{"span":{"kind":"tool_call","hasError":true}}]}}"#).unwrap();
    let (code, out, err) = run(&["contract", "check", "--file", fail.to_str().unwrap(), "--dir", store.to_str().unwrap(), "--json"]);
    assert_eq!(code, Some(1), "{err} {out}");
    assert!(out.ends_with('\n') && out.contains("\"verdict\":\"FAIL\""), "{out}");

    let pass = dir.join("pass.json");
    std::fs::write(&pass, r#"{"version":1,"scope":{"traceId":"t2"},"mode":"forbid","predicate":{"steps":[{"span":{"kind":"tool_call","hasError":true}}]}}"#).unwrap();
    let (code, out, err) = run(&["contract", "check", "--file", pass.to_str().unwrap(), "--dir", store.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{err} {out}");
    assert!(out.starts_with("PASS\n"), "{out}");

    let unknown = dir.join("unknown.json");
    std::fs::write(&unknown, r#"{"version":1,"scope":{"traceId":"nobody"},"mode":"forbid","predicate":{"steps":[{"span":{"kind":"tool_call"}}]}}"#).unwrap();
    let (code, out, err) = run(&["contract", "check", "--file", unknown.to_str().unwrap(), "--dir", store.to_str().unwrap()]);
    assert_eq!(code, Some(2), "{err} {out}");
    assert!(out.starts_with("UNKNOWN\n"), "{out}");

    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"version":2,"scope":{},"mode":"forbid","predicate":{"steps":[{"span":{}}]}}"#).unwrap();
    let (code, out, err) = run(&["contract", "check", "--file", bad.to_str().unwrap(), "--dir", store.to_str().unwrap()]);
    assert_eq!(code, Some(2), "{err}");
    assert!(out.is_empty() && err.contains("version must be 1"), "{err}");

    let missing = dir.join("no-such-store");
    let (code, _, err) = run(&["contract", "check", "--file", fail.to_str().unwrap(), "--dir", missing.to_str().unwrap()]);
    assert_eq!(code, Some(3), "{err}");
    assert!(!missing.exists(), "a missing store must not be created");
    std::fs::remove_dir_all(dir).unwrap();
}
