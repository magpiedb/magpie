// rsdrv <store> <options JSON: durability, commitInterval, pieces, readOnly> <in.jsonl> <out.jsonl>. One source for the crate 0.1.0 and for the new code.
use magpiedb::*;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

type R = std::result::Result<Value, String>;
fn a<T: DeserializeOwned>(v: &Value) -> std::result::Result<T, String> { serde_json::from_str(&v.to_string()).map_err(|e| e.to_string()) }
fn o<T: Serialize>(r: Result<T>) -> R { r.map_err(|e| e.to_string()).map(|v| serde_json::to_value(v).unwrap()) }

fn call(s: &Store, c: &str, v: &Value) -> R {
    match c {
        "write" => o(s.write(a::<Vec<Span>>(v)?)),
        "upsert" => o(s.upsert(a::<Vec<Span>>(v)?)),
        "writeScores" => o(s.write_scores(a::<Vec<Score>>(v)?)),
        "deleteTraces" => o(s.delete_traces(&a(v)?)),
        "purgeDeleted" => o(s.purge_deleted()),
        "dropBefore" => o(s.drop_before(v.as_i64().unwrap())),
        "commit" => o(s.commit()),
        "search" => o(s.search_query(&a(v)?).map(|l| l.spans)),
        "searchPage" => o(s.search_query(&a(v)?)),
        "count" => o(s.count(&a::<Filter>(v)?)),
        "findTraces" => o(s.find_traces(&a(v)?)),
        "findSessions" => o(s.find_sessions(&a(v)?)),
        "getSession" => o(s.get_session(v.as_str().unwrap())),
        "getTrace" => o(s.get_trace(v.as_str().unwrap())),
        "getScores" => o(s.get_scores(v.as_str().unwrap())),
        "getSessionScores" => o(s.get_session_scores(v.as_str().unwrap())),
        "traceSpans" => o(s.trace_spans(&a(v)?)),
        "getSpan" => { let k: SpanKey = a(v)?; o(s.get_span(&k.trace_id, &k.span_id)) }
        "aggregate" => o(s.aggregate_query(&a::<AggregateQuery>(v)?)),
        "aggregateScores" => o(s.aggregate_scores(&a::<ScoreAggregateQuery>(v)?)),
        "spanCount" => Ok(json!(s.span_count())),
        "traceCount" => Ok(json!(s.trace_count())),
        "segmentCount" => Ok(json!(s.segment_count())),
        "export" | "exportScores" => {
            let mut l: Vec<String> = Vec::new();
            let e = if c == "export" { s.export(&a(v)?) } else { s.export_scores(&a(v)?) }.map_err(|e| e.to_string())?;
            for chunk in e { l.extend(chunk.map_err(|e| e.to_string())?.lines().map(String::from)); }
            if c == "exportScores" { l.sort(); }
            Ok(json!(l))
        }
        _ => panic!("no call {c}"),
    }
}

fn main() {
    let p: Vec<String> = std::env::args().collect();
    let x: Value = serde_json::from_str(&p[2]).unwrap();
    let d = Options::default();
    let opts = Options {
        durability: match x["durability"].as_str() { Some("none") => Durability::None, Some("os") => Durability::Os, _ => Durability::Disk },
        commit_interval: if x.get("commitInterval").is_some_and(Value::is_null) { None } else { d.commit_interval },
        pieces: x["pieces"].as_bool().unwrap_or(false), read_only: x["readOnly"].as_bool().unwrap_or(false), ..d
    };
    let s = Store::open(&p[1], opts).unwrap_or_else(|e| { eprintln!("open: {e}"); std::process::exit(3) });
    let mut out = std::io::BufWriter::new(std::fs::File::create(&p[4]).unwrap());
    for line in std::io::BufReader::new(std::fs::File::open(&p[3]).unwrap()).lines() {
        let q: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let (c, v) = (q["call"].as_str().unwrap(), &q["arg"]);
        let r = if q["walk"] == true {
            let (mut pages, mut v) = (Vec::new(), v.clone());
            loop {
                let pg = call(&s, c, &v).unwrap_or_else(|e| json!({ "err": e }));
                let cur = pg["nextCursor"].clone();
                pages.push(pg);
                if cur.is_null() || pages.len() == 200 { break }
                v["cursor"] = cur;
            }
            Ok(json!(pages))
        } else { call(&s, c, v) };
        writeln!(out, "{}", match r { Ok(v) => json!({ "ok": v }), Err(e) => json!({ "err": e }) }).unwrap();
    }
    s.close().unwrap();
}
