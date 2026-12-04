//! The answers of every public call that looks something up by a trace id or a span id (`testdata/id-lookups/cases.json`).
//!
//! Today the store answers them from the word lists of `trace_id`, `span_id` and `tr_id`. Disk step I takes those
//! word lists away (`docs/disk/i-readers.md`): this test, with the same file, must pass after that change as it
//! passes before it. It uses the public API only, so it does not know how an id is found.

use std::collections::BTreeSet;
use std::path::PathBuf;

use magpiedb::*;
use serde_json::{json, Value};

const CASES: &str = include_str!("../../../testdata/id-lookups/cases.json");

/// A folder of this test only, with a random name, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut random = [0u8; 8];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").unwrap(), &mut random).unwrap();
        let dir = std::env::temp_dir().join(format!("magpie-idmap-cases-{:016x}", u64::from_le_bytes(random)));
        std::fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every field that `want` names is equal in `got`; a list has the same length; `{"$len": n}` is a list of n items.
fn same(want: &Value, got: &Value, at: &str) -> std::result::Result<(), String> {
    match (want, got) {
        (Value::Object(w), Value::Array(g)) if w.len() == 1 && w.contains_key("$len") => {
            if w["$len"].as_u64() == Some(g.len() as u64) { Ok(()) } else { Err(format!("{at}: a list of {} items, expected {}", g.len(), w["$len"])) }
        }
        (Value::Object(w), Value::Object(g)) => {
            for (key, value) in w {
                same(value, g.get(key).ok_or_else(|| format!("{at}.{key}: the answer has no such field"))?, &format!("{at}.{key}"))?;
            }
            Ok(())
        }
        (Value::Array(w), Value::Array(g)) => {
            if w.len() != g.len() {
                return Err(format!("{at}: a list of {} items, expected {}: {got}", g.len(), w.len()));
            }
            w.iter().zip(g).enumerate().try_for_each(|(i, (w, g))| same(w, g, &format!("{at}[{i}]")))
        }
        (Value::Number(w), Value::Number(g)) => {
            let (w, g) = (w.as_f64().unwrap(), g.as_f64().unwrap());
            if (w - g).abs() <= 1e-12 { Ok(()) } else { Err(format!("{at}: {g}, expected {w}")) }
        }
        _ if want == got => Ok(()),
        _ => Err(format!("{at}: {got}, expected {want}")),
    }
}

fn typed<T: serde::de::DeserializeOwned>(arg: &Value) -> T {
    serde_json::from_value(arg.clone()).unwrap_or_else(|e| panic!("the argument {arg}: {e}"))
}

fn items<T: serde::de::DeserializeOwned + Send>(list: &Value, what: &str) -> Vec<T> {
    internals::items(&list.to_string(), what).unwrap()
}

fn open(dir: &std::path::Path) -> Store {
    Store::open(dir, Options { commit_interval: None, ..Default::default() }).unwrap()
}

fn answer(store: &Store, call: &str, arg: &Value) -> Result<Value> {
    let text = |key: &str| arg[key].as_str().unwrap_or_else(|| panic!("{call}: the argument has no {key}"));
    Ok(match call {
        "getTrace" => serde_json::to_value(store.get_trace(arg.as_str().unwrap())?).unwrap(),
        "getSpan" => serde_json::to_value(store.get_span(text("traceId"), text("spanId"))?).unwrap(),
        "traceSpans" => serde_json::to_value(store.trace_spans(&typed(arg))?).unwrap(),
        "getScores" => serde_json::to_value(store.get_scores(arg.as_str().unwrap())?).unwrap(),
        "findTraces" => serde_json::to_value(store.find_traces(&typed(arg))?).unwrap(),
        "count" => json!(store.count(&typed(arg))?),
        "search" => serde_json::to_value(store.search_query(&typed(arg))?.spans).unwrap(),
        "findSessions" => serde_json::to_value(store.find_sessions(&typed(arg))?).unwrap(),
        "aggregateScores" => serde_json::to_value(store.aggregate_scores(&typed(arg))?).unwrap(),
        "deleteTraces" => serde_json::to_value(store.delete_traces(&typed(arg))?).unwrap(),
        "counts" => json!({"spans": store.span_count(), "traces": store.trace_count()}),
        other => panic!("the call {other:?} is not known to this test"),
    })
}

#[test]
fn every_lookup_by_id_gives_the_expected_answer() {
    let file = internals::plain_json(CASES).unwrap();
    let scratch = Scratch::new();
    let dir = scratch.0.join("store");
    let mut store = Some(open(&dir));
    let (mut checks, mut failed) = (0, Vec::new());
    let mut sites: BTreeSet<u64> = BTreeSet::new();
    for step in file["steps"].as_array().unwrap() {
        let st = store.as_ref().unwrap();
        if let Some(spans) = step.get("write") {
            st.write(items::<Span>(spans, "span")).unwrap();
        } else if let Some(spans) = step.get("upsert") {
            st.upsert(items::<Span>(spans, "span")).unwrap();
        } else if let Some(many) = step.get("writeMany") {
            let (trace, prefix, from) = (many["traceId"].as_str().unwrap(), many["spanIdPrefix"].as_str().unwrap(), many["startedAt"].as_i64().unwrap());
            let spans = (0..many["spans"].as_i64().unwrap()).map(|i| {
                let mut s = Span::new(trace, format!("{prefix}{i:03}"), if i == 0 { "agent_run" } else { "tool_call" }, from + i);
                s.user_id = many["userId"].as_str().map(str::to_string);
                s.parent_span_id = (i > 0).then(|| format!("{prefix}000"));
                s
            });
            st.write(spans).unwrap();
        } else if let Some(scores) = step.get("writeScores") {
            st.write_scores(items::<Score>(scores, "score")).unwrap();
        } else if step.get("commit").is_some() {
            st.commit().unwrap();
        } else if let Some(trace) = step.get("deleteTrace") {
            st.delete_trace(trace.as_str().unwrap()).unwrap();
        } else if let Some(cutoff) = step.get("dropBefore") {
            st.drop_before(cutoff.as_i64().unwrap()).unwrap();
        } else if step.get("reopen").is_some() {
            store.take().unwrap().close().unwrap();
            store = Some(open(&dir));
        } else {
            let (name, call) = (step["name"].as_str().expect("a check has a name"), step["call"].as_str().expect("a check has a call"));
            checks += 1;
            sites.extend(step["sites"].as_array().unwrap().iter().map(|s| s.as_u64().unwrap()));
            match answer(st, call, &step["arg"]) {
                Ok(got) => failed.extend(same(&step["answer"], &got, call).err().map(|e| format!("{name}\n    {e}"))),
                Err(e) => failed.push(format!("{name}\n    {call} failed: {e}")),
            }
        }
    }
    // The same answers from a store that reads only: another way to open the same files.
    store.take().unwrap().close().unwrap();
    let read_only = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
    let last = file["steps"].as_array().unwrap().iter().rev().take_while(|s| s.get("call").is_some());
    for step in last {
        if step["call"] != "deleteTraces" {
            let got = answer(&read_only, step["call"].as_str().unwrap(), &step["arg"]).unwrap();
            failed.extend(same(&step["answer"], &got, "read-only").err().map(|e| format!("{} (read-only)\n    {e}", step["name"])));
        }
    }
    assert!(failed.is_empty(), "{} of {checks} checks failed:\n{}", failed.len(), failed.join("\n"));
    // Every place of the table of docs/disk/i-readers.md that a public call reaches has a check here.
    let reached: BTreeSet<u64> = (1..=15).chain([19, 23, 24, 25]).chain(27..=32).collect();
    let missing: Vec<&u64> = reached.difference(&sites).collect();
    assert!(checks >= 70 && missing.is_empty(), "{checks} checks; no check names the places {missing:?}");
}
