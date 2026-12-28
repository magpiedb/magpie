//! The commands of the S3 prototype (Linear ANU-18, ANU-25, docs/S3.md), on the library that `magpie-server --s3`
//! uses (`magpie_s3`, ANU-67). Every reader checks that its answers are the same as local.
//!
//! ```text
//! magpie-s3 push  <store-dir> <prefix>                          a CLOSED store: its files, then a manifest
//! magpie-s3 live  <prefix> <cache-dir> <new-store> [commits]    a writer uploads each commit point (Store::on_commit);
//!                                                               a reader on S3 refreshes and checks each commit it sees
//! magpie-s3 pull  <prefix> <cache-dir> <local-store>            whole files: download, Store::open read-only, query
//! magpie-s3 lazy  <prefix> <cache-dir> <local-store> [block-kb] ranges: Store::open_on two folders that read S3
//! magpie-s3 cas   <prefix>                                      conditional PUT (If-None-Match, If-Match) works?
//! magpie-s3 proxy <listen> <upstream> <delay-ms>                TCP proxy, adds delay-ms to each request
//! ```
//!
//! The layout in the bucket, the manifest, the lease and the cleanup: `lib.rs`. `push` and `live` leave the note
//! and the lock of a writer in the store folder (`s3-writer.json`, `s3-writer.lock`).
//!
//! Bucket and keys come from the environment (object_store `AmazonS3Builder::from_env`): AWS_ENDPOINT,
//! AWS_ALLOW_HTTP, AWS_BUCKET, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION.
//! The answers are checked against `<local-store>`, the same store on local disk. Exit 1 if any differs.
//! The text needles are the ones `bench/scale` plants (bench/scale/src/gen.rs); `live` plants them too.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use magpie_s3::{prepare, restore, Bucket, Reader, ReaderOptions, Res, WriterOptions};
use magpiedb::{Durability, Filter, GroupBy, Metric, Options, Score, Sort, Span, Store, StrField, Text, TraceQuery};
use object_store::{ObjectStoreExt, PutMode, PutOptions, PutResult, UpdateVersion};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const RARE: &str = "zqrareword";
const COMMON: &str = "zqcommonword";
const PHRASE: [&str; 3] = ["zqalpha", "zqbeta", "zqgamma"];

/// The store at `<prefix>` of the bucket `AWS_BUCKET`.
fn bucket(prefix: &str) -> Res<Arc<Bucket>> {
    let name = std::env::var("AWS_BUCKET").map_err(|_| "AWS_BUCKET is not set")?;
    Bucket::open(&format!("s3://{name}/{prefix}"), None)
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

/// A cache dir must start empty: "cold" means nothing is on local disk.
fn fresh_dir(p: &Path) -> Res<()> {
    if p.exists() && std::fs::read_dir(p)?.next().is_some() {
        return Err(format!("{} is not empty", p.display()).into());
    }
    std::fs::create_dir_all(p)?;
    Ok(())
}

fn read_only() -> Options {
    Options { read_only: true, ..Default::default() }
}

/// A writer for these commands: it uploads every commit point, and takes the store whatever its lease says.
fn every_point() -> WriterOptions {
    WriterOptions { upload_interval: Duration::ZERO, take_over: true, ..Default::default() }
}

/// The current commit point of a CLOSED store, uploaded: as a writer server does when it starts on the folder.
fn push(dir: &Path, prefix: &str) -> Res<Value> {
    let t = Instant::now();
    let prepared = prepare(&bucket(prefix)?, dir, every_point())?;
    let st = Store::open(dir, Options { commit_interval: None, ..Default::default() })?;
    let up = prepared.attach(&st)?;
    let status = up.status();
    st.close()?;
    up.finish()?;
    Ok(json!({"cmd": "push", "upload": status.json(), "ms": ms(t), "same": true}))
}

fn words(w: &str) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

/// Answers through the public Store API, with the time of each call. Called on a fresh store, so this is the
/// first run of each query.
fn store_answers(s: &Store) -> Res<(Value, Value)> {
    let mut t = Instant::now();
    let mut times = serde_json::Map::new();
    let mut lap = |name: &str| {
        times.insert(name.into(), json!(ms(t)));
        t = Instant::now();
    };
    let spans = s.span_count();
    lap("span_count");
    let traces = s.trace_count();
    lap("trace_count");
    let rare = s.count(&words(RARE))?;
    lap("count_word");
    let phrase = s.count(&Filter { text: Some(Text::phrase(PHRASE.join(" "))), ..Default::default() })?;
    lap("count_phrase");
    let newest = s.search(&words(COMMON), Sort::Newest, 50)?;
    lap("newest_50");
    let hits = s.search(&words(RARE), Sort::Newest, 5)?;
    let first = s.get_trace(&hits.first().ok_or("no span has the rare word")?.trace_id)?;
    lap("get_trace");
    let mut fetched = vec![serde_json::to_value(&first)?];
    for h in &hits[1..] {
        fetched.push(serde_json::to_value(s.get_trace(&h.trace_id)?)?);
    }
    let newest: Vec<Value> = newest.iter().map(|r| json!([r.trace_id, r.span_id, r.started_at])).collect();
    let answers = json!({"spans": spans, "traces": traces, "count_word": rare, "count_phrase": phrase, "newest_50": newest, "traces_fetched": fetched});
    Ok((answers, Value::Object(times)))
}

/// Ranges: the store on S3 through `Store::open_on`. Before Tantivy opens the segments, the core reads the end of
/// every file at once, so the reader fetches the last block of every file in parallel.
fn lazy(prefix: &str, cache: &Path, local: &Path, block_kb: u64) -> Res<Value> {
    fresh_dir(cache)?;
    let (want, _) = store_answers(&Store::open(local, read_only())?)?;
    // Cold: a new cache dir.
    let t0 = Instant::now();
    let r = Reader::open(&bucket(prefix)?, cache, ReaderOptions { block_bytes: block_kb << 10, cache_bytes: u64::MAX, ..Default::default() })?;
    let store = r.store()?; // every segment is open now
    let open_ms = ms(t0);
    let (r_open, b_open) = r.counters();
    let (got, cold) = store_answers(&store)?;
    let (r_cold, b_cold) = r.counters();
    let first_query_ms: f64 = cold.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    // Same process, same queries: now from the cache dir.
    let (again, warm) = store_answers(&store)?;
    let (r_warm, _) = r.counters();
    // A new store on the warm cache dir: what a restart costs.
    let t = Instant::now();
    let (reopened, _) = store_answers(&r.store()?)?;
    let reopen_ms = ms(t);
    let (r_reopen, _) = r.counters();
    let (disk, manifest) = (store.disk_bytes()?, r.manifest_bytes());
    Ok(json!({
        "cmd": "lazy", "block_kb": block_kb, "segments": store.segment_count(), "manifest": r.manifest(),
        "open": {"ms": open_ms, "requests": r_open, "bytes": b_open},
        "first_run": {"ms": cold, "requests": r_cold - r_open, "bytes": b_cold - b_open},
        "to_first_answers_ms": open_ms + first_query_ms,
        "second_run": {"ms": warm, "requests": r_warm - r_cold},
        "reopen_warm_cache": {"ms": reopen_ms, "requests": r_reopen - r_warm},
        "disk_bytes": disk, "manifest_bytes": manifest, "cache_dir_bytes": dir_bytes(cache)?,
        "same": got == want && again == want && reopened == want && disk == manifest,
        "answers": {"spans": got["spans"], "traces": got["traces"], "count_word": got["count_word"], "count_phrase": got["count_phrase"]},
    }))
}

fn dir_bytes(p: &Path) -> io::Result<u64> {
    let mut n = 0;
    for e in std::fs::read_dir(p)? {
        let e = e?;
        let m = e.metadata()?;
        n += if m.is_dir() { dir_bytes(&e.path())? } else { m.len() };
    }
    Ok(n)
}

// ---------- pull: whole-file cache, then the normal Store ----------

/// Download every file of the newest manifest into an empty cache dir (`magpie_s3::restore`: what a writer does
/// when it starts on an empty folder). Then `Store::open` read-only and query.
fn pull(prefix: &str, cache: &Path, local: &Path) -> Res<Value> {
    fresh_dir(cache)?;
    let b = bucket(prefix)?;
    let t0 = Instant::now();
    let (m, _) = b.newest()?.ok_or("no manifest")?;
    restore(&b, cache, &m)?;
    let download_ms = ms(t0);
    let t = Instant::now();
    if m.log_in_use() {
        Store::open(cache, Options::default())?.close()?; // the first open for writing applies the records of the log
    }
    let store = Store::open(cache, read_only())?;
    let open_ms = ms(t);
    let (got, times) = store_answers(&store)?;
    let first_query_ms: f64 = times.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    drop(store);
    let (want, _) = store_answers(&Store::open(local, read_only())?)?;
    Ok(json!({
        "cmd": "pull", "files": m.files.len(), "bytes": m.files.values().map(|f| f.size).sum::<u64>(),
        "download_ms": download_ms, "open_ms": open_ms, "query_ms_first_run": times,
        "to_first_answers_ms": download_ms + open_ms + first_query_ms,
        "same": got == want, "answers": got,
    }))
}

// ---------- live: a writer uploads each commit point, a reader on S3 follows ----------

/// What a reader at one commit sees: (spans, summed summaries, spans in the saved sums, spans in a scan, tokens in
/// the saved sums, tokens in a scan). The first four are one number, the last two another.
fn one_commit(st: &Store) -> Res<(bool, Vec<u64>)> {
    let traces = st.find_traces(&TraceQuery { limit: st.trace_count() as usize + 1000, ..Default::default() })?;
    let rows = st.aggregate(&Filter::default(), GroupBy::All, &[Metric::TotalTokens])?; // the saved sums
    let scan = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Name), &[Metric::TotalTokens])?; // every span
    let sum = |g: &[magpiedb::GroupRow], i: usize| g.iter().map(|r| if i == 0 { r.count } else { r.sums[0] }).sum::<u64>();
    let c = vec![st.span_count(), traces.traces.iter().map(|t| t.span_count).sum(), sum(&rows, 0), sum(&scan, 0), sum(&rows, 1), sum(&scan, 1)];
    Ok((c[..4].iter().all(|&n| n == c[0]) && c[4] == c[5], c))
}

/// Commit `c`: 20 new traces of 5 spans (the root starts and is replaced when it ends, one commit later), a
/// score per trace, and every 10th commit a deleted trace. The needles of `bench/scale`, in some spans.
fn write_commit(st: &Store, c: u64) -> Res<()> {
    let mut spans = vec![];
    let mut ends = vec![];
    for k in 0..20u64 {
        let t = format!("t{c}-{k}");
        for i in 0..5u64 {
            let n = (c * 20 + k) * 5 + i;
            let kind = ["agent_run", "model_generation", "tool_call", "model_generation", "tool_call"][i as usize];
            let mut s = Span::new(&t, format!("s{i}"), kind, (c * 60_000 + k * 100 + i) as i64);
            s.parent_span_id = (i > 0).then(|| "s0".into());
            s.name = format!("{kind}-{}", n % 7);
            s.model = (kind == "model_generation").then(|| format!("m{}", n % 3));
            (s.input_tokens, s.output_tokens) = (n % 11, n % 5);
            let mut text = format!("word{} word{} step {n}", n % 1000, n % 37);
            for (w, every) in [(RARE, 97), (COMMON, 5)] {
                if n % every == 0 {
                    text.push_str(&format!(" {w}"));
                }
            }
            if n % 53 == 0 {
                text.push_str(&format!(" {}", PHRASE.join(" ")));
            }
            s.input = text;
            if i == 0 && c > 0 {
                let mut end = s.clone();
                end.trace_id = format!("t{}-{k}", c - 1);
                end.started_at -= 60_000;
                end.ended_at = Some(end.started_at + 50_000);
                end.output = "done".into();
                ends.push(end);
            }
            spans.push(s);
        }
    }
    st.write(spans)?;
    st.upsert(ends)?;
    st.write_scores((0..20).map(|k| Score::new(format!("t{c}-{k}"), "quality", (k as f64) / 20.0, (c * 60_000) as i64)))?;
    if c % 10 == 9 {
        st.delete_trace(&format!("t{}-3", c - 5))?;
    }
    st.commit()?;
    Ok(())
}

/// A writer on a new local store commits `commits` times; its uploader uploads each commit point (it skips to the
/// newest point when several wait). A reader on S3 loads the newest manifest every 20 ms and refreshes, and checks
/// after every refresh that both indexes are at one commit. At the end its answers must be the local store's.
fn live(prefix: &str, cache: &Path, work: &Path, commits: u64) -> Res<Value> {
    fresh_dir(cache)?;
    if work.exists() {
        return Err(format!("{}: must be a new store", work.display()).into());
    }
    let b = bucket(prefix)?;
    if b.newest()?.is_some() {
        return Err(format!("{prefix}: has manifests already; use a new prefix").into());
    }
    let prepared = prepare(&b, work, every_point())?;
    let st = Store::open(work, Options { commit_interval: None, durability: Durability::Os, ..Default::default() })?;
    let up = prepared.attach(&st)?; // manifest 1, the empty store: so the reader can open
    let status = up.status();
    let writer_done = AtomicBool::new(false);
    let t0 = Instant::now();
    let reader = std::thread::scope(|sc| -> Res<Value> {
        let reader = sc.spawn(|| -> Res<Value> {
            let r = Reader::open(&b, cache, ReaderOptions { cache_bytes: u64::MAX, ..Default::default() })?;
            let store = r.store()?;
            let (mut refreshes, mut seqs, mut bad) = (0u64, vec![], vec![]);
            let mut last_round = false;
            loop {
                let ended = writer_done.load(Relaxed); // read first: a manifest after this is seen in the next round
                if r.refresh(&store)? {
                    refreshes += 1;
                    let (ok, c) = one_commit(&store)?;
                    let seq = r.json()["walSeq"].as_u64().unwrap_or(0);
                    if !ok {
                        bad.push(json!({"wal_seq": seq, "counts": c}));
                    }
                    seqs.push(seq);
                } else if last_round {
                    break;
                }
                last_round = ended;
                std::thread::sleep(Duration::from_millis(20));
            }
            let (got, _) = store_answers(&store)?;
            let (ok, c) = one_commit(&store)?;
            seqs.dedup();
            Ok(json!({"refreshes": refreshes, "distinct_commits_seen": seqs.len(), "mixed_states": bad,
                "final": {"answers": got, "one_commit": ok, "counts": c, "disk_bytes": store.disk_bytes()?, "manifest_bytes": r.manifest_bytes(),
                          "requests": r.counters().0, "bytes": r.counters().1, "not_found": r.not_found()}}))
        });
        let res = (|| -> Res<()> {
            for c in 0..commits {
                write_commit(&st, c)?;
            }
            Ok(())
        })();
        let closed = st.close(); // the last commit and merges
        let uploaded = up.finish(); // the last upload
        writer_done.store(true, Relaxed);
        let reader = reader.join().unwrap();
        res?;
        closed?;
        uploaded?;
        reader
    })?;
    let (want, _) = store_answers(&Store::open(work, read_only())?)?;
    let f = &reader["final"];
    let same = f["answers"] == want && f["one_commit"] == json!(true) && reader["mixed_states"].as_array().is_some_and(|b| b.is_empty()) && f["disk_bytes"] == f["manifest_bytes"] && f["not_found"] == json!(0);
    Ok(json!({"cmd": "live", "commits": commits, "ms": ms(t0), "upload": status.json(), "reader": reader, "same": same}))
}

// ---------- cas: the two conditional writes the design needs ----------

/// If-None-Match: * (create only if absent: how a manifest number is taken), and If-Match: <etag> (replace only if
/// unchanged; not used by the design today).
fn cas(prefix: &str) -> Res<Value> {
    let b = bucket(prefix)?;
    let (s3, k) = (b.s3().clone(), b.key("_cas_check"));
    b.block(async {
        let _ = s3.delete(&k).await;
        let create = || PutOptions { mode: PutMode::Create, ..Default::default() };
        let update = |v: &PutResult| PutOptions { mode: PutMode::Update(UpdateVersion { e_tag: v.e_tag.clone(), version: v.version.clone() }), ..Default::default() };
        let v1 = s3.put_opts(&k, "v1".into(), create()).await?;
        let second_create = s3.put_opts(&k, "v2".into(), create()).await;
        let v3 = s3.put_opts(&k, "v3".into(), update(&v1)).await;
        let stale = s3.put_opts(&k, "v4".into(), update(&v1)).await;
        let body = s3.get(&k).await?.bytes().await?;
        s3.delete(&k).await?;
        let refused_create = matches!(second_create, Err(object_store::Error::AlreadyExists { .. }));
        let refused_stale = matches!(stale, Err(object_store::Error::Precondition { .. }));
        Ok(json!({
            "cmd": "cas",
            "create_when_absent": "ok",
            "create_when_present_refused": refused_create,
            "update_with_current_etag": v3.is_ok(),
            "update_with_stale_etag_refused": refused_stale,
            "final_body": String::from_utf8_lossy(&body),
            "same": refused_create && v3.is_ok() && refused_stale && &body[..] == b"v3",
        }))
    })
}

// ---------- proxy: network delay ----------

/// Each chunk from the client reaches the server `delay` later (a delay line: chunks do not wait for each other).
/// The answer comes back at once. So every request takes `delay` more, like a farther server.
// ponytail: delay only, no bandwidth limit and no jitter.
async fn proxy(listen: String, upstream: String, delay: Duration) -> Res<()> {
    let l = tokio::net::TcpListener::bind(&listen).await?;
    eprintln!("proxy {listen} -> {upstream}, +{delay:?} per request");
    loop {
        let (client, _) = l.accept().await?;
        let upstream = upstream.clone();
        tokio::spawn(async move {
            let Ok(server) = tokio::net::TcpStream::connect(&upstream).await else { return };
            let (mut cr, mut cw) = client.into_split();
            let (mut sr, mut sw) = server.into_split();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
            let up = tokio::spawn(async move {
                while let Some((at, buf)) = rx.recv().await {
                    tokio::time::sleep_until(at).await;
                    if sw.write_all(&buf).await.is_err() {
                        break;
                    }
                }
                let _ = sw.shutdown().await;
            });
            let read = async move {
                let mut buf = vec![0u8; 64 << 10];
                while let Ok(n @ 1..) = cr.read(&mut buf).await {
                    if tx.send((tokio::time::Instant::now() + delay, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            };
            let down = tokio::io::copy(&mut sr, &mut cw);
            let _ = tokio::join!(read, down);
            let _ = up.await;
        });
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or_default();
    let res = match (arg(0), a.len()) {
        ("push", 3) => push(Path::new(arg(1)), arg(2)),
        ("live", 4..=5) => live(arg(1), Path::new(arg(2)), Path::new(arg(3)), arg(4).parse().unwrap_or(60)),
        ("pull", 4) => pull(arg(1), Path::new(arg(2)), Path::new(arg(3))),
        ("lazy", 4..=5) => lazy(arg(1), Path::new(arg(2)), Path::new(arg(3)), arg(4).parse().unwrap_or(256)),
        ("cas", 2) => cas(arg(1)),
        ("proxy", 4) => tokio::runtime::Runtime::new().expect("tokio runtime").block_on(proxy(arg(1).into(), arg(2).into(), Duration::from_millis(arg(3).parse().unwrap_or(20)))).map(|_| json!({})),
        _ => Err("usage: magpie-s3 push <store> <prefix> | live <prefix> <cache> <new-store> [commits] | pull <prefix> <cache> <local> | lazy <prefix> <cache> <local> [block-kb] | cas <prefix> | proxy <listen> <upstream> <delay-ms>".into()),
    };
    match res {
        Ok(v) => {
            println!("{}", serde_json::to_string(&v).unwrap());
            if v["same"] == json!(false) {
                eprintln!("ANSWERS DIFFER from the local store");
                std::process::exit(1);
            }
        }
        Err(e) => {
            // A request that this tool sends by itself: only the safe parts of the service's error (`redact`).
            match e.downcast_ref::<object_store::Error>() {
                Some(of_service) => eprintln!("error: {}", magpie_s3::redact::s3("request", of_service)),
                None => eprintln!("error: {e}"),
            }
            std::process::exit(2);
        }
    }
}
