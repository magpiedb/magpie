//! Review tests of the reader cache repair (ANU-160): a real MinIO, the public API only, so the same file also builds
//! on a commit before the repair.
//!
//! MINIO_BIN=<minio> cargo test --release -p magpie-s3 --test reader_cache_review -- --nocapture --test-threads=1
//!
//! Without `MINIO_BIN` each test prints SKIPPED, which is not a pass. `REVIEW_SECS` (60): how long the stress runs.
//! `REVIEW_KILLS` (50): how many kills. Made-up texts only.
//!
//! The MinIO of a run is not stopped at the end (a static is never dropped): stop it by hand, and delete
//! `magpie-review-<pid>` in the temp dir.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use magpie_s3::{Bucket, Reader, ReaderOptions, WriterOptions, CACHE_NOTE};
use magpiedb::Store;

const USER: &str = "magpie-test-user";
const PASS: &str = "magpie-test-not-a-secret";
const BUCKET: &str = "magpie-review";
/// In the text of every span of a round, with the round's number after it.
const WORD: &str = "qzxroundword";
/// In the name of every score of a round: a `.fast` block holds it as plain bytes.
const SCORE: &str = "qzxplantedscore";
const TRACES: u64 = 6;
const SPANS: u64 = 3;

struct Minio {
    child: Child,
    endpoint: String,
    work: PathBuf,
}

impl Drop for Minio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

/// One MinIO for the tests of this process. None: no binary.
fn minio() -> Option<&'static Minio> {
    static M: OnceLock<Option<Minio>> = OnceLock::new();
    M.get_or_init(|| {
        if let Ok(endpoint) = std::env::var("REVIEW_ENDPOINT") {
            // The child of the kill test: the MinIO of its parent.
            return Some(Minio { child: Command::new("true").spawn().unwrap(), endpoint, work: PathBuf::from("/nonexistent-review") });
        }
        let bin = std::env::var_os("MINIO_BIN")?;
        let work = std::env::temp_dir().join(format!("magpie-review-{}", std::process::id()));
        std::fs::create_dir_all(work.join("minio").join(BUCKET)).unwrap();
        let log = std::fs::File::create(work.join("minio.log")).unwrap();
        let child = Command::new(bin)
            .args(["server", "--address", "127.0.0.1:0"])
            .arg(work.join("minio"))
            .envs([("MINIO_ROOT_USER", USER), ("MINIO_ROOT_PASSWORD", PASS), ("MINIO_BROWSER", "off")])
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        let endpoint = loop {
            let text = std::fs::read_to_string(work.join("minio.log")).unwrap_or_default();
            let port = text.lines().find_map(|l| l.split_once("API: http://")?.1.split_whitespace().next()?.parse::<std::net::SocketAddr>().ok().map(|a| a.port()).filter(|&p| p != 0));
            if let Some(p) = port {
                break format!("http://127.0.0.1:{p}");
            }
            assert!(Instant::now() < end, "MinIO did not name its port: {text}");
            std::thread::sleep(Duration::from_millis(50));
        };
        std::thread::sleep(Duration::from_millis(500));
        Some(Minio { child, endpoint, work })
    })
    .as_ref()
}

fn bucket(m: &Minio, prefix: &str) -> Arc<Bucket> {
    for (k, v) in [("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")] {
        std::env::set_var(k, v);
    }
    Bucket::open(&format!("s3://{BUCKET}/{prefix}"), Some(&m.endpoint)).unwrap()
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 24
    }
    fn text(&mut self, words: usize) -> String {
        (0..words).map(|_| format!("w{:x} ", self.next() % 5000)).collect()
    }
}

/// The writer's side: a store in a folder that uploads to the bucket.
struct Writer {
    store: Store,
    up: magpie_s3::Uploader,
    rng: Rng,
    /// The rounds whose traces are in the store.
    live: BTreeSet<u64>,
    /// (the number of a manifest, the rounds that were live at it), in order. A manifest between two of them (a merge, a
    /// step of a purge) has the state of the one before or of the one after.
    history: Arc<Mutex<Vec<(u64, BTreeSet<u64>)>>>,
}

impl Writer {
    fn start(b: &Arc<Bucket>, dir: &Path, grace: Duration) -> Writer {
        let opts = WriterOptions { take_over: true, upload_interval: Duration::from_millis(20), lease: Duration::from_secs(2), gc_grace: grace, gc_interval: Duration::from_millis(100), ..Default::default() };
        let p = magpie_s3::prepare(b, dir, opts).unwrap();
        let store = Store::open(dir, magpiedb::Options { durability: magpiedb::Durability::None, commit_interval: None, ..Default::default() }).unwrap();
        let up = p.attach(&store).unwrap();
        let mut w = Writer { store, up, rng: Rng(11), live: BTreeSet::new(), history: Arc::default() };
        // Traces that stay: the newest manifest always names files with blocks worth keeping.
        let mut spans = Vec::new();
        for t in 0..40 {
            for i in 0..SPANS {
                let mut s = magpiedb::Span::new(format!("base-{t}"), format!("s{i}"), "agent_run", 1_700_000_000_000 + i as i64);
                (s.input, s.output) = (format!("basewords stay here {}", w.rng.text(300)), w.rng.text(300));
                spans.push(s);
            }
        }
        w.store.write(spans).unwrap();
        w.point();
        w
    }

    /// Commits, waits for the bucket, and notes the state under the log record of the manifest.
    fn point(&mut self) {
        self.store.commit().unwrap();
        let at = self.up.wait_uploaded(Duration::from_secs(60)).unwrap();
        if std::env::var("REVIEW_HISTORY").is_ok() {
            println!("REVIEW-POINT manifest {} record {} point {} live {:?}", at.manifest, at.wal_seq, at.point, self.live);
        }
        self.history.lock().unwrap().push((at.manifest, self.live.clone()));
    }

    fn write_round(&mut self, r: u64) {
        let (mut spans, mut scores) = (Vec::new(), Vec::new());
        for t in 0..TRACES {
            for i in 0..SPANS {
                let mut s = magpiedb::Span::new(format!("r{r}-t{t}"), format!("s{i}"), "agent_run", 1_700_000_100_000 + (r * 10 + i) as i64);
                (s.input, s.output) = (format!("{WORD}{r} common {}", self.rng.text(250)), self.rng.text(250));
                spans.push(s);
            }
            scores.push(serde_json::from_value::<magpiedb::Score>(serde_json::json!({"traceId": format!("r{r}-t{t}"), "name": format!("{SCORE}{r}x{t}"), "value": 0.5, "at": 1_700_000_100_000i64})).unwrap());
        }
        self.store.write(spans).unwrap();
        self.store.write_scores(scores).unwrap();
        self.live.insert(r);
        self.point();
    }

    fn delete_round(&mut self, r: u64) {
        for t in 0..TRACES {
            self.store.delete_trace(&format!("r{r}-t{t}")).unwrap();
        }
        self.live.remove(&r);
        self.point();
    }

    /// The deleted documents leave the files; the manifest after it names new files.
    fn purge(&mut self) -> u64 {
        let removed = self.store.purge_deleted().unwrap().docs_removed;
        self.point();
        removed
    }
}

/// `block_prefix` of the reader: the names of a key's blocks, without the number.
fn prefix_of(key: &str) -> String {
    key.strip_prefix("seg/").unwrap_or(key).replace('/', "_")
}

fn named(b: &Bucket) -> (u64, HashSet<String>) {
    let m = b.newest().unwrap().unwrap().0;
    (m.n, m.files.values().map(|at| prefix_of(&at.key)).collect())
}

/// What a cache dir holds: (files that are no block of a named key, all bytes, the count of files, files with a
/// planted word as plain bytes). The note is not counted.
fn dir_state(cache: &Path, named: &HashSet<String>) -> (Vec<String>, u64, u64, Vec<String>) {
    let (mut strangers, mut bytes, mut files, mut planted) = (Vec::new(), 0, 0, Vec::new());
    for e in std::fs::read_dir(cache).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == CACHE_NOTE {
            continue;
        }
        let Ok(data) = std::fs::read(e.path()) else { continue }; // (it went between the list and the read)
        files += 1;
        bytes += data.len() as u64;
        if !name.rsplit_once('@').is_some_and(|(file, _)| named.contains(file)) {
            strangers.push(name.clone());
        }
        if [WORD, SCORE].iter().any(|w| data.windows(w.len()).any(|x| x == w.as_bytes())) {
            planted.push(name);
        }
    }
    (strangers, bytes, files, planted)
}

/// One answer of a reader: the manifest that its store had loaded before, the one its folders showed after, the round
/// asked, what came.
struct Seen {
    reader: usize,
    before: u64,
    after: u64,
    round: u64,
    /// (spans with the word of the round, all spans, the first span of the round is there and has its word)
    got: (u64, u64, bool),
}

/// The manifest that the store has loaded: a query that starts now sees this one or a newer one.
fn shown(r: &Reader) -> u64 {
    r.json()["manifest"].as_u64().unwrap()
}

fn kind_of(e: &str) -> String {
    if e.contains("is not in the bucket any more") {
        "a deleted object (GET 404)".into()
    } else if e.contains("newest manifest could not be loaded") {
        "a deleted object, and the newest manifest could not be loaded".into()
    } else {
        // (No number and no key in the name of a kind.)
        e.chars().filter(|c| !c.is_ascii_digit()).take(90).collect()
    }
}

/// (b) One writer and three readers for `REVIEW_SECS`. Prints one line of JSON with the counts; panics at the end if a
/// promise is broken, after all of them were looked at.
#[test]
fn one_writer_and_three_readers() {
    let Some(m) = minio() else { return println!("SKIPPED: no MINIO_BIN") };
    let secs: u64 = std::env::var("REVIEW_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let work = m.work.join("stress");
    let b = bucket(m, "stress");
    let grace = Duration::from_millis(std::env::var("REVIEW_GRACE_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(1000));
    let mut w = Writer::start(&b, &work.join("writer"), grace);
    w.write_round(0);
    let history = w.history.clone();
    // Small blocks; the default; small blocks and a cache that is always full.
    let mut opts = vec![(8u64 << 10, 1u64 << 30), (256 << 10, 1 << 30), (8 << 10, 48 << 10)];
    let mut caches: Vec<PathBuf> = (0..3).map(|i| work.join(format!("cache-{i}"))).collect();
    // `REVIEW_SHARED`: the readers 0 and 1 use ONE cache dir (not refused today). The end checks of the folder then
    // say what two readers leave there.
    let shared = std::env::var("REVIEW_SHARED").is_ok();
    if shared {
        (opts[1], caches[1]) = (opts[0], caches[0].clone());
    }
    // `REVIEW_COPY`: a fourth reader that keeps a full copy and answers from it.
    let with_copy = std::env::var("REVIEW_COPY").is_ok();
    if with_copy {
        opts.push((8 << 10, 1 << 30));
        caches.push(work.join("cache-3"));
    }
    let readers: Vec<(Arc<Reader>, Arc<Store>)> = (0..opts.len())
        .map(|i| {
            let r = Reader::open(&bucket(m, "stress"), &caches[i], ReaderOptions { block_bytes: opts[i].0, cache_bytes: opts[i].1, refresh: None }).unwrap();
            let s = Arc::new(r.store().unwrap());
            if i == 3 {
                r.keep_copy(&work.join("copy"), magpie_s3::CopyOptions { min_free_bytes: Some(0), ..Default::default() }).unwrap();
            }
            (r, s)
        })
        .collect();
    let (uploaded, copy_answered) = (AtomicU64::new(0), AtomicU64::new(0));
    let (stop, newest_round) = (AtomicBool::new(false), AtomicU64::new(0));
    let seen: Mutex<Vec<Seen>> = Mutex::default();
    let errors: Mutex<BTreeMap<String, u64>> = Mutex::default();
    let (refreshes, refresh_errors, planted_seen) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let mut rounds = 0;
    let mut removed = 0;
    std::thread::scope(|scope| {
        for (i, (r, s)) in readers.iter().enumerate() {
            let (stop, errors, refreshes, refresh_errors) = (&stop, &errors, &refreshes, &refresh_errors);
            scope.spawn(move || {
                while !stop.load(Relaxed) {
                    match r.refresh(s) {
                        Ok(_) => refreshes.fetch_add(1, Relaxed),
                        Err(e) => {
                            *errors.lock().unwrap().entry(format!("refresh: {}", kind_of(&e.to_string()))).or_default() += 1;
                            refresh_errors.fetch_add(1, Relaxed)
                        }
                    };
                    std::thread::sleep(Duration::from_millis(15));
                }
            });
            for k in 0..4u64 {
                let (newest_round, seen, uploaded, copy_answered) = (&newest_round, &seen, &uploaded, &copy_answered);
                scope.spawn(move || {
                    let mut rng = Rng(100 + i as u64 * 10 + k);
                    let mut mine = Vec::new();
                    while !stop.load(Relaxed) {
                        let newest = newest_round.load(Relaxed);
                        let round = newest.saturating_sub(rng.next() % 5);
                        let f: magpiedb::Filter = serde_json::from_value(serde_json::json!({"text": {"words": format!("{WORD}{round}")}})).unwrap();
                        let before = shown(r);
                        let res = r.query(s, |s| {
                            let words = s.count(&f)?;
                            let all = s.count(&magpiedb::Filter::default())?;
                            let span = s.get_span(&format!("r{round}-t0"), "s0")?;
                            Ok((words, all, span.map(|sp| sp.input.starts_with(&format!("{WORD}{round} common ")))))
                        });
                        // The folders move before the store loads: no query that ended saw a newer manifest than this.
                        // (While a copy answers the folders stand still: there the bound is the newest manifest that the
                        // writer waited for, and one state more, see the check.)
                        let after = if i == 3 { u64::MAX - uploaded.load(Relaxed) } else { r.manifest() };
                        if i == 3 && r.copy().is_some_and(|c| c.answers) {
                            copy_answered.fetch_add(1, Relaxed);
                        }
                        match res {
                            // A span with another text is its own kind of wrong: never "not there".
                            Ok((_, _, Some(false))) => panic!("reader {i}: the first span of round {round} has another text"),
                            Ok((words, all, span)) => mine.push(Seen { reader: i, before, after, round, got: (words, all, span.is_some()) }),
                            Err(e) => *errors.lock().unwrap().entry(format!("query: {}", kind_of(&e.to_string()))).or_default() += 1,
                        }
                    }
                    seen.lock().unwrap().append(&mut mine);
                });
            }
        }
        // The writer: a new round, the round of two before goes, the purge; the cleanup follows `grace` later.
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            rounds += 1;
            w.write_round(rounds);
            newest_round.store(rounds, Relaxed);
            if rounds >= 2 {
                w.delete_round(rounds - 2);
                removed += w.purge();
            }
            uploaded.store(w.history.lock().unwrap().last().unwrap().0, Relaxed);
            if rounds % 5 == 0 && caches.iter().any(|c| !dir_state(c, &HashSet::new()).3.is_empty()) {
                planted_seen.fetch_add(1, Relaxed);
            }
        }
        // The end: every round goes, and the cleanup deletes what the newest manifest does not name.
        for r in w.live.clone() {
            w.delete_round(r);
        }
        removed += w.purge();
        let wait = Instant::now() + Duration::from_secs(60);
        loop {
            let (names, there) = (named(&b).1, b.list("seg").unwrap());
            if there.iter().all(|o| names.contains(&prefix_of(&o.key))) {
                break;
            }
            assert!(Instant::now() < wait, "the cleanup did not end");
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(300)); // queries on the last state too
        stop.store(true, Relaxed);
    });
    // The queries ended. A last refresh of each reader.
    let (n, names) = named(&b);
    let mut broken = Vec::new();
    let mut ends = Vec::new();
    for (i, (r, s)) in readers.iter().enumerate() {
        for _ in 0..3 {
            let _ = r.refresh(s);
        }
        // A copy moves after its download.
        let end = Instant::now() + Duration::from_secs(20);
        while i == 3 && r.json()["manifest"].as_u64() != Some(n) && Instant::now() < end {
            let _ = r.refresh(s);
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = r.refresh(s);
        let j = r.json();
        // (A copy that has the files of a manifest keeps the number it shows when only the lease was renewed.)
        if j["manifest"].as_u64() != Some(n) && i != 3 {
            broken.push(format!("reader {i} shows manifest {} and the newest is {n}", j["manifest"]));
        }
        let (strangers, bytes, files, planted) = dir_state(&caches[i], &names);
        if !strangers.is_empty() {
            broken.push(format!("reader {i}: {} files in the cache dir are no block of a key of manifest {n}, for example {:?}", strangers.len(), &strangers[..strangers.len().min(3)]));
        }
        if !planted.is_empty() {
            broken.push(format!("reader {i}: {} files of the cache dir hold a planted word as plain bytes", planted.len()));
        }
        if j["cache"]["bytes"].as_u64() != Some(bytes) || j["cache"]["blocks"].as_u64() != Some(files) {
            broken.push(format!("reader {i}: the cache counts {} bytes in {} blocks, the folder holds {bytes} bytes in {files} files", j["cache"]["bytes"], j["cache"]["blocks"]));
        }
        ends.push(serde_json::json!({"blocks": files, "bytes": bytes, "strangers": strangers.len(), "withPlantedBytes": planted.len(), "hits": j["cache"]["hits"], "misses": j["cache"]["misses"],
            "evicted": j["cache"]["evicted"], "notFound": j["notFound"], "retries": j["retries"], "refreshes": j["refreshes"]}));
    }
    // Every answer against the writer's states between the record shown before and the one shown after.
    let history = history.lock().unwrap().clone();
    if std::env::var("REVIEW_HISTORY").is_ok() {
        println!("REVIEW-HISTORY {:?}", &history[..history.len().min(14)]);
    }
    let lowest = |n: u64| history.iter().rposition(|(m, _)| *m <= n).unwrap_or(0);
    let highest = |n: u64| match n > u64::MAX / 2 {
        // The reader with a copy: the newest manifest the writer had waited for, and the three points of its next round.
        true => (history.iter().position(|(m, _)| *m >= u64::MAX - n).unwrap_or(history.len() - 1) + 3).min(history.len() - 1),
        false => history.iter().position(|(m, _)| *m >= n).unwrap_or(history.len() - 1),
    };
    let seen = seen.into_inner().unwrap();
    let mut wrong = 0;
    for a in &seen {
        // The three questions of one query can each see another state: a refresh between them is allowed.
        let states = || (lowest(a.before)..=highest(a.after)).map(|k| &history[k].1);
        let ok = states().any(|live| a.got.0 == if live.contains(&a.round) { TRACES * SPANS } else { 0 })
            && states().any(|live| a.got.1 == 40 * SPANS + live.len() as u64 * TRACES * SPANS)
            && states().any(|live| a.got.2 == live.contains(&a.round));
        if !ok {
            wrong += 1;
            if wrong <= 5 {
                broken.push(format!("reader {}: round {} gave {:?} between the manifests {} and {}; live there: {:?}", a.reader, a.round, a.got, a.before, a.after, states().collect::<Vec<_>>()));
            }
        }
    }
    let one_state = seen.iter().filter(|a| lowest(a.before) == highest(a.after)).count();
    println!(
        "REVIEW-STRESS {}",
        serde_json::json!({"seconds": secs, "graceMs": grace.as_millis() as u64, "rounds": rounds, "manifests": n, "docsPurged": removed, "answers": seen.len(), "answersCheckedAgainstOneState": one_state,
            "wrongAnswers": wrong, "twoReadersInOneCacheDir": shared, "answersWhileTheCopyAnswered": copy_answered.load(Relaxed), "errors": *errors.lock().unwrap(), "refreshes": refreshes.load(Relaxed), "refreshErrors": refresh_errors.load(Relaxed),
            "checksThatSawPlantedBytesInACacheDuringTheRun": planted_seen.load(Relaxed), "readersAtTheEnd": ends, "broken": broken})
    );
    for (r, _) in &readers {
        r.stop_copy();
    }
    drop(readers);
    w.up.finish().unwrap();
    assert!(broken.is_empty(), "{broken:#?}");
}

/// Fills a cache dir with small blocks of every file of the store, then makes the store move on so that the newest
/// manifest names other files. Returns the folder to copy from.
fn a_cache_of_old_files(m: &Minio, prefix: &str, work: &Path, block: u64) -> (Writer, Arc<Bucket>, PathBuf) {
    let b = bucket(m, prefix);
    // A long grace time: the old objects stay, and only the cache is asked.
    let mut w = Writer::start(&b, &work.join("writer"), Duration::from_secs(3600));
    for r in 0..6 {
        w.write_round(r);
    }
    let template = work.join("template");
    {
        let r = Reader::open(&b, &template, ReaderOptions { block_bytes: block, cache_bytes: 1 << 30, refresh: None }).unwrap();
        let s = r.store().unwrap();
        warm(&s, 0..6);
    }
    for r in 0..6 {
        w.delete_round(r);
    }
    w.purge();
    w.write_round(6);
    (w, b, template)
}

/// Queries that read the word lists, the stored texts and the scores.
fn warm(s: &Store, rounds: std::ops::Range<u64>) {
    for r in rounds {
        let f: magpiedb::Filter = serde_json::from_value(serde_json::json!({"text": {"words": format!("{WORD}{r}")}})).unwrap();
        s.count(&f).unwrap();
        for t in 0..TRACES {
            s.get_span(&format!("r{r}-t{t}"), "s1").unwrap();
            s.get_scores(&format!("r{r}-t{t}")).unwrap();
        }
    }
    for t in 0..40 {
        s.get_span(&format!("base-{t}"), "s0").unwrap();
    }
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

/// The child of the kill test: opens a reader on the cache dir, says so, and waits to be killed.
#[test]
fn child_opens_a_reader() {
    let Ok(dir) = std::env::var("REVIEW_CHILD_CACHE") else { return };
    let m = minio().unwrap();
    let b = bucket(m, &std::env::var("REVIEW_CHILD_PREFIX").unwrap());
    let block: u64 = std::env::var("REVIEW_CHILD_BLOCK").unwrap().parse().unwrap();
    println!("REVIEW-OPENING");
    let t = Instant::now();
    let r = Reader::open(&b, Path::new(&dir), ReaderOptions { block_bytes: block, cache_bytes: 1 << 30, refresh: None }).unwrap();
    println!("REVIEW-OPENED {}", t.elapsed().as_micros());
    let _ = r;
    std::thread::sleep(Duration::from_secs(600));
}

/// (c) A reader process is killed while it opens on a cache dir full of blocks that the newest manifest does not name
/// (`keep` runs there). The next reader on the folder opens, answers right and lets go of the rest.
#[test]
fn a_reader_killed_while_it_lets_go() {
    use std::io::BufRead;
    let Some(m) = minio() else { return println!("SKIPPED: no MINIO_BIN") };
    if std::env::var("REVIEW_CHILD_CACHE").is_ok() {
        return;
    }
    let kills: u64 = std::env::var("REVIEW_KILLS").ok().and_then(|s| s.parse().ok()).unwrap_or(50);
    let work = m.work.join("kill");
    let block = 1 << 10;
    let (w, b, template) = a_cache_of_old_files(m, "kill", &work, block);
    let (n, names) = named(&b);
    let (strangers, _, files, planted) = dir_state(&template, &names);
    assert!(strangers.len() > 500, "the cache of before has only {} blocks to let go of", strangers.len());
    let child = |cache: &Path| {
        Command::new(std::env::current_exe().unwrap())
            .args(["child_opens_a_reader", "--exact", "--nocapture", "--test-threads=1"])
            .envs([("REVIEW_CHILD_CACHE", cache.to_str().unwrap()), ("REVIEW_CHILD_PREFIX", "kill"), ("REVIEW_ENDPOINT", &m.endpoint), ("REVIEW_CHILD_BLOCK", &block.to_string())])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    // How long an open takes when nobody kills it.
    let cache = work.join("cache");
    let mut opens = Vec::new();
    for _ in 0..3 {
        copy_dir(&template, &cache);
        let mut c = child(&cache);
        let mut took = 0;
        for line in std::io::BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("REVIEW-OPENED ") {
                took = us.parse::<u64>().unwrap();
                break;
            }
        }
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(took > 0, "the child did not open");
        opens.push(took);
    }
    let longest = *opens.iter().max().unwrap();
    let mut rng = Rng(5);
    let (mut in_the_middle, mut before, mut after) = (0, 0, 0);
    let mut broken = Vec::new();
    for k in 0..kills {
        copy_dir(&template, &cache);
        let mut c = child(&cache);
        let mut out = std::io::BufReader::new(c.stdout.take().unwrap()).lines();
        assert!(out.by_ref().map_while(Result::ok).any(|l| l.contains("REVIEW-OPENING")), "the child did not start");
        std::thread::sleep(Duration::from_micros(rng.next() % (longest + longest / 4)));
        c.kill().unwrap();
        c.wait().unwrap();
        let left = dir_state(&cache, &names).0.len();
        match left {
            0 => after += 1,
            l if l == strangers.len() => before += 1,
            _ => in_the_middle += 1,
        }
        // The next start on the folder.
        let r = Reader::open(&b, &cache, ReaderOptions { block_bytes: block, cache_bytes: 1 << 30, refresh: None }).unwrap();
        let s = r.store().unwrap();
        let f: magpiedb::Filter = serde_json::from_value(serde_json::json!({"text": {"words": format!("{WORD}6")}})).unwrap();
        let old: magpiedb::Filter = serde_json::from_value(serde_json::json!({"text": {"words": format!("{WORD}3")}})).unwrap();
        let got = (s.count(&f).unwrap(), s.count(&old).unwrap(), s.count(&magpiedb::Filter::default()).unwrap(), s.get_span("r6-t0", "s0").unwrap().is_some_and(|sp| sp.input.starts_with(&format!("{WORD}6 common "))), s.get_span("base-3", "s0").unwrap().is_some());
        if got != (TRACES * SPANS, 0, 40 * SPANS + TRACES * SPANS, true, true) {
            broken.push(format!("kill {k}: the answers are {got:?}"));
        }
        let (j, (strange, bytes, files, _)) = (r.json(), dir_state(&cache, &names));
        if !strange.is_empty() || j["cache"]["bytes"].as_u64() != Some(bytes) || j["cache"]["blocks"].as_u64() != Some(files) {
            broken.push(format!("kill {k}: {} files that manifest {n} does not name; the cache counts {} and the folder holds {bytes} bytes in {files} files", strange.len(), j["cache"]));
        }
    }
    println!(
        "REVIEW-KILL {}",
        serde_json::json!({"kills": kills, "blocksBefore": files, "blocksToLetGo": strangers.len(), "blocksWithPlantedBytesBefore": planted.len(), "openMicrosUnkilled": opens,
            "killedBeforeTheFirstRemoval": before, "killedInTheMiddle": in_the_middle, "killedAfterTheLast": after, "broken": broken})
    );
    w.up.finish().unwrap();
    assert!(broken.is_empty(), "{broken:#?}");
}

/// (d) A block that the system does not remove: a folder with the name of a block (a removal of a file fails on it,
/// for root too), and, where the file system has it, a file that nobody can change (`chattr +i`).
#[test]
fn a_block_that_cannot_be_removed() {
    let Some(m) = minio() else { return println!("SKIPPED: no MINIO_BIN") };
    if std::env::var("REVIEW_CHILD_CACHE").is_ok() {
        return;
    }
    let work = m.work.join("stuck");
    let block = 8 << 10;
    let (mut w, b, template) = a_cache_of_old_files(m, "stuck", &work, block);
    let (_, names) = named(&b);
    let strangers = dir_state(&template, &names).0;
    let with_word: Vec<String> = dir_state(&template, &names).3.into_iter().filter(|n| strangers.contains(n)).collect();
    assert!(with_word.len() >= 2, "no old block with a planted word");
    let mut out = serde_json::Map::new();
    for how in ["a folder with the name of a block", "a file with chattr +i"] {
        let cache = work.join("cache");
        copy_dir(&template, &cache);
        let stuck = cache.join(&with_word[0]);
        if how.starts_with("a folder") {
            std::fs::remove_file(&stuck).unwrap();
            std::fs::create_dir(&stuck).unwrap();
            std::fs::write(stuck.join("inside"), format!("{WORD}0")).unwrap();
        } else if !Command::new("chattr").arg("+i").arg(&stuck).status().is_ok_and(|s| s.success()) || std::fs::remove_file(&stuck).is_ok() {
            out.insert(how.into(), "NOT RUN: chattr +i does not work here".into());
            continue;
        }
        // A start on the folder, then a move to a newer manifest, then a start again.
        let mut steps = Vec::new();
        for step in ["start", "refresh", "second start"] {
            let r = Reader::open(&b, &cache, ReaderOptions { block_bytes: block, cache_bytes: 1 << 30, refresh: None }).unwrap();
            let s = r.store().unwrap();
            if step == "refresh" {
                w.write_round(7);
                assert!(r.refresh(&s).unwrap());
                w.delete_round(7);
                w.purge();
                assert!(r.refresh(&s).unwrap());
            }
            let f: magpiedb::Filter = serde_json::from_value(serde_json::json!({"text": {"words": format!("{WORD}6")}})).unwrap();
            assert_eq!(s.count(&f).unwrap(), TRACES * SPANS, "{how}, {step}");
            assert!(s.get_span("base-3", "s0").unwrap().is_some(), "{how}, {step}");
            let (j, names) = (r.json(), named(&b).1);
            let (strange, bytes, files, _) = dir_state(&cache, &names);
            steps.push(serde_json::json!({"step": step, "answersRight": true, "theStuckOneIsThere": stuck.exists(), "otherFilesNotNamed": strange.iter().filter(|n| **n != with_word[0]).count(),
                "cacheCountsBytes": j["cache"]["bytes"], "cacheCountsBlocks": j["cache"]["blocks"], "folderBytesOfFiles": bytes, "folderFiles": files,
                "statusSaysSo": j.to_string().contains("remov") || j.to_string().contains(&with_word[0])}));
        }
        if !how.starts_with("a folder") {
            let _ = Command::new("chattr").arg("-i").arg(&stuck).status();
        }
        out.insert(how.into(), steps.into());
    }
    println!("REVIEW-STUCK {}", serde_json::Value::Object(out));
    w.up.finish().unwrap();
}
