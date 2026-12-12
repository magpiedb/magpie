//! A store of the published release 0.1.0 opens in this build and gives the same answers (ANU-139, docs/PLAN.md
//! D-R-1). Unlike the `v14-*` fixtures of `fixtures.rs`, which a build of this repo made, every byte and every saved
//! answer here comes from the npm package `magpiedb@0.1.0` as users got it. Made-up data only.
//!
//! - `testdata/stores/v0.1.0-killed`: 33 made-up runs (157 spans) with scores, upserts, deletes by trace, user,
//!   session and filter, a mask policy and a price table; the first half with `pieces` on and a clean close, the rest
//!   with `pieces` off; then three calls that no commit holds, and SIGKILL.
//! - `testdata/stores/v0.1.0-killed.questions.jsonl`: 361 calls, one per line; `.answers.jsonl`: what 0.1.0 answered
//!   on its own copy of the store, line by line.
//!
//! The makers: `results/anu139/scripts/gen.py`, `fixture_make.mjs`, `fixture_questions.py`, `drv.mjs`. These files
//! never change (D255): 0.1.0 is out, and its stores are on the disks of users.

use std::path::{Path, PathBuf};

use magpiedb::{AggregateQuery, DeleteTraces, Durability, Filter, Options, Result, Score, ScoreAggregateQuery, Span, SpanKey, Store};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

mod folder;
use folder::copy_dir;

fn at(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(name)
}

fn lines(name: &str) -> Vec<Value> {
    std::fs::read_to_string(at(name)).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// A copy of the store of 0.1.0 in a new folder: a test never opens the fixture itself.
fn copy(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-release-010-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    copy_dir(&at("v0.1.0-killed"), &d);
    d
}

/// In a build of a later format (today the test feature `test-next-format`) the open upgrades the store first, as the
/// tests of the other fixtures do.
fn opts() -> Options {
    let upgrade = if magpiedb::testing::NEXT_FORMAT { magpiedb::Upgrade::Auto } else { magpiedb::Upgrade::Never };
    Options { commit_interval: None, durability: Durability::Os, upgrade, ..Options::default() }
}

/// One call of a question, by the names of the Node package, which asked 0.1.0.
fn ask(st: &Store, call: &str, arg: &Value) -> std::result::Result<Value, String> {
    fn a<T: DeserializeOwned>(v: &Value) -> std::result::Result<T, String> {
        serde_json::from_str(&v.to_string()).map_err(|e| e.to_string())
    }
    fn o<T: serde::Serialize>(r: Result<T>) -> std::result::Result<Value, String> {
        r.map(|v| serde_json::to_value(v).unwrap()).map_err(|e| e.to_string())
    }
    let id = || arg.as_str().unwrap();
    match call {
        "count" => o(st.count(&a::<Filter>(arg)?)),
        "search" => o(st.search_query(&a(arg)?).map(|l| l.spans)),
        "searchPage" => o(st.search_query(&a(arg)?)),
        "findTraces" => o(st.find_traces(&a(arg)?)),
        "findSessions" => o(st.find_sessions(&a(arg)?)),
        "getSession" => o(st.get_session(id())),
        "getSessionScores" => o(st.get_session_scores(id())),
        "getTrace" => o(st.get_trace(id())),
        "getScores" => o(st.get_scores(id())),
        "traceSpans" => o(st.trace_spans(&a(arg)?)),
        "getSpan" => {
            let k: SpanKey = a(arg)?;
            o(st.get_span(&k.trace_id, &k.span_id))
        }
        "aggregate" => o(st.aggregate_query(&a::<AggregateQuery>(arg)?)),
        "aggregateScores" => o(st.aggregate_scores(&a::<ScoreAggregateQuery>(arg)?)),
        "spanCount" => Ok(json!(st.span_count())),
        "traceCount" => Ok(json!(st.trace_count())),
        "export" | "exportScores" => {
            let ex = if call == "export" { st.export(&a(arg)?) } else { st.export_scores(&a(arg)?) };
            let mut l: Vec<String> = Vec::new();
            for chunk in ex.map_err(|e| e.to_string())? {
                l.extend(chunk.map_err(|e| e.to_string())?.lines().map(String::from));
            }
            if call == "exportScores" {
                l.sort(); // scores come in no promised order
            }
            Ok(json!(l))
        }
        _ => panic!("no call {call}"),
    }
}

/// Equal JSON. A number by its value: JavaScript writes 1.0 as 1.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || ((x.is_f64() || y.is_f64()) && x.as_f64() == y.as_f64()),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, p)| y.get(k).is_some_and(|q| same(p, q))),
        _ => a == b,
    }
}

/// Asks every question and compares with the answers of 0.1.0. `walk`: page by page, each page from the cursor that
/// THIS build gave, and in a second pass from the cursor that 0.1.0 gave (a cursor can outlive an upgrade).
fn check(st: &Store, how: &str) {
    let (questions, answers) = (lines("v0.1.0-killed.questions.jsonl"), lines("v0.1.0-killed.answers.jsonl"));
    assert_eq!((questions.len(), answers.len()), (361, 361));
    let mut wrong = Vec::new();
    for (i, (q, want)) in questions.iter().zip(&answers).enumerate() {
        let (call, arg) = (q["call"].as_str().unwrap(), &q["arg"]);
        let ok = if q["walk"] == true {
            let pages = want["ok"].as_array().unwrap();
            assert!(pages.len() > 2, "question {i} has only {} pages", pages.len());
            let (mut own, mut theirs, mut ok) = (Value::Null, Value::Null, true);
            for page in pages {
                for cursor in [&own, &theirs] {
                    let mut arg = arg.clone();
                    arg["cursor"] = cursor.clone();
                    ok &= same(&ask(st, call, &arg).unwrap(), page);
                }
                let mut arg = arg.clone();
                arg["cursor"] = own;
                own = ask(st, call, &arg).unwrap()["nextCursor"].clone();
                theirs = page["nextCursor"].clone();
            }
            ok && own.is_null()
        } else {
            match ask(st, call, arg) {
                Ok(got) => want.get("ok").is_some_and(|w| same(&got, w)),
                Err(_) => want.get("err").is_some(),
            }
        };
        if !ok {
            wrong.push(format!("question {i}: {q}\n  0.1.0 answered {:.600}\n  this build    {:.600}", want.to_string(), format!("{:?}", ask(st, call, arg))));
        }
    }
    assert!(wrong.is_empty(), "{how}: {} of {} answers are not those of 0.1.0:\n{}", wrong.len(), questions.len(), wrong.iter().take(5).cloned().collect::<Vec<_>>().join("\n"));
}

/// The upgrade of a user: the new build opens the store of 0.1.0 that was killed with writes only in its log, and
/// again after a clean close, and read-only.
#[test]
fn a_killed_store_of_0_1_0_gives_its_answers() -> Result<()> {
    let d = copy("answers");
    let st = Store::open(&d, opts())?;
    check(&st, "the first open");
    st.close()?;
    let st = Store::open(&d, Options { pieces: true, ..opts() })?;
    check(&st, "the second open, with pieces");
    st.close()?;
    let st = Store::open(&d, Options { read_only: true, ..opts() })?;
    check(&st, "a read-only open");
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The new build writes into the store of 0.1.0: the old rows stay as they were, the new ones are there, an old span
/// is replaced, an old trace is deleted, the purge rewrites old files, and a backup holds the same.
#[test]
fn a_store_of_0_1_0_takes_new_writes_a_purge_and_a_backup() -> Result<()> {
    let d = copy("writes");
    let lines_of = |st: &Store| -> Vec<String> {
        let mut l: Vec<String> = ask(st, "export", &json!({})).unwrap().as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
        l.sort();
        l
    };
    let st = Store::open(&d, opts())?;
    let old = lines_of(&st);
    let scores = ask(&st, "exportScores", &json!({})).unwrap();
    let mut x: Span = serde_json::from_str(&old[0]).unwrap();
    let gone: Span = old.iter().map(|l| serde_json::from_str::<Span>(l).unwrap()).find(|s| s.trace_id != x.trace_id).unwrap();
    x.output = "a new text for an old span".into();
    let mut y = Span::new("t-new", "s-new", "agent_run", 1_764_000_000_000);
    y.input = "written by the later build".into();
    st.upsert(vec![x.clone(), y.clone()])?;
    st.write_scores(vec![Score::new("t-new", "quality", 1.0, 1_764_000_000_001)])?;
    assert_eq!(st.delete_traces(&DeleteTraces::TraceIds(vec![gone.trace_id.clone()]))?.traces_deleted, 1);
    st.commit()?;
    let line = |s: &Span| st.export(&Default::default()).unwrap().flat_map(|c| c.unwrap().lines().map(String::from).collect::<Vec<_>>()).find(|l| l.contains(&s.span_id)).unwrap();
    let mut want: Vec<String> = old.iter().filter(|l| serde_json::from_str::<Span>(l).unwrap().trace_id != gone.trace_id && **l != old[0]).cloned().collect();
    want.extend([line(&x), line(&y)]);
    want.sort();
    assert!(line(&x).contains("a new text for an old span"));
    assert_eq!(lines_of(&st), want, "after the writes");
    assert!(st.purge_deleted()?.docs_removed > 0);
    assert_eq!(lines_of(&st), want, "after the purge");
    let copy_to = d.with_extension("backup");
    let _ = std::fs::remove_dir_all(&copy_to);
    #[cfg(unix)]
    assert_eq!(st.backup(&copy_to)?.spans as usize, want.len());
    st.close()?;
    for dir in [&d, &copy_to].into_iter().filter(|d| d.exists()) {
        let st = Store::open(dir, opts())?;
        assert_eq!(lines_of(&st), want, "{}: after a reopen", dir.display());
        let now = ask(&st, "exportScores", &json!({})).unwrap();
        let kept: Vec<&Value> = scores.as_array().unwrap().iter().filter(|l| !l.as_str().unwrap().contains(&gone.trace_id)).collect();
        assert_eq!(now.as_array().unwrap().len(), kept.len() + 1);
        assert!(kept.iter().all(|l| now.as_array().unwrap().contains(l)), "an old score is not there");
        st.close()?;
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}
