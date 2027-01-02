//! The packs of a store in a bucket (ANU-157, gate 9b; crates/s3/docs/agent-pack-bucket.md). The server of the tests
//! packs every span at once, which the product never does: that switch is behind a cargo feature of the server, and
//! without it these tests are NOT RUN (the harness says so, and `S3_TESTS=require` counts it):
//!
//! ```sh
//! MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --features test-pack-thread --test s3 -- pack_
//! ```
//!
//! The writer is a real server that packs every span it has, all the time (`MAGPIE_TEST_PACK_EVERY`). Its control is a
//! server on a prefix of its own that gets the same writes and makes no pack. `S3_PACK_COUNTS=<file>`: where
//! `pack_a_question_makes_the_same_requests` writes its counts. Every text is made up.

use magpie_s3::{Manifest, Reader, ReaderOptions, SyncOptions};
use magpiedb::Store;

use super::*;

include!("../../../core/tests/pack_purge_support/scan.rs");

/// The server packs what it has this often.
const PACKS: [(&str, &str); 1] = [("MAGPIE_TEST_PACK_EVERY", "60")];
const SLOW_CLEANUP: [&str; 9] = ["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "1h", "--s3-gc-interval", "10m"];

fn writer(env: &Env, endpoint: Option<&str>, name: &str, prefix: &str, dir: &Path, more: &[&str]) -> Res<Srv> {
    let dir = dir.to_string_lossy().into_owned();
    let args = [&["--dir", &dir, "--durability", "os"], more].concat();
    Srv::start_bin(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), endpoint, name, prefix, &args, &PACKS)?.served(name)
}

fn packs_of(m: &Manifest) -> Vec<&String> {
    m.files.keys().filter(|n| n.starts_with("packs/")).collect()
}

/// The newest manifest, once it holds log record `seq` and `ok` of it.
fn manifest_with(b: &Bucket, what: &str, seq: u64, ok: impl Fn(&Manifest) -> bool) -> Res<Manifest> {
    let mut found = None;
    wait_for(what, 60, || {
        found = b.newest().map_err(s)?.map(|n| n.0).filter(|m| m.wal_seq >= seq && ok(m));
        Ok(found.is_some())
    })?;
    found.ok_or_else(|| what.into())
}

fn send_both(a: &Srv, b: &Srv, op: Op, ops: &mut Vec<Op>) -> Res<()> {
    send(a.port, &op)?;
    send(b.port, &op)?;
    ops.push(op);
    Ok(())
}

/// Every span of `srv` with every fact and text is the one of the control, and both are what was written.
fn as_the_control(srv: &Srv, control: &Srv, ops: &[Op], what: &str) -> Res<u64> {
    let st = state(ops);
    for srv in [srv, control] {
        // The last writes, a score too, are seen after the next commit of the server. (What is still wrong is said below.)
        let _ = wait_for("the server to show every write", 30, || Ok(check(srv, &st, usize::MAX, what).is_ok()));
    }
    check(srv, &st, usize::MAX, what)?;
    check(control, &st, usize::MAX, "the control")?;
    for (t, trace) in st.iter().filter(|(_, t)| !t.spans.is_empty()) {
        let path = format!("/v1/traces/{}", trace_id(*t));
        let (got, want) = (srv.get(&path)?, control.get(&path)?);
        ensure!(got == want, "{what}: trace {t} differs from the one of the control ({} spans written)", trace.spans.len());
    }
    let live: Vec<u64> = st.iter().filter(|(_, t)| !t.spans.is_empty()).map(|(k, _)| *k).collect();
    let gone = ops.iter().find_map(|o| if let Op::Delete { trace, .. } = o { Some(*trace).filter(|t| !live.contains(t)) } else { None }).unwrap_or(u64::MAX - 1);
    for t in [live[0], live[live.len() / 2], live[live.len() - 1]] {
        let word = st[&t].spans.values().next().and_then(|text| text.split(' ').next()).unwrap_or("").to_string();
        ensure!(answers(srv, t, gone, &word)? == answers(control, t, gone, &word)?, "{what}: the answers about trace {t} differ from those of the control");
    }
    Ok(live.len() as u64)
}

/// Upload, kill, a new machine, three times: a server on an empty folder has every text, from packs. With `--s3-ack bucket`
/// also the writes that no manifest has.
pub fn a_lost_disk_loses_no_text(env: &Env) -> Res<Value> {
    let mut out = BTreeMap::new();
    // (With the log: an upload each 5 s, so the last writes before a kill are in no manifest.)
    let rare = ["--s3-take-over", "--s3-upload-interval", "5s", "--s3-lease", "20s", "--s3-gc-grace", "1h", "--s3-gc-interval", "10m", "--s3-ack", "bucket"];
    for (ack, flags) in [("disk", &SLOW_CLEANUP[..]), ("bucket", &rare[..])] {
        let p = format!("pack-lost-{ack}");
        let b = env.bucket(&p)?;
        let control = Srv::writer(env, &format!("{p}-control"), &format!("{p}-control"), &env.dir(&format!("{p}-control")), &["--s3-upload-interval", "1h", "--s3-lease", "4h"])?;
        let (mut writes, mut ops) = (Writes::new(91 + flags.len() as u64, 700), Vec::new());
        let (mut packed, mut in_log) = (0, 0);
        for round in 0..3 {
            let dir = env.dir(&format!("{p}-{round}"));
            let w = writer(env, env.endpoint.as_deref(), &format!("{p}-w{round}"), &p, &dir, flags)?;
            if round > 0 {
                as_the_control(&w, &control, &ops, &format!("ack {ack}, machine {round}"))?;
            }
            for _ in 0..60 {
                send_both(&w, &control, writes.next(), &mut ops)?;
            }
            let m = manifest_with(&b, "a manifest with packs", records(&ops), |m| packs_of(m).len() > round)?;
            if ack == "bucket" {
                // These are answered, and most of them in no manifest yet.
                for _ in 0..4 {
                    send_both(&w, &control, writes.next(), &mut ops)?;
                }
            }
            w.kill();
            in_log += records(&ops) - b.newest().map_err(s)?.ok_or("no manifest")?.0.wal_seq.min(records(&ops));
            std::fs::remove_dir_all(&dir).map_err(s)?;
            packed = packed.max(packs_of(&m).len());
            bucket_is_whole(&b, false)?;
        }
        let dir = env.dir(&format!("{p}-last"));
        let w = writer(env, env.endpoint.as_deref(), &format!("{p}-last"), &p, &dir, flags)?;
        let traces = as_the_control(&w, &control, &ops, &format!("ack {ack}, the last machine"))?;
        w.stop()?;
        control.stop()?;
        // The texts did come from packs.
        let to = env.dir(&format!("{p}-restored"));
        magpie_s3::restore(&b, &to, &b.newest().map_err(s)?.ok_or("no manifest")?.0).map_err(s)?;
        let st = sync::read_only(&to).map_err(s)?;
        let rule = magpiedb::testing::pack_rule(&st).map_err(s)?;
        ensure!(rule.packs > 0 && rule.packed > 0, "ack {ack}: no span of the restored store is packed: {rule:?}");
        out.insert(ack, json!({"writes": ops.len(), "traces": traces, "kills": 3, "packs": rule.packs, "packedSpans": rule.packed, "recordsOnlyInTheLog": in_log}));
    }
    ensure!(out["bucket"]["recordsOnlyInTheLog"].as_u64() > Some(0), "no kill left a write in the log alone: the test says nothing about the log: {out:?}");
    Ok(json!(out))
}

/// A cold reader on the service: the same question makes the same requests in every run, and opens a pack with one read.
pub fn a_question_makes_the_same_requests(env: &Env) -> Res<Value> {
    let p = "pack-count";
    let b = env.bucket(p)?;
    let w = writer(env, env.endpoint.as_deref(), "pack-count-w", p, &env.dir("pack-count-w"), &SLOW_CLEANUP)?;
    let mut writes = Writes::new(5, 3000);
    let ops: Vec<Op> = (0..150).map(|_| writes.new_trace()).collect();
    for op in &ops {
        send(w.port, op)?;
    }
    // All of it is packed, and one more upload has the last merge.
    let to = env.dir("pack-count-look");
    let mut newest = None;
    wait_for("a manifest with every span in a pack", 60, || {
        let m = manifest_with(&b, "every write", records(&ops), |m| !packs_of(m).is_empty())?;
        let _ = std::fs::remove_dir_all(&to);
        magpie_s3::restore(&b, &to, &m).map_err(s)?;
        let rule = magpiedb::testing::pack_rule(&sync::read_only(&to).map_err(s)?).map_err(s)?;
        newest = Some(rule);
        Ok(rule.packed == rule.documents)
    })?;
    w.stop()?;
    let st = state(&ops);
    let (mut rows, block_bytes) = (Vec::new(), 4 << 10);
    for what in ["one trace", "a count of a word", "the newest 20 spans"] {
        let mut seen = Vec::new();
        for run in 0..3 {
            // Each run begins as a new process does: the searches of packs keep facts of a segment for the whole process
            // (gate 7), and a run that finds them makes fewer requests.
            magpiedb::testing::set_pack_memory(magpiedb::testing::PACK_MEMORY_LIMIT, magpiedb::testing::PACK_MEMORY_FLOOR);
            let cache = env.dir(&format!("pack-count-cache-{}-{run}", rows.len()));
            let r = Reader::open(&b, &cache, ReaderOptions { block_bytes, cache_bytes: 1 << 30, refresh: None }).map_err(s)?;
            let store = r.store().map_err(s)?;
            let (before, wire) = (r.counters(), b.wire().json());
            let ask = || -> Res<u64> {
                Ok(match what {
                    "one trace" => store.get_trace(&trace_id(7)).map_err(s)?.iter().filter(|sp| st[&7].spans.values().any(|t| *t == sp.input)).count() as u64,
                    "a count of a word" => {
                        let word = st[&9].spans.values().next().and_then(|t| t.split(' ').next()).unwrap_or("");
                        store.count(&serde_json::from_value(json!({"text": {"words": word}})).map_err(s)?).map_err(s)?
                    }
                    _ => store.search_query(&serde_json::from_value(json!({"limit": 20, "previewChars": 60})).map_err(s)?).map_err(s)?.spans.len() as u64,
                })
            };
            let answer = ask()?;
            let want = match what {
                "one trace" => st[&7].spans.len() as u64,
                "a count of a word" => 1,
                _ => 20,
            };
            ensure!(answer == want, "{what}: {answer}, and {want} were written");
            let after = r.counters();
            ensure!(ask()? == want && r.counters() == after, "{what}: a warm question made a request");
            let (gets, on_the_wire) = (after.0 - before.0, b.wire().json()["get"].as_u64().unwrap_or(0) - wire["get"].as_u64().unwrap_or(0));
            ensure!(gets == on_the_wire, "{what}: the reader counted {gets} GETs, and {on_the_wire} left the process");
            seen.push((gets, after.1 - before.1, magpiedb::testing::pack_counts(&store)));
        }
        // The packs and the frames are the same. A block of a column that two threads need at the same moment is asked for
        // twice (finding 8 of the review of gate 9b; the packs are asked next to the live part since gate 7).
        let least = *seen.iter().min().ok_or("no run")?;
        ensure!(seen.iter().all(|x| x.2 == least.2 && x.0 <= least.0 + 3 && x.1 <= least.1 + 3 * block_bytes), "{what}: other requests in another run: {seen:?}");
        let (gets, bytes, packs) = least;
        // One read of the end of each pack that was opened, and at most one for each frame.
        if what == "one trace" {
            ensure!(packs[0] >= 1 && gets <= packs[0] + packs[1] + 6, "{what}: {gets} requests for {packs:?}");
        }
        rows.push(json!({"question": what, "runs": seen.len(), "requests": gets, "bytes": bytes, "packsOpened": packs[0], "framesUnpacked": packs[1]}));
    }
    let out = json!({"service": env.service(), "blockBytes": block_bytes, "packs": newest.map(|r| r.packs), "spans": newest.map(|r| r.documents), "questions": rows});
    if let Some(file) = std::env::var_os("S3_PACK_COUNTS") {
        std::fs::write(file, format!("{out:#}\n")).map_err(s)?;
    }
    Ok(out)
}

/// Every object of the bucket as a file in `to`, searched for `word`: where it is, and what the look read.
fn look(b: &Bucket, to: &Path, word: &str) -> Res<(BTreeSet<String>, Looked)> {
    let _ = std::fs::remove_dir_all(to);
    for o in b.list("").map_err(s)? {
        // (The cleanup can delete an object between the list and the read.)
        let Some(bytes) = magpie_s3::testing::read(b, &o.key).map_err(s)? else { continue };
        let file = to.join(&o.key);
        std::fs::create_dir_all(file.parent().ok_or("no folder")?).map_err(s)?;
        std::fs::write(file, &bytes).map_err(s)?;
    }
    let out = found(to, &[word]);
    std::fs::remove_dir_all(to).map_err(s)?;
    Ok(out)
}

/// Delete, purge, wait: no object of the bucket holds the text. A reader with the manifest of before reads until then.
pub fn a_purge_leaves_no_text_in_the_bucket(env: &Env) -> Res<Value> {
    let mut out = BTreeMap::new();
    for (ack, more) in [("disk", &[][..]), ("bucket", &["--s3-ack", "bucket"][..])] {
        let p = format!("pack-purge-{ack}");
        let b = env.bucket(&p)?;
        let flags = [&["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "2s", "--s3-gc-grace", "8s", "--s3-gc-interval", "300ms"][..], more].concat();
        let w = writer(env, env.endpoint.as_deref(), &format!("{p}-w"), &p, &env.dir(&format!("{p}-w")), &flags)?;
        let (mut writes, mut ops) = (Writes::new(17, 500), Vec::new());
        let word = PLANTED[1];
        let secret = Op::Put { trace: 900, spans: (0..4).map(|i| (i, format!("said {word} again, step {i} {}", writes.rng.text(300)))).collect() };
        // In one commit, so in one pack with others: that pack must be made again and not only go.
        for op in (0..12).map(|_| writes.new_trace()).collect::<Vec<_>>().into_iter().chain([secret]).chain((0..3).map(|_| writes.new_trace()).collect::<Vec<_>>()) {
            ops.push(w.write(op)?);
        }
        let mut seen = Looked::default();
        wait_for("the text in a pack of the bucket", 60, || {
            let (at, looked) = look(&b, &env.dir(&format!("{p}-look")), word)?;
            seen = looked;
            Ok(at.iter().any(|f| f.starts_with("a row of a pack")))
        })?;
        let r = Reader::open(&b, &env.dir(&format!("{p}-cache")), ReaderOptions::default()).map_err(s)?;
        let shown = r.store().map_err(s)?;
        let old = b.manifest(r.manifest()).map_err(s)?;
        let texts = |st: &Store| -> Res<Vec<(String, String)>> {
            state(&ops[..16]).keys().map(|t| Ok(st.get_trace(&trace_id(*t)).map_err(s)?.into_iter().map(|sp| (sp.span_id, sp.input)).collect::<Vec<_>>())).collect::<Res<Vec<_>>>().map(|v| v.concat())
        };
        let want: Vec<(String, String)> = state(&ops).iter().flat_map(|(_, t)| t.spans.iter().map(|(i, text)| (span_id(*i), text.clone()))).collect();
        let deleted = w.write(Op::Delete { trace: 900, records: 0 })?;
        let report = w.post("/v1/purge", &json!({}))?;
        let purged = Instant::now();
        manifest_with(&b, "the manifest after the purge", records(&ops) + deleted.records(), |m| packs_of(&old).iter().any(|n| !m.files.contains_key(*n)))?;
        let mut got = texts(&shown)?;
        got.sort();
        let mut all = want.clone();
        all.sort();
        ensure!(purged.elapsed() > Duration::from_secs(8 * scale()) || (got == all && r.not_found() == 0), "ack {ack}: the reader with the old manifest has other texts, {:?} after the purge ({report})", purged.elapsed());
        ops.push(deleted);
        // The wait, and then nothing. A merge or a renewal can hold a file a little longer.
        let mut last = (BTreeSet::new(), Looked::default());
        wait_for("the bucket to hold the text no more", 60, || {
            last = look(&b, &env.dir(&format!("{p}-look")), word)?;
            Ok(last.0.is_empty())
        })
        .map_err(|e| format!("ack {ack}: {e}: {:?}", last.0))?;
        ensure!(last.1.packs > 0 && last.1.pack_rows > 0, "the last look read no pack: {:?}", last.1);
        let gone_after = purged.elapsed();
        ensure!(gone_after >= Duration::from_secs(7 * scale()), "ack {ack}: the old files went {gone_after:?} after the purge: before the wait of the cleanup");
        check(&w, &state(&ops), usize::MAX, "the writer after the purge")?;
        r.refresh(&shown).map_err(s)?;
        ensure!(shown.get_trace(&trace_id(900)).map_err(s)?.is_empty(), "the deleted trace is back in the reader");
        w.stop()?;
        let (at, _) = look(&b, &env.dir(&format!("{p}-look")), word)?;
        ensure!(at.is_empty(), "after the stop: {at:?}");
        out.insert(ack, json!({"objectsRead": last.1.files, "packsRead": last.1.packs, "rowsRead": last.1.pack_rows, "packsReadBefore": seen.packs}));
    }
    Ok(json!(out))
}

/// Packs are made again while a slow service takes their files. Somebody who reads the newest manifest at any moment finds
/// each of its files.
pub fn made_again_during_an_upload(env: &Env) -> Res<Value> {
    let p = "pack-again";
    let b = env.bucket(p)?;
    let proxy = env.proxy()?;
    proxy.add(Rule::on("PUT", "/packs/", Fault::Delay(Duration::from_millis(400))));
    let w = writer(env, Some(&proxy.endpoint()), "pack-again-w", p, &env.dir("pack-again-w"), &SLOW_CLEANUP)?;
    let (stop, looks) = (AtomicBool::new(false), AtomicU64::new(0));
    let (mut writes, mut ops) = (Writes::new(23, 400), Vec::new());
    std::thread::scope(|scope| -> Res<()> {
        let watch = scope.spawn(|| -> Res<()> {
            let mut last = 0;
            while !stop.load(Relaxed) {
                if let Some((m, _)) = b.newest().map_err(s)?.filter(|(m, _)| m.n > last) {
                    let there: BTreeMap<String, u64> = b.list("seg").map_err(s)?.into_iter().map(|o| (o.key, o.size)).collect();
                    for (name, at) in &m.files {
                        ensure!(there.get(&at.key) == Some(&at.size), "manifest {} names {name}, and the bucket has {:?}", m.n, there.get(&at.key));
                    }
                    last = m.n;
                    looks.fetch_add(1, Relaxed);
                }
            }
            Ok(())
        });
        let mut work = || -> Res<()> {
            for _ in 0..12 {
                for _ in 0..4 {
                    ops.push(w.write(writes.new_trace())?);
                }
                std::thread::sleep(Duration::from_millis(250));
                let t = writes.any_live().ok_or("no trace")?;
                writes.live.remove(&t);
                ops.push(w.write(Op::Delete { trace: t, records: 0 })?);
                w.post("/v1/purge", &json!({}))?;
            }
            w.uploaded(records(&ops))
        };
        let done = work();
        stop.store(true, Relaxed);
        watch.join().map_err(|_| "the look panicked".to_string())??;
        done
    })?;
    check(&w, &state(&ops), usize::MAX, "the writer")?;
    w.stop()?;
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    let again = b.list("seg").map_err(s)?.iter().filter(|o| o.key.contains("/packs/") && !o.key.contains("-0-")).count();
    ensure!(again > 0, "no pack that was made again went up: the test says nothing");
    bucket_is_whole(&b, false)?;
    let to = env.dir("pack-again-to");
    magpie_s3::restore(&b, &to, &m).map_err(s)?;
    let st = sync::read_only(&to).map_err(s)?;
    magpiedb::testing::pack_rule(&st).map_err(s)?;
    for (t, trace) in state(&ops) {
        let got: BTreeSet<String> = st.get_trace(&trace_id(t)).map_err(s)?.into_iter().map(|sp| sp.input).collect();
        ensure!(got == trace.spans.values().cloned().collect(), "trace {t} of the restored store has other texts");
    }
    Ok(json!({"manifestsLookedAt": looks.load(Relaxed), "packsMadeAgainInTheBucket": again, "slowPuts": proxy.count(|r| r.method == "PUT" && r.target.contains("/packs/"))}))
}

/// A folder catches up and is stopped after each step: it has one whole state with all of its texts, or the mark. And the
/// full copy of a reader takes the same way.
pub fn a_catch_up_killed_at_each_step(env: &Env) -> Res<Value> {
    let p = "pack-steps";
    let b = env.bucket(p)?;
    let w = writer(env, env.endpoint.as_deref(), "pack-steps-w", p, &env.dir("pack-steps-w"), &SLOW_CLEANUP)?;
    let (mut writes, mut ops) = (Writes::new(41, 500), Vec::new());
    for _ in 0..8 {
        ops.push(w.write(writes.new_trace())?);
    }
    let from = manifest_with(&b, "the first packs", records(&ops), |m| !packs_of(m).is_empty())?;
    let before = state(&ops);
    ops.push(w.write(Op::Delete { trace: 3, records: 0 })?);
    w.post("/v1/purge", &json!({}))?;
    for _ in 0..4 {
        ops.push(w.write(writes.new_trace())?);
    }
    let to = manifest_with(&b, "the next packs", records(&ops), |m| packs_of(&from).iter().any(|n| !m.files.contains_key(*n)) && packs_of(m).iter().any(|n| !from.files.contains_key(*n)))?;
    w.stop()?;
    let after = state(&ops);
    let is = |st: &Store, want: &State| -> Res<bool> {
        for t in 0..12 {
            let got: BTreeSet<String> = st.get_trace(&trace_id(t)).map_err(s)?.into_iter().map(|sp| sp.input).collect();
            if got != want.get(&t).map(|t| t.spans.values().cloned().collect()).unwrap_or_default() {
                return Ok(false);
            }
        }
        Ok(true)
    };
    let make = |name: &str| -> Res<PathBuf> {
        let d = env.dir(name);
        // An error here is the error of the test: else the download below only says that the folder is not empty.
        if let Err(e) = std::fs::remove_dir_all(&d) {
            ensure!(e.kind() == std::io::ErrorKind::NotFound, "{name} of the step before was not deleted: {e}; it has {:?}", tree(&d).keys());
        }
        magpie_s3::restore(&b, &d, &from).map_err(s)?;
        Ok(d)
    };
    let run = |d: &Path, stop_at: i64| sync::child(env, env.endpoint.as_deref(), p, d, to.n, stop_at, &[])?.wait();
    let (code, steps) = run(&make("pack-steps-whole")?, 0)?;
    let steps: Vec<&str> = steps.lines().collect();
    ensure!(code == 0 && steps.contains(&"delete old files"), "a whole run: {code}, {steps:?}");
    let (mut old, mut new, mut marked) = (0, 0, 0);
    for (i, step) in steps.iter().enumerate() {
        let d = make("pack-steps-d")?;
        let (code, said) = run(&d, i as i64 + 1)?;
        ensure!(code == magpie_s3::testing::STOPPED, "step {}, {step:?}: it ended with {code}: {said}", i + 1);
        let is_marked = d.join("s3-restoring").exists();
        match sync::read_only(&d) {
            Ok(st) if is(&st, &before)? => old += 1,
            Ok(st) if is(&st, &after)? => new += 1,
            Ok(_) => return Err(format!("stopped after step {}, {step:?}: a state that no manifest has", i + 1)),
            Err(e) => {
                ensure!(is_marked && e.to_string().contains("did not finish"), "stopped after step {}, {step:?}: {e}", i + 1);
                marked += 1;
            }
        }
        magpie_s3::sync(&b, &d, &to, &SyncOptions::default()).map_err(s)?;
        ensure!(is(&sync::read_only(&d).map_err(s)?, &after)?, "stopped after step {}, {step:?}: the next call left other texts", i + 1);
        let mut files: Vec<String> = std::fs::read_dir(d.join("packs")).map_err(s)?.flatten().map(|e| format!("packs/{}", e.file_name().to_string_lossy())).collect();
        files.sort();
        ensure!(files.iter().collect::<Vec<_>>() == packs_of(&to), "stopped after step {}, {step:?}: packs/ has {files:?}", i + 1);
    }
    ensure!(old > 0 && new > 0 && marked > 0, "{old} old, {new} new, {marked} marked");
    // The full copy of a reader, from an older folder of its own.
    let copy = make("pack-steps-copy")?;
    let r = Reader::open(&b, &env.dir("pack-steps-cache"), ReaderOptions::default()).map_err(s)?;
    let bucket_store = Arc::new(r.store().map_err(s)?);
    r.keep_copy(&copy, Default::default()).map_err(s)?;
    wait_for("the copy to answer", 60, || Ok(r.copy().is_some_and(|c| c.answers)))?;
    let sent = r.counters();
    ensure!(is(&r.serving(&bucket_store), &after)? && r.counters() == sent, "the full copy has other texts, or asked the bucket");
    r.stop_copy();
    Ok(json!({"steps": steps.len(), "oldState": old, "newState": new, "marked": marked}))
}

/// The joint of gates 7, 8, 9a and 9b (review/pack-int4.md): the body of the two tests with a bucket in memory
/// (crates/s3/src/packs_tests.rs), here on the S3 service of the run. The writer is in this process.
mod joint {
    include!("../../../s3/tests/support/pack_bucket_joint.rs");
}
use ::magpie_s3;

/// A panic of the body is the error of the test, and the other tests go on.
fn body(f: impl FnOnce() -> String) -> Res<Value> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map(|said| json!(said)).map_err(|e| e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|e| e.to_string())).unwrap_or_else(|| "a panic".into()))
}

pub fn traffic_a_reader_and_a_purge(env: &Env) -> Res<Value> {
    let mut out = Vec::new();
    for (name, ack) in [("disk", magpie_s3::Ack::Disk), ("bucket", magpie_s3::Ack::Bucket)] {
        let p = format!("pack-traffic-{name}");
        let (b, dir) = (env.bucket(&p)?, env.dir(&p));
        std::fs::create_dir_all(&dir).map_err(s)?;
        out.push(body(|| joint::traffic_and_a_purge(&b, &dir, ack, 60))?);
    }
    Ok(json!(out))
}

pub fn many_packs_and_a_large_one(env: &Env) -> Res<Value> {
    let (b, dir) = (env.bucket("pack-many")?, env.dir("pack-many"));
    std::fs::create_dir_all(&dir).map_err(s)?;
    body(|| joint::many_packs_and_a_large_one(&b, &dir))
}
