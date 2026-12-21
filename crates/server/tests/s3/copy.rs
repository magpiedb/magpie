//! A read-only server that keeps a full local copy: `--copy-dir`, `magpie_s3::Reader::keep_copy` (ANU-145, docs/S3.md
//! "A read-only server with a full local copy").

use std::collections::BTreeMap;
use std::path::Path;

use magpie_s3::{CopyOptions, CopyStatus, Reader, ReaderOptions};
use magpiedb::{internals, Filter, Sort, Span, Store, Text};

use super::sync::{shown, state_at, Grower, Seen};
use super::*;

/// Asks `questions` of a server that answers from its copy, and fails when they send a GET. The writer renews its lease
/// with a new manifest, and the server's timer fetches it, also while the questions run: such a round says nothing, and
/// the questions are asked again.
fn quiet_questions(srv: &Srv, proxy: &Proxy, questions: impl Fn() -> Res<Value>) -> Res<()> {
    for _ in 0..40 {
        let (whole, from) = (srv.storage()?["copy"].clone(), proxy.count(|_| true));
        questions()?;
        let sent: Vec<String> = proxy.seen().into_iter().skip(from).filter(|s| s.method == "GET" && !s.target.contains("list-type")).map(|s| s.target).collect();
        if whole["bytes"] != whole["targetBytes"] || sent.iter().any(|t| t.contains("/manifest/")) {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        ensure!(sent.is_empty(), "questions on the copy sent {} GETs: {sent:?}", sent.len());
        return Ok(());
    }
    Err("the writer made a manifest in each of 40 rounds".into())
}

fn metric(srv: &Srv, name: &str) -> Res<f64> {
    let mut c = TcpStream::connect(("127.0.0.1", srv.port)).map_err(s)?;
    write!(c, "GET /metrics HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n").map_err(s)?;
    let mut text = String::new();
    c.read_to_string(&mut text).map_err(s)?;
    let line = text.lines().find(|l| l.split([' ', '{']).next() == Some(name)).ok_or_else(|| format!("/metrics has no {name}"))?;
    line.rsplit(' ').next().and_then(|v| v.parse().ok()).ok_or_else(|| format!("no number: {line}"))
}

/// Waits until the copy of `srv` answers with write `seq` in it.
fn copy_at(srv: &Srv, seq: u64) -> Res<Value> {
    wait_for(&format!("the copy to answer with write {seq}"), 60, || srv.storage().map(|s| s["copy"]["answers"] == true && s["walSeq"].as_u64() >= Some(seq)))?;
    srv.storage()
}

/// The whole way of one server: it answers at once, fills its copy, answers from it with no request, follows the
/// writer, goes on without the bucket, starts again with no download; and the folders that it refuses.
pub fn a_server_answers_from_its_copy(env: &Env) -> Res<Value> {
    let p = "copy-srv";
    let w = Srv::writer(env, "copy-w", p, &env.dir("copy-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(145, 1000);
    let mut ops = Vec::new();
    let mut more = |n: usize, ops: &mut Vec<Op>| -> Res<()> {
        for _ in 0..n {
            let op = writes.next();
            send(w.port, &op)?;
            ops.push(op);
        }
        w.uploaded(records(&ops))
    };
    more(200, &mut ops)?;
    let proxy = env.proxy()?;
    let (cache, copy) = (env.dir("copy-cache"), env.dir("copy-copy"));
    let copy_arg = copy.to_string_lossy().into_owned();
    let flags = ["--copy-dir", &copy_arg, "--s3-refresh", "300ms"];
    // Each request for a file of the store waits for half a second: the copy takes seconds, and the answers do not wait
    // for it.
    proxy.add(Rule::on("GET", "/seg/", Fault::Delay(Duration::from_millis(500))));
    let r = Srv::reader_at(env, Some(&proxy.endpoint()), "copy-r", p, &cache, &flags)?;
    let spans = count_of(&r, json!({}))?;
    let first = r.storage()?;
    ensure!(first["copy"]["answers"] == false && spans == state(&ops).values().map(|t| t.spans.len() as u64).sum::<u64>(), "the first answer: {spans} spans, {first}");
    ensure!(r.output().contains(&format!("full copy in {copy_arg}")), "the start message does not name the copy: {}", r.output());
    proxy.clear();
    let now = copy_at(&r, records(&ops))?;
    check(&r, &state(&ops), usize::MAX, "the copy")?;
    ensure!(r.output().contains("questions run on the local disk now"), "{}", r.output());
    let c = &now["copy"];
    ensure!(c["bytes"] == c["targetBytes"] && c["bytes"].as_u64() > Some(100_000) && c["manifest"].is_u64() && c["ageMs"].is_i64() && c["lastError"].is_null() && c["syncs"].as_u64() >= Some(1), "{c}");
    // No question sends a request.
    quiet_questions(&r, &proxy, || check(&r, &state(&ops), usize::MAX, "the copy again"))?;
    // `/metrics` says the same.
    for (name, want) in [("magpie_s3_copy_answers", 1.0), ("magpie_s3_copy_bytes", c["bytes"].as_f64().unwrap_or(-1.0)), ("magpie_s3_copy_target_bytes", c["targetBytes"].as_f64().unwrap_or(-1.0)), ("magpie_s3_copy_manifest", c["manifest"].as_f64().unwrap_or(-1.0)), ("magpie_s3_copy_errors_total", 0.0)] {
        ensure!(metric(&r, name)? == want, "{name} is {}, not {want}", metric(&r, name)?);
    }
    ensure!(metric(&r, "magpie_s3_copy_fetched_bytes_total")? >= c["bytes"].as_f64().unwrap_or(f64::MAX) && metric(&r, "magpie_s3_copy_age_seconds")? >= 0.0, "the metrics of what was fetched");
    // It follows the writer: new traces, new versions, deletes, scores.
    for round in 0..5 {
        more(30, &mut ops)?;
        copy_at(&r, records(&ops))?;
        check(&r, &state(&ops), 40, &format!("the copy after round {round}"))?;
    }
    // A second server has no place in this folder, and a folder of something else is refused: before a byte changes.
    let refused = |name: &str, args: &[&str]| Srv::reader_at(env, env.endpoint.as_deref(), name, p, &env.dir(&format!("{name}-cache")), args).err().ok_or_else(|| format!("{name}: the server started"));
    let e = refused("copy-second", &flags)?;
    ensure!(e.contains("another read-only server keeps its copy in this folder"), "{e}");
    let plain = env.dir("copy-plain");
    let st = Store::open(&plain, store_opts()).map_err(s)?;
    st.write(vec![Span::new("t", "r", "agent_run", 1)]).map_err(s)?;
    st.close().map_err(s)?;
    let was = tree(&plain);
    let e = refused("copy-of-a-store", &["--copy-dir", &plain.to_string_lossy()])?;
    ensure!(e.contains("cannot keep a copy") && changes(&was, &tree(&plain)).is_empty(), "{e}; {:?}", changes(&was, &tree(&plain)));
    let foreign = env.dir("copy-foreign");
    std::fs::create_dir_all(&foreign).map_err(s)?;
    std::fs::write(foreign.join("notes.txt"), "of somebody").map_err(s)?;
    let e = refused("copy-of-nothing", &["--copy-dir", &foreign.to_string_lossy()])?;
    ensure!(e.contains("cannot keep a copy") && tree(&foreign).len() == 1, "{e}");
    let e = Srv::start_at(env, env.endpoint.as_deref(), "copy-writer", p, &["--dir", &plain.to_string_lossy(), "--copy-dir", &copy_arg]).err().ok_or("a writer took --copy-dir")?;
    ensure!(e.contains("--copy-dir is for --s3 with --read-only"), "{e}");
    // The bucket is away: the questions go on, and the status says since when.
    proxy.add(Rule::on("", "/", Fault::Cut));
    wait_for("the status to say that the bucket is away", 60, || r.storage().map(|s| s["lastRefreshError"].is_string()))?;
    check(&r, &state(&ops), 40, "the copy with no bucket")?;
    proxy.clear();
    wait_for("the refresh to work again", 60, || r.storage().map(|s| s["lastRefreshError"].is_null()))?;
    more(10, &mut ops)?;
    copy_at(&r, records(&ops))?;
    r.stop()?;
    // The next start: the folder is the newest state already, so no file comes.
    let r = Srv::reader_at(env, env.endpoint.as_deref(), "copy-r2", p, &cache, &flags)?;
    let now = copy_at(&r, records(&ops))?;
    ensure!(now["copy"]["fetchedFiles"] == 0, "a start on a whole copy fetched files: {}", now["copy"]);
    check(&r, &state(&ops), 40, "the copy after a start")?;
    r.kill();
    // Killed, and behind: only what came since.
    more(20, &mut ops)?;
    let r = Srv::reader_at(env, env.endpoint.as_deref(), "copy-r3", p, &cache, &flags)?;
    let now = copy_at(&r, records(&ops))?;
    let (n, _) = env.bucket(p)?.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    ensure!(now["copy"]["fetchedFiles"].as_u64() > Some(0) && now["copy"]["fetchedFiles"].as_u64() < Some(n.files.len() as u64), "{} of {} files came", now["copy"]["fetchedFiles"], n.files.len());
    check(&r, &state(&ops), usize::MAX, "the copy after a kill")?;
    r.stop()?;
    w.stop()?;
    Ok(json!({"writes": ops.len(), "afterAKill": now["copy"]["fetchedFiles"], "files": n.files.len()}))
}

/// No room for the copy: the server goes on with blocks from the bucket, and its status says why, with the numbers.
pub fn a_disk_that_is_too_small_for_the_copy(env: &Env) -> Res<Value> {
    let p = "copy-room";
    let w = Srv::writer(env, "copy-room-w", p, &env.dir("copy-room-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(146, 500);
    let mut ops = fill(&w, &mut writes, 60)?;
    w.uploaded(records(&ops))?;
    let copy = env.dir("copy-room-copy");
    let r = Srv::reader(env, "copy-room-r", p, &env.dir("copy-room-cache"), &["--copy-dir", &copy.to_string_lossy(), "--s3-refresh", "200ms", "--min-free-mb", "900000000"])?;
    wait_for("the status to say that there is no room", 30, || r.storage().map(|s| s["copy"]["lastError"].is_string()))?;
    let c = r.storage()?["copy"].clone();
    let e = c["lastError"].as_str().unwrap_or("");
    ensure!(e.contains("no room") && c["answers"] == false && c["bytes"] == 0 && c["targetBytes"].as_u64() > Some(0) && c["errors"].as_u64() > Some(0), "{c}");
    ensure!(r.output().contains("the local copy could not follow the bucket (questions go to the bucket"), "{}", r.output());
    ensure!(dir_bytes(&copy) == 0, "the folder of the copy has {} bytes", dir_bytes(&copy));
    // The questions go on, and follow the writer.
    for _ in 0..40 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(records(&ops))?;
    wait_for("the reader to follow", 30, || r.storage().map(|s| s["walSeq"].as_u64() >= Some(records(&ops))))?;
    check(&r, &state(&ops), usize::MAX, "a reader with no room for its copy")?;
    ensure!(metric(&r, "magpie_s3_copy_answers")? == 0.0 && metric(&r, "magpie_s3_copy_errors_total")? > 0.0, "the metrics");
    r.stop()?;
    w.stop()?;
    Ok(json!({"lastError": e}))
}

/// A reader of this process with a copy, and the store of the bucket.
struct Copied {
    r: Arc<Reader>,
    st: Arc<Store>,
}

impl Copied {
    fn start(b: &Arc<Bucket>, cache: &Path, copy: &Path) -> Res<Copied> {
        let r = Reader::open(b, cache, ReaderOptions::default()).map_err(s)?;
        let st = Arc::new(r.store().map_err(s)?);
        r.keep_copy(copy, CopyOptions::default()).map_err(s)?;
        Ok(Copied { r, st })
    }

    fn copy(&self) -> CopyStatus {
        self.r.copy().unwrap_or_default()
    }

    /// What the questions see now.
    fn shown(&self) -> Res<Seen> {
        shown(&self.r.serving(&self.st))
    }

    fn answers(&self, what: &str) -> Res<()> {
        wait_for(what, 60, || {
            let _ = self.r.refresh(&self.st);
            let c = self.copy();
            Ok(c.answers && c.manifest == Some(c.target_manifest) && self.r.json()["manifest"].as_u64() == Some(c.target_manifest))
        })
    }
}

/// A copy that cannot follow the bucket gives the questions back after a while, and takes them again when it can.
pub fn a_copy_that_cannot_follow_gives_the_questions_back(env: &Env) -> Res<Value> {
    let p = "copy-behind";
    // The patience of a copy is a quarter of the grace time of the writer: 500 ms.
    let mut g = Grower::start(env, p, &env.dir("copy-behind-w"), magpie_s3::WriterOptions { gc_grace: Duration::from_secs(2), ..quick() })?;
    g.put(30)?;
    g.upload()?;
    let d = env.dir("copy-behind-d");
    let c = Copied::start(&env.bucket(p)?, &env.dir("copy-behind-cache"), &d)?;
    c.answers("the copy to answer")?;
    ensure!(c.shown()? == *state_at(&g.at, g.w.writes)?, "the copy");
    // Another program holds the folder: no sync can run.
    let lock = internals::writer_lock(&d).map_err(s)?;
    let old = state_at(&g.at, g.w.writes)?.clone();
    g.put(5)?;
    let m = g.upload()?;
    let new = state_at(&g.at, m.wal_seq)?.clone();
    let t = Instant::now();
    c.r.refresh(&c.st).map_err(s)?;
    ensure!(c.shown()? == old && c.copy().answers, "the copy did not answer while it was only a moment behind");
    wait_for("the questions to go to the bucket", 30, || {
        c.r.refresh(&c.st).map_err(s)?;
        let now = c.shown()?;
        ensure!(now == old || now == new, "an answer of no state");
        Ok(now == new)
    })?;
    let after = t.elapsed();
    let st = c.copy();
    ensure!(!st.answers && after >= Duration::from_millis(500) && st.last_error.as_ref().is_some_and(|e| e.contains("another writer")) && st.errors > 0, "after {after:?}: {st:?}");
    ensure!(c.r.json()["manifest"].as_u64() == Some(m.n), "the status names manifest {}", c.r.json()["manifest"]);
    drop(lock);
    g.put(5)?;
    let m = g.upload()?;
    c.answers("the copy to answer again")?;
    let (st, now) = (c.copy(), c.shown()?);
    ensure!(now == *state_at(&g.at, m.wal_seq)? && st.last_error.is_none(), "the copy after it caught up shows the state before ({}): {st:?}", now == new);
    c.r.stop_copy();
    c.r.refresh(&c.st).map_err(s)?;
    ensure!(!c.copy().answers && c.shown()? == *state_at(&g.at, m.wal_seq)?, "after the copy was stopped the bucket answers");
    g.stop()?;
    Ok(json!({"tries": st.errors}))
}

/// Wrong bytes in a file of the copy: the question that meets them gets the right answer from the bucket, every file is
/// then checked, only the wrong one comes again, and the copy answers again.
pub fn a_damaged_copy_is_repaired(env: &Env) -> Res<Value> {
    let p = "copy-damage";
    let mut g = Grower::start(env, p, &env.dir("copy-damage-w"), quick())?;
    g.put(60)?;
    let m = g.upload()?;
    let d = env.dir("copy-damage-d");
    let c = Copied::start(&env.bucket(p)?, &env.dir("copy-damage-cache"), &d)?;
    c.answers("the copy to answer")?;
    c.r.stop_copy();
    drop(c);
    // While no server runs: every block of every text file is wrong, and its end is right.
    let mut wrong = 0;
    for (name, at) in m.files.iter().filter(|(n, at)| n.ends_with(".store") && !n.starts_with("traces/") && at.size > 600) {
        let path = d.join(name);
        let mut b = std::fs::read(&path).map_err(s)?;
        let n = b.len();
        (8..n - 500).for_each(|i| b[i] ^= 0x55);
        std::fs::write(&path, &b).map_err(s)?;
        ensure!(internals::file_ok(&path, false) && !internals::file_ok(&path, true) && at.size == n as u64, "{name}: the test broke its end");
        wrong += 1;
    }
    ensure!(wrong > 0, "no text file is large enough");
    let c = Copied::start(&env.bucket(p)?, &env.dir("copy-damage-cache2"), &d)?;
    c.answers("the copy to answer after the start")?;
    ensure!(c.copy().fetched_files == 0, "the wrong bytes were found at the start: the docs say that they are not");
    // Every span with its text: this reads every block of every text file.
    let ids: Vec<String> = state_at(&g.at, m.wal_seq)?.keys().cloned().collect();
    let texts = |st: &Store| ids.iter().map(|t| st.get_trace(t)).collect::<magpiedb::Result<Vec<Vec<Span>>>>();
    let want = texts(&g.w.store).map_err(s)?;
    ensure!(c.r.query(&c.st, texts).map_err(s)? == want, "the question that met the wrong bytes got another answer");
    let seen = c.copy();
    ensure!(seen.errors == 1 || seen.answers, "nothing says that a question met an error: {seen:?}");
    c.answers("the copy to answer after the repair")?;
    let now = c.copy();
    ensure!(now.fetched_files == wrong && now.last_error.is_none(), "{wrong} files were wrong: {now:?}");
    ensure!(texts(&c.r.serving(&c.st)).map_err(s)? == want, "the copy after the repair");
    // A question that is wrong itself says nothing about the copy.
    let bad = Filter { text: Some(Text::Words(String::new())), ..Default::default() };
    ensure!(c.r.query(&c.st, |st| st.search(&bad, Sort::Newest, 10)).is_err() && c.copy().answers, "a refused question took the copy away");
    c.r.stop_copy();
    g.stop()?;
    Ok(json!({"wrongFiles": wrong}))
}

/// The folder of a copy follows the bucket also to another store: the prefix was emptied, and a new store is there.
pub fn a_copy_goes_to_the_store_that_is_there(env: &Env) -> Res<Value> {
    let (p, d) = ("copy-other", env.dir("copy-other-d"));
    let mut g = Grower::start(env, p, &env.dir("copy-other-w"), quick())?;
    for _ in 0..4 {
        g.put(10)?;
        g.upload()?;
    }
    let b = env.bucket(p)?;
    let c = Copied::start(&b, &env.dir("copy-other-cache"), &d)?;
    c.answers("the copy of the first store")?;
    c.r.stop_copy();
    drop(c);
    let first = g.direct.newest().map_err(s)?.ok_or("no manifest")?.0;
    g.stop()?;
    ensure!(magpie_s3::testing::delete_all_under(&b).map_err(s)? > 0, "nothing was deleted");
    let mut g = Grower::start(env, p, &env.dir("copy-other-w2"), quick())?;
    g.put(7)?;
    let m = g.upload()?;
    ensure!(m.n < first.n && m.store_id != first.store_id && m.store_id.is_some(), "the second store is at manifest {}, the first was at {}", m.n, first.n);
    let c = Copied::start(&b, &env.dir("copy-other-cache2"), &d)?;
    c.answers("the copy of the second store")?;
    ensure!(c.shown()? == *state_at(&g.at, m.wal_seq)?, "the copy shows another store");
    c.r.stop_copy();
    // But a writer does not start on the copy of the first store, and a store with writes is never a copy.
    g.stop()?;
    Ok(json!({"firstStoreWasAtManifest": first.n, "secondAt": m.n}))
}

/// A busy writer, a slow service and a short patience: the questions go between the copy and the bucket all the time.
/// Every answer is of one manifest, and no answer is older than the one before.
pub fn answers_never_go_back(env: &Env) -> Res<Value> {
    let p = "copy-back";
    // The patience: 100 ms.
    let mut g = Grower::start(env, p, &env.dir("copy-back-w"), magpie_s3::WriterOptions { gc_grace: Duration::from_millis(400), gc_interval: Duration::from_secs(3600), ..quick() })?;
    g.put(40)?;
    g.upload()?;
    let proxy = env.proxy()?;
    let b = env.bucket_at(p, Some(&proxy.endpoint()))?;
    let c = Copied::start(&b, &env.dir("copy-back-cache"), &env.dir("copy-back-d"))?;
    c.answers("the copy to answer")?;
    proxy.add(Rule::on("GET", "/seg/", Fault::Delay(Duration::from_millis(40))));
    let states: Mutex<BTreeMap<u64, Seen>> = Mutex::new(g.at.clone());
    let done = AtomicBool::new(false);
    let (looks, from_copy) = std::thread::scope(|scope| -> Res<(u64, [u64; 2])> {
        let refresher = scope.spawn(|| {
            while !done.load(Relaxed) {
                let _ = c.r.refresh(&c.st);
                std::thread::sleep(Duration::from_millis(15));
            }
        });
        let asks = scope.spawn(|| -> Res<(u64, [u64; 2])> {
            let (mut last, mut n, mut by) = (0, 0, [0u64; 2]);
            while !done.load(Relaxed) {
                by[usize::from(c.copy().answers)] += 1;
                let now = c.r.query(&c.st, |st| Ok(shown(st))).map_err(s)??;
                // (The bucket has a state a moment before this test notes it.)
                let mut at = None;
                for _ in 0..500 {
                    at = states.lock().unwrap().iter().filter(|(_, v)| **v == now).map(|(k, _)| *k).max();
                    if at.is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let at = at.ok_or("an answer of no manifest")?;
                ensure!(at >= last, "an answer went back from write {last} to {at}");
                (last, n) = (at, n + 1);
            }
            Ok((n, by))
        });
        let mut run = || -> Res<()> {
            for _ in 0..60 {
                let m = g.step()?;
                states.lock().unwrap().extend(g.at.range(m.wal_seq.saturating_sub(20)..).map(|(k, v)| (*k, v.clone())));
            }
            Ok(())
        };
        let ran = run();
        done.store(true, Relaxed);
        let res = asks.join().map_err(|_| "the asking thread panicked")?;
        refresher.join().map_err(|_| "the refreshing thread panicked")?;
        ran.and(res)
    })?;
    proxy.clear();
    c.answers("the copy to answer at the end")?;
    ensure!(c.shown()? == *state_at(&g.at, g.w.writes)?, "the copy at the end");
    ensure!(from_copy[0] > 5 && from_copy[1] > 5, "the questions did not go between the two: {from_copy:?} on the bucket and on the copy");
    c.r.stop_copy();
    g.stop()?;
    Ok(json!({"answers": looks, "onTheBucket": from_copy[0], "onTheCopy": from_copy[1], "syncs": c.copy().syncs}))
}

/// A writer that uploads all the time, and a download of each step that takes longer than the time to the next one: the
/// copy is never equal to the newest manifest, and it keeps the questions, because its state is young. (It once gave
/// them back for ever, when only the time since it was last EQUAL was counted.)
pub fn a_copy_that_is_one_step_behind_keeps_the_questions(env: &Env) -> Res<Value> {
    let p = "copy-busy";
    // The patience: 8 s. A step of the copy takes about 1 s, so its state gets to about 2 s.
    let patience = Duration::from_secs(8) * scale() as u32;
    let mut g = Grower::start(env, p, &env.dir("copy-busy-w"), magpie_s3::WriterOptions { gc_grace: patience * 4, gc_interval: Duration::from_secs(3600), ..quick() })?;
    g.put(40)?;
    g.upload()?;
    let proxy = env.proxy()?;
    let b = env.bucket_at(p, Some(&proxy.endpoint()))?;
    let c = Copied::start(&b, &env.dir("copy-busy-cache"), &env.dir("copy-busy-d"))?;
    c.answers("the copy to answer")?;
    proxy.add(Rule::on("GET", "/seg/", Fault::Delay(Duration::from_millis(50))));
    let (done, newest) = (AtomicBool::new(false), AtomicU64::new(0));
    let seen = std::thread::scope(|scope| -> Res<[u64; 4]> {
        let looks = scope.spawn(|| {
            let mut n = [0u64; 4]; // the looks, the ones that found the copy equal, the ones on the bucket, the oldest state
            while !done.load(Relaxed) {
                let _ = c.r.refresh(&c.st);
                let now = c.copy();
                n[0] += 1;
                n[1] += u64::from(now.manifest == Some(newest.load(Relaxed)));
                n[2] += u64::from(!now.answers);
                n[3] = n[3].max(now.age_ms.unwrap_or(0) as u64);
                std::thread::sleep(Duration::from_millis(50));
            }
            n
        });
        let t = Instant::now();
        let mut run = || -> Res<()> {
            while t.elapsed() < patience * 5 / 2 {
                newest.store(g.step()?.n, Relaxed);
            }
            Ok(())
        };
        let ran = run();
        done.store(true, Relaxed);
        let n = looks.join().map_err(|_| "the looking thread panicked")?;
        ran.and(Ok(n))
    })?;
    let syncs = c.copy().syncs;
    ensure!(seen[0] > 20 && syncs > 5 && seen[1] * 2 < seen[0], "the copy was equal to the bucket too often for this test: {seen:?}, {syncs} syncs");
    ensure!(seen[2] == 0, "the copy gave the questions back {} times in {} looks, with a state of at most {} ms", seen[2], seen[0], seen[3]);
    ensure!(u128::from(seen[3]) < patience.as_millis(), "the age of the copy went to {} ms", seen[3]);
    proxy.clear();
    c.answers("the copy to answer at the end")?;
    ensure!(c.shown()? == *state_at(&g.at, g.w.writes)?, "the copy at the end");
    c.r.stop_copy();
    g.stop()?;
    Ok(json!({"looks": seen[0], "equalToTheBucket": seen[1], "onTheBucket": seen[2], "oldestMs": seen[3], "syncs": syncs}))
}

/// What the first question of each of the 8 kinds of F145 costs a read-only server in requests and bytes: with blocks
/// from the bucket (a new server with an empty cache for each question), and with a full copy. Counts, no times.
/// `S3_COPY_RESULT=<file>` writes them to a file.
pub fn first_questions_with_and_without_a_copy(env: &Env) -> Res<Value> {
    let p = "copy-cold";
    let dir = env.dir("copy-cold-w");
    let b = env.bucket(p)?;
    let up = prepare(&b, &dir, quick()).map_err(s)?;
    let st = Store::open(&dir, store_opts()).map_err(s)?;
    let up = up.attach(&st).map_err(s)?;
    let mut rng = Rng(0x00C0_145D);
    let day = 24 * 3600 * 1000i64;
    let start = 1_764_000_000_000i64;
    let (models, tools) = (["m-small", "m-medium", "m-large"], ["read_file", "run_tests", "search"]);
    // 12,000 traces of 5 spans over ten days, in 6 commits.
    let traces = 12_000u64;
    for t in 0..traces {
        let at = start + (t as i64) * 10 * day / traces as i64;
        let spans: Vec<Span> = (0..5u64)
            .map(|i| {
                let kind = ["agent_run", "model_generation", "tool_call", "model_generation", "tool_call"][i as usize];
                let mut sp = Span::new(format!("{t:032x}"), format!("{i:016x}"), kind, at + i as i64);
                sp.parent_span_id = (i > 0).then(|| format!("{:016x}", 0));
                sp.name = if i == 0 { "agent".into() } else { format!("step {i}") };
                sp.input = format!("{} open the report and compare {}", if rng.below(3000) == 0 { "zyxrare" } else { "plain" }, rng.text(500));
                sp.user_id = Some(format!("user-{}", t % 300));
                if kind == "model_generation" {
                    sp.model = Some(models[rng.below(3) as usize].into());
                    (sp.input_tokens, sp.output_tokens) = (500 + rng.below(500), rng.below(300));
                } else if kind == "tool_call" {
                    sp.name = tools[rng.below(3) as usize].into();
                    if rng.below(40) == 0 {
                        sp.status = magpiedb::Status::Error;
                        sp.error = Some("the tool did not answer".into());
                    }
                }
                sp
            })
            .collect();
        st.write(spans).map_err(s)?;
        if t % 2000 == 1999 {
            st.commit().map_err(s)?;
        }
    }
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    let last_day = start + 9 * day;
    let questions: Vec<(&str, &str, String, Value)> = vec![
        ("one whole trace by its id", "GET", format!("/v1/traces/{:032x}", traces / 2), Value::Null),
        ("count of the spans with a rare word", "POST", "/v1/count".into(), json!({"filter": {"text": {"words": "zyxrare"}}})),
        ("the 50 newest spans with a common word", "POST", "/v1/search".into(), json!({"filter": {"text": {"words": "report"}}, "limit": 50})),
        ("count of an exact phrase", "POST", "/v1/count".into(), json!({"filter": {"text": {"phrase": "open the report and compare"}}})),
        ("the 50 newest traces of one user", "POST", "/v1/traces/find".into(), json!({"filter": {"userId": "user-7"}, "limit": 50})),
        ("tokens per model, last day", "POST", "/v1/aggregate".into(), json!({"filter": {"from": last_day}, "groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens"]})),
        ("traces where a tool failed and a given model ran", "POST", "/v1/traces/find".into(), json!({"anySpan": [{"kind": "tool_call", "hasError": true}, {"model": "m-large"}], "limit": 50})),
        ("count of the tool calls with a common word, last day", "POST", "/v1/count".into(), json!({"filter": {"text": {"words": "report"}, "kind": "tool_call", "from": last_day}})),
    ];
    let ask = |srv: &Srv, method: &str, path: &str, body: &Value| if method == "GET" { srv.get(path) } else { srv.post(path, body) };
    let cost = |srv: &Srv| -> Res<(u64, u64)> {
        let s = srv.storage()?;
        Ok((s["wire"]["get"].as_u64().unwrap_or(0), s["fetchedBytes"].as_u64().unwrap_or(0) + s["copy"]["fetchedBytes"].as_u64().unwrap_or(0)))
    };
    let copy = env.dir("copy-cold-copy");
    let with = Srv::reader(env, "copy-cold-r", p, &env.dir("copy-cold-cache"), &["--s3-refresh", "15m", "--copy-dir", &copy.to_string_lossy()])?;
    copy_at(&with, m.wal_seq)?;
    let filled = cost(&with)?;
    let mut rows = Vec::new();
    for (i, (what, method, path, body)) in questions.iter().enumerate() {
        let without = Srv::reader(env, &format!("copy-cold-{i}"), p, &env.dir(&format!("copy-cold-cache-{i}")), &["--s3-refresh", "15m"])?;
        let open = cost(&without)?;
        let a = ask(&without, method, path, body)?;
        let after = cost(&without)?;
        let before = cost(&with)?;
        let c = ask(&with, method, path, body)?;
        let on_copy = cost(&with)?;
        ensure!(a == c, "{what}: the answer of the copy differs from the answer of the bucket: {a} {c}");
        ensure!(!["null", "[]"].contains(&a.to_string().as_str()) && a["count"] != 0 && a["hits"].as_array().is_none_or(|h| !h.is_empty()), "{what}: an empty answer tests nothing: {a}");
        ensure!(on_copy == before, "{what}: a question on the copy sent a request");
        rows.push(json!({"question": what, "fromTheBucket": {"gets": after.0 - open.0, "bytes": after.1 - open.1}, "onTheCopy": {"gets": on_copy.0 - before.0, "bytes": on_copy.1 - before.1}, "open": {"gets": open.0, "bytes": open.1}}));
        without.stop()?;
    }
    let out = json!({
        "test": "copy_first_questions_with_and_without_a_copy", "what": "GET requests and bytes of the first question of each kind: a new read-only magpie-server with an empty cache dir for each question, and one with a full copy (--copy-dir). Counts, no times (not timed)",
        "service": env.service(), "limits": "one synthetic store; blocks of 256 KB; the counts depend on the sizes of the files",
        "store": {"spans": traces * 5, "traces": traces, "files": m.files.len(), "bytes": m.bytes()},
        "theFillOfTheCopyWithTheOpen": {"gets": filled.0, "bytes": filled.1}, "questions": rows,
    });
    if let Some(path) = std::env::var_os("S3_COPY_RESULT") {
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).map_err(s)?)).map_err(s)?;
    }
    with.stop()?;
    Ok(out["questions"].clone())
}
